//! 内容平台：Modrinth / CurseForge(MCIM 镜像) 搜索、版本查询、本地安装登记与扫描。

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::model::{ContentDependency, ContentEntry, ContentVersion};
use crate::paths;

const MODRINTH_SEARCH: &str = "https://api.modrinth.com/v2/search";
// CurseForge 官方 API 需要 x-api-key；这里走 MCIM 免 key 镜像，接口结构与官方一致。
const CF_BASE: &str = "https://mod.mcimirror.top/curseforge/v1";
const CF_GAME_ID: &str = "432";

/// 实例内一个内容条目（模组 / 资源包 / 光影 / 存档）。
#[derive(Debug, Clone, Serialize)]
pub struct InstanceContentItem {
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub size: u64,
    pub is_dir: bool,
    /// 从平台安装时记录的项目 / 版本 / 来源；本地导入为空。
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub version_id: String,
    #[serde(default)]
    pub source: String,
}

/// 一次本地内容导入的结果。批量导入时单个文件失败不会中断其他文件。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentImportResult {
    pub name: String,
    pub path: String,
    pub ok: bool,
    pub message: String,
}

/// 批量启用 / 禁用 / 删除的单条结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentBatchResult {
    pub name: String,
    pub ok: bool,
    pub message: String,
}

/// 安装计划里的一项文件（主文件或前置）。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ContentPlanItem {
    pub project_id: String,
    pub version_id: String,
    /// 项目标题，用于前端像 HMCL 一样显示“前置叫什么”。
    pub name: String,
    pub icon_url: String,
    /// 版本在平台上的名字，例如 “Fabric API 0.92.2+1.20.1”。
    pub version_name: String,
    pub file_name: String,
    pub size: u64,
    /// 目标文件已经存在且 SHA-1 校验通过，安装时会直接跳过。
    pub installed: bool,
    /// 同一项目已安装的版本 ID（可能和计划里的不同）。
    pub installed_version_id: String,
    /// 同一项目已安装的文件名。
    pub installed_file: String,
    /// 父模组是否锁定了这个前置的版本（锁定后仍可手动换版本）。
    pub pinned: bool,
    /// required / main / optional / incompatible。
    pub role: String,
    /// 依赖层级：主文件 0，直接前置 1，前置的前置 2…
    pub depth: u32,
}

/// 安装前预览：不下载文件，只解析主文件、递归前置和明显冲突。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentInstallPlan {
    pub main: ContentPlanItem,
    pub dependencies: Vec<ContentPlanItem>,
    pub warnings: Vec<String>,
    pub conflicts: Vec<String>,
    /// 有硬冲突时前端应禁止确认安装。
    pub blocked: bool,
    pub total_size: u64,
    pub target_dir: String,
    /// 目标实例 / 服务器的加载器信息，前端据此列出前置的可选版本。
    pub mc_version: String,
    pub loader: String,
    pub kind: String,
}

/// 用户在安装对话框里手动勾选 / 指定版本的前置。
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DepSelection {
    pub project_id: String,
    /// 空表示按实例版本自动挑选。
    #[serde(default)]
    pub version_id: String,
}

fn dep_override_map(list: Option<&[DepSelection]>) -> HashMap<String, String> {
    list.unwrap_or(&[])
        .iter()
        .filter(|d| !d.project_id.trim().is_empty())
        .map(|d| {
            (
                d.project_id.trim().to_string(),
                d.version_id.trim().to_string(),
            )
        })
        .collect()
}

/// 一个已解析的前置：平台版本 + 下载文件。
struct ResolvedDep {
    version_id: String,
    version_name: String,
    file: ResolvedFile,
}

/// 解析前置的目标版本与文件：优先用户指定版本，其次父模组锁定版本，最后按实例挑兼容版本。
async fn resolve_dep_candidate(
    client: &reqwest::Client,
    project_id: &str,
    preferred_version: &str,
    source: &str,
    mc_version: &str,
    loader: &str,
) -> Result<ResolvedDep, String> {
    if source.eq_ignore_ascii_case("curseforge") || source.eq_ignore_ascii_case("cf") {
        let mut queries: Vec<(&str, String)> =
            vec![("pageSize", "50".to_string())];
        if !mc_version.is_empty() {
            queries.push(("gameVersion", mc_version.to_string()));
        }
        if let Some(kind) = cf_loader_type(loader) {
            queries.push(("modLoaderType", kind.to_string()));
        }
        let body: CfFilesResponse = client
            .get(format!("{CF_BASE}/mods/{project_id}/files"))
            .query(&queries)
            .send()
            .await
            .map_err(|e| format!("CurseForge 版本请求失败：{e}"))?
            .error_for_status()
            .map_err(|e| format!("CurseForge 版本请求失败：{e}"))?
            .json()
            .await
            .map_err(|e| format!("CurseForge 版本解析失败：{e}"))?;
        let pinned = !preferred_version.is_empty();
        let file = body
            .data
            .into_iter()
            .find(|f| {
                if pinned {
                    f.id.to_string() == preferred_version
                } else {
                    mc_version.is_empty()
                        || f.game_versions
                            .iter()
                            .any(|v| v.eq_ignore_ascii_case(mc_version))
                }
            })
            .ok_or_else(|| {
                if pinned {
                    "指定的前置版本在 CurseForge 上不存在".to_string()
                } else {
                    "该前置没有适配当前游戏版本的 CurseForge 文件".to_string()
                }
            })?;
        let file_name = file.file_name.clone();
        let url = file
            .download_url
            .clone()
            .filter(|u| !u.is_empty())
            .or_else(|| curseforge_fallback_url(file.id, &file_name))
            .ok_or("该前置没有公开下载地址（作者可能关闭了第三方下载）")?;
        let sha1 = file
            .hashes
            .iter()
            .find(|h| h.algo == 1)
            .map(|h| h.value.clone())
            .unwrap_or_default();
        let (mc_versions, loaders) = split_cf_versions(&file.game_versions);
        let version_name = if file.display_name.is_empty() {
            file_name.clone()
        } else {
            file.display_name
        };
        return Ok(ResolvedDep {
            version_id: file.id.to_string(),
            version_name,
            file: ResolvedFile {
                url,
                file_name,
                sha1,
                size: file.file_length,
                game_versions: mc_versions
                    .split(", ")
                    .filter(|v| !v.is_empty())
                    .map(|v| v.to_string())
                    .collect(),
                loaders: loaders
                    .split(", ")
                    .filter(|v| !v.is_empty())
                    .map(|v| v.to_string())
                    .collect(),
            },
        });
    }

    let url = format!("https://api.modrinth.com/v2/project/{project_id}/version");
    let list: Vec<ModrinthVersion> = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Modrinth 版本请求失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("Modrinth 版本请求失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("Modrinth 版本解析失败：{e}"))?;
    let wanted = loader.to_lowercase();
    let pinned = !preferred_version.is_empty();
    let version = list
        .into_iter()
        .find(|v| {
            if pinned {
                return v.id == preferred_version;
            }
            (mc_version.is_empty()
                || v.game_versions
                    .iter()
                    .any(|g| g.eq_ignore_ascii_case(mc_version)))
                && (wanted.is_empty()
                    || wanted == "vanilla"
                    || v.loaders.is_empty()
                    || v.loaders.iter().any(|l| l.eq_ignore_ascii_case(&wanted)))
        })
        .ok_or_else(|| {
            if pinned {
                "指定的前置版本在 Modrinth 上不存在".to_string()
            } else {
                "该前置没有适配当前游戏版本/加载器的文件".to_string()
            }
        })?;
    let file = version
        .files
        .iter()
        .find(|f| f.primary)
        .or_else(|| version.files.first())
        .ok_or("该前置版本没有可下载文件")?;
    let version_name = if version.name.is_empty() {
        file.filename.clone()
    } else {
        version.name.clone()
    };
    Ok(ResolvedDep {
        version_id: version.id.clone(),
        version_name,
        file: ResolvedFile {
            url: file.url.clone(),
            file_name: file.filename.clone(),
            sha1: file.hashes.get("sha1").cloned().unwrap_or_default(),
            size: file.size,
            game_versions: version.game_versions.clone(),
            loaders: version.loaders.clone(),
        },
    })
}

/// 批量取项目标题与图标，前端用来显示“前置是什么”。
async fn project_info_map(
    client: &reqwest::Client,
    ids: &[String],
    source: &str,
) -> HashMap<String, (String, String)> {
    let mut lookup: HashMap<String, (String, String)> = HashMap::new();
    if ids.is_empty() {
        return lookup;
    }
    if source.eq_ignore_ascii_case("curseforge") || source.eq_ignore_ascii_case("cf") {
        let mut numeric: Vec<i64> = ids.iter().filter_map(|id| id.parse::<i64>().ok()).collect();
        numeric.sort();
        numeric.dedup();
        for chunk in numeric.chunks(100) {
            let body: CfProjectsResponse = match client
                .post(format!("{CF_BASE}/mods"))
                .json(&serde_json::json!({ "modIds": chunk }))
                .send()
                .await
                .and_then(|r| r.error_for_status())
            {
                Ok(resp) => match resp.json().await {
                    Ok(v) => v,
                    Err(_) => continue,
                },
                Err(_) => continue,
            };
            for p in body.data {
                lookup.insert(
                    p.id.to_string(),
                    (p.name, p.logo.map(|l| l.url).unwrap_or_default()),
                );
            }
        }
    } else {
        let mut sorted = ids.to_vec();
        sorted.sort();
        sorted.dedup();
        for chunk in sorted.chunks(100) {
            let ids_json = match serde_json::to_string(chunk) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let projects: Vec<ModrinthProjectLite> = match client
                .get("https://api.modrinth.com/v2/projects")
                .query(&[("ids", ids_json)])
                .send()
                .await
                .and_then(|r| r.error_for_status())
            {
                Ok(resp) => match resp.json().await {
                    Ok(v) => v,
                    Err(_) => continue,
                },
                Err(_) => continue,
            };
            for p in projects {
                lookup.insert(p.id, (p.title, p.icon_url.unwrap_or_default()));
            }
        }
    }
    lookup
}

/// 同一项目在当前目录里已安装的文件（按 .mcweather-content.json 记录）。
fn installed_content_for_project(run_dir: &Path, project_id: &str) -> Option<InstalledContentMeta> {
    load_meta_index(run_dir)
        .into_values()
        .find(|m| m.project_id == project_id)
}

/// 已安装内容的来源元数据，用于更新检查；本地导入的文件没有这一项。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct InstalledContentMeta {
    pub file_name: String,
    pub project_id: String,
    pub version_id: String,
    pub source: String,
    pub kind: String,
    pub sha1: String,
    pub installed_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentUpdateInfo {
    pub name: String,
    pub kind: String,
    pub project_id: String,
    pub current_version_id: String,
    /// 当前版本在平台上的显示名；查不到时回退为版本 ID。
    pub current_name: String,
    pub latest_version_id: String,
    pub latest_name: String,
    pub latest_date: String,
    pub latest_release_type: String,
    pub source: String,
}

fn meta_index_path(run_dir: &Path) -> PathBuf {
    run_dir.join(".mcweather-content.json")
}

fn load_meta_index(run_dir: &Path) -> HashMap<String, InstalledContentMeta> {
    fs::read_to_string(meta_index_path(run_dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_meta_index(run_dir: &Path, index: &HashMap<String, InstalledContentMeta>) {
    if let Ok(text) = serde_json::to_string_pretty(index) {
        let _ = fs::write(meta_index_path(run_dir), text);
    }
}

fn meta_key(kind: &str, file_name: &str) -> String {
    format!("{kind}:{file_name}")
}

fn record_content_meta(
    run_dir: &Path,
    kind: &str,
    file_name: &str,
    project_id: &str,
    version_id: &str,
    source: &str,
    sha1: &str,
) {
    let mut index = load_meta_index(run_dir);
    index.insert(
        meta_key(kind, file_name),
        InstalledContentMeta {
            file_name: file_name.to_string(),
            project_id: project_id.to_string(),
            version_id: version_id.to_string(),
            source: source.to_string(),
            kind: kind.to_string(),
            sha1: sha1.to_string(),
            installed_at: crate::versions::chrono_like_now_reexport(),
        },
    );
    save_meta_index(run_dir, &index);
}

fn remove_content_meta(instance_id: &str, kind: &str, file_name: &str) {
    let Some(meta) = crate::versions::load_instance(instance_id) else {
        return;
    };
    remove_content_meta_from_dir(&meta.run_dir(), kind, file_name);
}

fn remove_content_meta_from_dir(run_dir: &Path, kind: &str, file_name: &str) {
    let mut index = load_meta_index(run_dir);
    if index.remove(&meta_key(kind, file_name)).is_some() {
        save_meta_index(run_dir, &index);
    }
}

/// 实例实际使用的游戏目录信息，供实例设置和内容管理展示。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceDirInfo {
    /// 当前真正读取 mods / saves / logs 的目录。
    pub path: String,
    /// 是否原地登记的外部实例。
    pub external: bool,
    /// 当前是否使用版本隔离目录。
    pub isolated: bool,
    /// 是否允许切换版本隔离。
    pub can_toggle: bool,
    /// 外部实例可用的版本目录；没有则为空。
    pub version_dir: String,
}

fn instance_dir_info(meta: &crate::versions::InstanceMeta) -> InstanceDirInfo {
    let path = meta.run_dir();
    let version_dir = meta
        .external_version_dir_path()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    InstanceDirInfo {
        path: path.display().to_string(),
        external: meta.is_external(),
        isolated: !meta.is_external() || path.as_os_str() != std::ffi::OsStr::new(&meta.game_root),
        can_toggle: meta.supports_isolation_switch(),
        version_dir,
    }
}

/// 查询实例当前实际使用的游戏目录（版本隔离目录 / 公共目录）。
#[tauri::command]
pub fn get_instance_dir(instance_id: String) -> Result<InstanceDirInfo, String> {
    let meta = crate::versions::load_instance(&instance_id)
        .ok_or_else(|| format!("找不到实例：{instance_id}"))?;
    Ok(instance_dir_info(&meta))
}

/// 切换外部实例的版本隔离。本启动器自己的实例始终隔离，不允许关闭。
#[tauri::command]
pub fn set_instance_isolation(
    instance_id: String,
    isolated: bool,
) -> Result<InstanceDirInfo, String> {
    let mut meta = crate::versions::load_instance(&instance_id)
        .ok_or_else(|| format!("找不到实例：{instance_id}"))?;
    if !meta.is_external() {
        return Err("本启动器下载的实例始终使用独立目录，不需要切换版本隔离".into());
    }
    if !meta.supports_isolation_switch() {
        return Err("这个外部实例没有独立的版本目录，无法切换版本隔离".into());
    }
    meta.isolated = Some(isolated);
    crate::versions::save_instance(&meta)?;
    Ok(instance_dir_info(&meta))
}

/// 前端分类名 → Modrinth project_type。
fn project_type(kind: &str) -> &str {
    match kind {
        "mod" => "mod",
        "modpack" => "modpack",
        "shader" => "shader",
        "resourcepack" => "resourcepack",
        "world" => "world",
        _ => "mod",
    }
}

/// 前端分类名 → CurseForge classId；返回 None 表示该分类在 CF 上不按类别过滤。
fn cf_class_id(kind: &str) -> Option<&str> {
    match kind {
        "mod" => Some("6"),
        "modpack" => Some("4471"),
        "shader" => Some("6552"),
        "resourcepack" => Some("12"),
        "world" => Some("17"),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    hits: Vec<Hit>,
}

#[derive(Debug, Deserialize)]
struct Hit {
    project_id: String,
    title: String,
    #[serde(default)]
    author: String,
    downloads: u64,
    #[serde(default)]
    icon_url: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    project_type: String,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    date_modified: String,
}

// ---------------- CurseForge（MCIM 镜像）响应结构 ----------------

#[derive(Debug, Deserialize)]
struct CfResponse {
    #[serde(default)]
    data: Vec<CfHit>,
}

#[derive(Debug, Deserialize)]
struct CfHit {
    id: i64,
    name: String,
    #[serde(default)]
    summary: String,
    #[serde(rename = "downloadCount", default)]
    download_count: u64,
    #[serde(default)]
    authors: Vec<CfAuthor>,
    #[serde(default)]
    logo: Option<CfLogo>,
    #[serde(rename = "dateModified", default)]
    date_modified: String,
    #[serde(rename = "latestFilesIndexes", default)]
    latest_files_indexes: Vec<CfLatestFileIndex>,
}

/// CurseForge 搜索结果里的“最近文件”，用来给卡片补 MC 版本和加载器。
#[derive(Debug, Deserialize, Default)]
struct CfLatestFileIndex {
    #[serde(rename = "gameVersion", default)]
    game_version: String,
    #[serde(rename = "modLoader", default)]
    mod_loader: i64,
}

#[derive(Debug, Deserialize)]
struct CfAuthor {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct CfLogo {
    #[serde(default)]
    url: String,
}

#[derive(Clone)]
struct SearchCacheItem {
    key: String,
    at: Instant,
    entries: Vec<ContentEntry>,
}

/// 搜索结果短缓存：同一筛选条件 5 分钟内直接复用，减少 Modrinth / CurseForge 请求。
static SEARCH_CACHE: LazyLock<Mutex<VecDeque<SearchCacheItem>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));
/// 每个搜索入口（下载页 / AI 助手）最近一次请求；新请求会通过 watch 通知旧请求丢弃。
static SEARCH_REQUEST: LazyLock<Mutex<HashMap<String, tokio::sync::watch::Sender<u64>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

const SEARCH_CACHE_TTL: Duration = Duration::from_secs(300);
const SEARCH_CACHE_CAPACITY: usize = 64;
const SEARCH_CANCELLED: &str = "搜索已取消";

fn begin_search_request(
    request_key: Option<&str>,
) -> Option<(u64, tokio::sync::watch::Receiver<u64>)> {
    let key = request_key?.trim();
    if key.is_empty() {
        return None;
    }
    let mut requests = SEARCH_REQUEST.lock().ok()?;
    let sender = requests
        .entry(key.to_string())
        .or_insert_with(|| tokio::sync::watch::channel(0u64).0);
    let token = sender.borrow().wrapping_add(1);
    sender.send_replace(token);
    Some((token, sender.subscribe()))
}

fn search_request_current(request_key: Option<&str>, token: Option<u64>) -> bool {
    let (Some(key), Some(token)) = (request_key, token) else {
        return true;
    };
    SEARCH_REQUEST
        .lock()
        .ok()
        .and_then(|requests| requests.get(key.trim()).map(|sender| *sender.borrow()))
        .map(|current| current == token)
        .unwrap_or(true)
}

fn search_cache_get(key: &str) -> Option<Vec<ContentEntry>> {
    let mut cache = SEARCH_CACHE.lock().ok()?;
    cache.retain(|item| item.at.elapsed() < SEARCH_CACHE_TTL);
    let position = cache.iter().position(|item| item.key == key)?;
    let item = cache.remove(position)?;
    let entries = item.entries.clone();
    cache.push_back(item);
    Some(entries)
}

fn search_cache_put(key: String, entries: Vec<ContentEntry>) {
    let Ok(mut cache) = SEARCH_CACHE.lock() else {
        return;
    };
    cache.retain(|item| item.key != key && item.at.elapsed() < SEARCH_CACHE_TTL);
    cache.push_back(SearchCacheItem {
        key,
        at: Instant::now(),
        entries,
    });
    while cache.len() > SEARCH_CACHE_CAPACITY {
        cache.pop_front();
    }
}

/// 按分类 / 关键词 / 来源搜索内容。
#[tauri::command]
pub async fn search_content(
    kind: String,
    query: String,
    loader: String,
    source: String,
    mc_version: Option<String>,
    sort: Option<String>,
    request_key: Option<String>,
) -> Result<Vec<ContentEntry>, String> {
    let source = if source.is_empty() {
        "modrinth".to_string()
    } else {
        source.to_lowercase()
    };
    let mc_version = mc_version.unwrap_or_default();
    let sort = sort.unwrap_or_default();
    let cache_key =
        format!("{kind}\u{1f}{query}\u{1f}{loader}\u{1f}{source}\u{1f}{mc_version}\u{1f}{sort}");
    let (token, mut cancel_rx) = match begin_search_request(request_key.as_deref()) {
        Some((token, rx)) => (Some(token), Some(rx)),
        None => (None, None),
    };

    if let Some(entries) = search_cache_get(&cache_key)
        && search_request_current(request_key.as_deref(), token)
    {
        return Ok(entries);
    }

    let future = async {
        match source.as_str() {
            "curseforge" | "cf" => {
                search_curseforge(kind, query, &mc_version, &loader, &sort).await
            }
            _ => search_modrinth(kind, query, loader, &mc_version, &sort).await,
        }
    };
    let result = if let Some(rx) = cancel_rx.as_mut() {
        tokio::select! {
            result = future => result,
            _ = rx.changed() => Err(SEARCH_CANCELLED.to_string()),
        }
    } else {
        future.await
    };
    if !search_request_current(request_key.as_deref(), token) {
        return Err(SEARCH_CANCELLED.into());
    }
    if let Ok(entries) = &result {
        search_cache_put(cache_key, entries.clone());
    }
    result
}

/// Modrinth 搜索。
async fn search_modrinth(
    kind: String,
    query: String,
    loader: String,
    mc_version: &str,
    sort: &str,
) -> Result<Vec<ContentEntry>, String> {
    // Modrinth 没有“世界/存档”这个项目类型，继续请求只会返回空列表。
    // 明确提示用户切到 CurseForge，避免误以为搜索坏了。
    if kind == "world" {
        return Err("Modrinth 不提供世界下载，请把来源切换到 CurseForge".into());
    }
    let client = reqwest::Client::new();
    // 与 HMCL 的 DownloadListPage 一致：选定实例后按实例 MC 版本过滤，
    // 避免把其它版本的模组混进搜索结果；加载器兼容性留给版本列表标注。
    let facets = modrinth_facets(&kind, mc_version)?;
    let index = match sort.to_ascii_lowercase().as_str() {
        "downloads" => "downloads",
        "newest" => "newest",
        "updated" => "updated",
        _ => "relevance",
    };
    let resp = client
        .get(MODRINTH_SEARCH)
        .query(&[
            ("query", query.as_str()),
            ("facets", facets.as_str()),
            ("index", index),
            ("limit", "30"),
        ])
        .send()
        .await
        .map_err(|e| format!("搜索请求失败：{e}"))?;
    let body: SearchResponse = resp
        .json()
        .await
        .map_err(|e| format!("搜索结果解析失败：{e}"))?;

    let lf = loader;
    Ok(body
        .hits
        .into_iter()
        .filter(|h| lf.is_empty() || h.categories.iter().any(|c| c.eq_ignore_ascii_case(&lf)))
        .map(|h| {
            let loaders = known_loaders(&h.categories);
            ContentEntry {
                project_id: h.project_id,
                title: h.title,
                author: h.author,
                downloads: h.downloads,
                icon_url: h.icon_url,
                summary: h.summary,
                kind: h.project_type,
                loader: loaders.join(", "),
                compatible: is_compatible(&kind, &h.versions, &h.categories, mc_version, &lf),
                game_versions: h.versions,
                loaders,
                updated: h.date_modified,
            }
        })
        .collect())
}

/// 从 Modrinth 的 categories 里挑出加载器标签，去掉 adventure / decoration 之类分类。
fn known_loaders(tags: &[String]) -> Vec<String> {
    tags.iter()
        .filter(|tag| {
            matches!(
                tag.to_ascii_lowercase().as_str(),
                "fabric" | "forge" | "neoforge" | "quilt" | "liteloader" | "optifine"
            )
        })
        .cloned()
        .collect()
}

/// 按 HMCL 的 Modrinth 搜索参数构造 facets：项目类型 + 可选游戏版本。
fn modrinth_facets(kind: &str, mc_version: &str) -> Result<String, String> {
    let mut facets = vec![vec![format!("project_type:{}", project_type(kind))]];
    if !mc_version.is_empty() {
        facets.push(vec![format!("versions:{mc_version}")]);
    }
    serde_json::to_string(&facets).map_err(|e| e.to_string())
}

/// CurseForge 搜索（经 MCIM 镜像）。
async fn search_curseforge(
    kind: String,
    query: String,
    mc_version: &str,
    loader: &str,
    sort: &str,
) -> Result<Vec<ContentEntry>, String> {
    let client = reqwest::Client::new();
    let mut queries: Vec<(String, String)> = vec![
        ("gameId".into(), CF_GAME_ID.into()),
        ("pageSize".into(), "30".into()),
    ];
    if !mc_version.is_empty() {
        queries.push(("gameVersion".into(), mc_version.into()));
    }
    if let Some(cid) = cf_class_id(&kind) {
        queries.push(("classId".into(), cid.into()));
    }
    if !query.is_empty() {
        queries.push(("searchFilter".into(), query));
    }
    if matches!(kind.as_str(), "mod" | "modpack")
        && let Some(loader_type) = cf_loader_type(loader)
    {
        queries.push(("modLoaderType".into(), loader_type.to_string()));
    }
    let (sort_field, sort_order) = match sort.to_ascii_lowercase().as_str() {
        "downloads" => ("6", "desc"),
        "newest" => ("11", "desc"),
        "updated" => ("3", "desc"),
        _ => ("", ""),
    };
    if !sort_field.is_empty() {
        queries.push(("sortField".into(), sort_field.into()));
        queries.push(("sortOrder".into(), sort_order.into()));
    }

    let resp = client
        .get(format!("{CF_BASE}/mods/search"))
        .query(&queries)
        .send()
        .await
        .map_err(|e| format!("CurseForge 请求失败：{e}"))?;
    let body: CfResponse = resp
        .json()
        .await
        .map_err(|e| format!("CurseForge 结果解析失败：{e}"))?;

    Ok(body
        .data
        .into_iter()
        .map(|h| {
            let mut game_versions = Vec::new();
            let mut loaders = Vec::new();
            for index in &h.latest_files_indexes {
                if !index.game_version.is_empty()
                    && !game_versions.iter().any(|v| v == &index.game_version)
                {
                    game_versions.push(index.game_version.clone());
                }
                if let Some(name) = cf_loader_name(index.mod_loader)
                    && !loaders.iter().any(|v| v == name)
                {
                    loaders.push(name.to_string());
                }
            }
            let compatible = if mc_version.is_empty() {
                true
            } else if game_versions.is_empty() {
                // 搜索结果没有 latestFilesIndexes 时无法判断，先按可用处理，
                // 具体以版本弹窗的 is_compatible 结果为准。
                true
            } else {
                let mc_ok = game_versions.iter().any(|v| v == mc_version);
                let loader_ok = loader.is_empty()
                    || !matches!(kind.as_str(), "mod" | "modpack")
                    || loaders.is_empty()
                    || loaders.iter().any(|v| v.eq_ignore_ascii_case(loader));
                mc_ok && loader_ok
            };
            ContentEntry {
                project_id: h.id.to_string(),
                title: h.name,
                author: h
                    .authors
                    .first()
                    .map(|a| a.name.clone())
                    .unwrap_or_default(),
                downloads: h.download_count,
                icon_url: h.logo.map(|l| l.url).unwrap_or_default(),
                summary: h.summary,
                kind: kind.clone(),
                loader: loaders.join(", "),
                game_versions,
                loaders,
                updated: h.date_modified,
                compatible,
            }
        })
        .collect())
}

/// CurseForge `latestFilesIndexes.modLoader` → 展示名。
fn cf_loader_name(value: i64) -> Option<&'static str> {
    match value {
        1 => Some("Forge"),
        3 => Some("LiteLoader"),
        4 => Some("Fabric"),
        5 => Some("Quilt"),
        6 => Some("NeoForge"),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct ModrinthVersion {
    #[serde(rename = "id")]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    date_published: String,
    #[serde(rename = "version_type", default)]
    version_type: String,
    #[serde(default)]
    dependencies: Vec<ModrinthDependency>,
    #[serde(default)]
    files: Vec<ModrinthFile>,
    #[serde(default)]
    changelog: String,
}

#[derive(Debug, Deserialize, Default)]
struct ModrinthDependency {
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    version_id: Option<String>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(rename = "dependency_type", default)]
    dependency_type: String,
}

#[derive(Debug, Deserialize)]
struct ModrinthFile {
    #[serde(default)]
    url: String,
    #[serde(default)]
    filename: String,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    hashes: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct CfFilesResponse {
    #[serde(default)]
    data: Vec<CfFile>,
}

#[derive(Debug, Deserialize)]
struct CfFileResponse {
    data: CfFile,
}

#[derive(Debug, Deserialize)]
struct CfChangelogResponse {
    #[serde(default)]
    data: String,
}

#[derive(Debug, Deserialize)]
struct CfFile {
    id: i64,
    #[serde(rename = "displayName", default)]
    display_name: String,
    #[serde(rename = "fileName", default)]
    file_name: String,
    #[serde(rename = "fileLength", default)]
    file_length: u64,
    #[serde(rename = "downloadUrl", default)]
    download_url: Option<String>,
    #[serde(rename = "fileDate", default)]
    file_date: String,
    #[serde(rename = "gameVersions", default)]
    game_versions: Vec<String>,
    #[serde(rename = "releaseType", default)]
    release_type: i64,
    #[serde(default)]
    dependencies: Vec<CfDependency>,
    #[serde(default)]
    hashes: Vec<CfHash>,
    #[serde(default)]
    changelog: String,
}

#[derive(Debug, Deserialize, Default)]
struct CfDependency {
    #[serde(rename = "modId", default)]
    mod_id: i64,
    #[serde(rename = "relationType", default)]
    relation_type: i64,
}

#[derive(Debug, Deserialize)]
struct CfHash {
    #[serde(default)]
    value: String,
    #[serde(default)]
    algo: i64,
}

/// 平台返回的一个可下载文件。
#[derive(Clone)]
pub(crate) struct ResolvedFile {
    pub(crate) url: String,
    pub(crate) file_name: String,
    pub(crate) sha1: String,
    pub(crate) size: u64,
    /// 文件声明的 MC 版本和加载器，用于安装到服务器前做二次校验。
    pub(crate) game_versions: Vec<String>,
    pub(crate) loaders: Vec<String>,
}

/// 从 Modrinth 的版本列表生成前端可展示的版本项。
fn map_modrinth_version(
    v: ModrinthVersion,
    kind: &str,
    mc_version: &str,
    loader: &str,
) -> Option<ContentVersion> {
    let file = v
        .files
        .iter()
        .find(|f| f.primary && !f.url.is_empty())
        .or_else(|| v.files.iter().find(|f| !f.url.is_empty()))?;
    Some(ContentVersion {
        version_id: v.id,
        name: if v.name.is_empty() {
            file.filename.clone()
        } else {
            v.name
        },
        mc_version: v.game_versions.join(", "),
        loader: v.loaders.join(", "),
        downloads: v.downloads,
        date: v.date_published,
        download_url: file.url.clone(),
        file_name: file.filename.clone(),
        sha1: file.hashes.get("sha1").cloned().unwrap_or_default(),
        size: file.size,
        release_type: v.version_type,
        dependencies: v
            .dependencies
            .into_iter()
            .filter(|d| !d.dependency_type.is_empty() && d.dependency_type != "incompatible")
            .map(|d| {
                let project_id = d.project_id.clone().unwrap_or_default();
                let version_id = d.version_id.unwrap_or_default();
                let name = d.file_name.filter(|s| !s.is_empty()).unwrap_or_else(|| {
                    if project_id.is_empty() {
                        version_id.clone()
                    } else {
                        project_id.clone()
                    }
                });
                ContentDependency {
                    project_id,
                    version_id,
                    name,
                    icon_url: String::new(),
                    kind: d.dependency_type,
                }
            })
            .collect(),
        compatible: is_compatible(kind, &v.game_versions, &v.loaders, mc_version, loader),
        changelog: v.changelog,
    })
}

/// 判断某个版本是否与当前实例匹配。资源包 / 光影 / 世界只看 MC 版本，
/// 模组和整合包还要求加载器一致。
fn is_compatible(
    kind: &str,
    game_versions: &[String],
    project_loaders: &[String],
    mc_version: &str,
    instance_loader: &str,
) -> bool {
    if mc_version.is_empty() {
        return true;
    }
    let mc_ok = game_versions
        .iter()
        .any(|v| v.eq_ignore_ascii_case(mc_version));
    if !mc_ok {
        return false;
    }
    if !matches!(kind, "mod" | "modpack") || instance_loader.is_empty() {
        return true;
    }
    let wanted = instance_loader.to_lowercase();
    if wanted == "vanilla" {
        return project_loaders.is_empty();
    }
    project_loaders
        .iter()
        .any(|l| l.eq_ignore_ascii_case(&wanted))
}

/// CurseForge 的 gameVersions 混有 "Client" / "Server" / 加载器 / MC 版本，
/// 拆成给前端展示的 MC 版本与加载器两列。
fn split_cf_versions(values: &[String]) -> (String, String) {
    let mut mc = Vec::new();
    let mut loader = Vec::new();
    for value in values {
        let lower = value.to_lowercase();
        if matches!(
            lower.as_str(),
            "fabric" | "forge" | "neoforge" | "quilt" | "liteloader"
        ) {
            loader.push(value.clone());
        } else if !value.is_empty()
            && value.chars().next().is_some_and(|c| c.is_ascii_digit())
            && value
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
        {
            mc.push(value.clone());
        }
    }
    (mc.join(", "), loader.join(", "))
}

/// 从 CurseForge 文件记录生成前端版本项。
fn map_cf_file(v: CfFile, kind: &str, mc_version: &str, loader: &str) -> Option<ContentVersion> {
    let url = v.download_url.clone().filter(|u| !u.is_empty())?;
    let (mc_versions, loaders) = split_cf_versions(&v.game_versions);
    let project_loaders: Vec<String> = if loaders.is_empty() {
        Vec::new()
    } else {
        loaders.split(", ").map(|s| s.to_string()).collect()
    };
    let sha1 = v
        .hashes
        .iter()
        .find(|h| h.algo == 1)
        .map(|h| h.value.clone())
        .unwrap_or_default();
    Some(ContentVersion {
        version_id: v.id.to_string(),
        name: if v.display_name.is_empty() {
            v.file_name.clone()
        } else {
            v.display_name
        },
        mc_version: mc_versions,
        loader: loaders,
        downloads: 0,
        date: v.file_date,
        download_url: url,
        file_name: v.file_name,
        sha1,
        size: v.file_length,
        release_type: match v.release_type {
            1 => "release".into(),
            2 => "beta".into(),
            3 => "alpha".into(),
            _ => String::new(),
        },
        dependencies: v
            .dependencies
            .into_iter()
            .filter_map(|d| {
                let kind = match d.relation_type {
                    1 | 6 => "embedded",
                    2 => "optional",
                    3 => "required",
                    5 => "incompatible",
                    _ => return None,
                };
                if d.mod_id <= 0 {
                    return None;
                }
                let project_id = d.mod_id.to_string();
                Some(ContentDependency {
                    name: project_id.clone(),
                    project_id,
                    version_id: String::new(),
                    icon_url: String::new(),
                    kind: kind.into(),
                })
            })
            .collect(),
        compatible: is_compatible(kind, &v.game_versions, &project_loaders, mc_version, loader),
        changelog: v.changelog,
    })
}

#[derive(Debug, Deserialize)]
struct ModrinthProjectLite {
    id: String,
    title: String,
    #[serde(default)]
    icon_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CfProjectsResponse {
    #[serde(default)]
    data: Vec<CfProjectInfo>,
}

#[derive(Debug, Deserialize)]
struct CfProjectInfo {
    id: i64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    logo: Option<CfLogo>,
}

/// 批量补全 Modrinth 依赖项目的名称与图标。失败时保留项目 ID，不影响版本列表。
async fn enrich_modrinth_dependencies(
    client: &reqwest::Client,
    versions: &mut [ContentVersion],
) -> Result<(), String> {
    let mut ids: Vec<String> = versions
        .iter()
        .flat_map(|v| v.dependencies.iter())
        .filter(|d| !d.project_id.is_empty())
        .map(|d| d.project_id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Ok(());
    }
    let mut lookup: HashMap<String, (String, String)> = HashMap::new();
    for chunk in ids.chunks(100) {
        let ids_json = serde_json::to_string(chunk).map_err(|e| e.to_string())?;
        let projects: Vec<ModrinthProjectLite> = client
            .get("https://api.modrinth.com/v2/projects")
            .query(&[("ids", ids_json)])
            .send()
            .await
            .map_err(|e| format!("依赖查询失败：{e}"))?
            .error_for_status()
            .map_err(|e| format!("依赖查询失败：{e}"))?
            .json()
            .await
            .map_err(|e| format!("依赖解析失败：{e}"))?;
        for p in projects {
            lookup.insert(p.id, (p.title, p.icon_url.unwrap_or_default()));
        }
    }
    for v in versions {
        for d in &mut v.dependencies {
            if let Some((name, icon)) = lookup.get(&d.project_id) {
                if !name.is_empty() {
                    d.name = name.clone();
                }
                d.icon_url = icon.clone();
            }
        }
    }
    Ok(())
}

/// 批量补全 CurseForge 依赖项目的名称与图标。失败时保留 modId，不影响版本列表。
async fn enrich_cf_dependencies(
    client: &reqwest::Client,
    versions: &mut [ContentVersion],
) -> Result<(), String> {
    let mut ids: Vec<i64> = versions
        .iter()
        .flat_map(|v| v.dependencies.iter())
        .filter_map(|d| d.project_id.parse::<i64>().ok())
        .collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Ok(());
    }
    let mut lookup: HashMap<i64, (String, String)> = HashMap::new();
    for chunk in ids.chunks(100) {
        let body: CfProjectsResponse = client
            .post(format!("{CF_BASE}/mods"))
            .json(&serde_json::json!({ "modIds": chunk }))
            .send()
            .await
            .map_err(|e| format!("依赖查询失败：{e}"))?
            .error_for_status()
            .map_err(|e| format!("依赖查询失败：{e}"))?
            .json()
            .await
            .map_err(|e| format!("依赖解析失败：{e}"))?;
        for p in body.data {
            lookup.insert(p.id, (p.name, p.logo.map(|l| l.url).unwrap_or_default()));
        }
    }
    for v in versions {
        for d in &mut v.dependencies {
            if let Ok(id) = d.project_id.parse::<i64>()
                && let Some((name, icon)) = lookup.get(&id)
            {
                if !name.is_empty() {
                    d.name = name.clone();
                }
                d.icon_url = icon.clone();
            }
        }
    }
    Ok(())
}

/// 拉取 Modrinth 项目版本，按“匹配当前实例优先”排序。
async fn fetch_modrinth_versions(
    client: &reqwest::Client,
    project_id: &str,
    kind: &str,
    mc_version: &str,
    loader: &str,
) -> Result<Vec<ContentVersion>, String> {
    let url = format!("https://api.modrinth.com/v2/project/{project_id}/version");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("版本请求失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("版本请求失败：{e}"))?;
    let versions: Vec<ModrinthVersion> = resp
        .json()
        .await
        .map_err(|e| format!("版本解析失败：{e}"))?;
    let mut out: Vec<ContentVersion> = versions
        .into_iter()
        .filter_map(|v| map_modrinth_version(v, kind, mc_version, loader))
        .collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.compatible));
    let _ = enrich_modrinth_dependencies(client, &mut out).await;
    Ok(out)
}

/// 拉取 CurseForge 项目文件。先按实例的 MC 版本 / 加载器过滤，接口不支持时退回全量。
async fn fetch_cf_versions(
    client: &reqwest::Client,
    project_id: &str,
    kind: &str,
    mc_version: &str,
    loader: &str,
) -> Result<Vec<ContentVersion>, String> {
    let base = format!("{CF_BASE}/mods/{project_id}/files");
    let loader_q = if kind == "mod" && !loader.is_empty() && !loader.eq_ignore_ascii_case("vanilla")
    {
        Some(loader.to_lowercase())
    } else {
        None
    };
    let request = |filtered: bool| {
        let mut req = client.get(&base).query(&[("pageSize", "50")]);
        if filtered && !mc_version.is_empty() {
            req = req.query(&[("gameVersion", mc_version)]);
        }
        if filtered && let Some(value) = loader_q.as_deref() {
            req = req.query(&[("modLoader", value)]);
        }
        req
    };

    let mut filtered = true;
    let mut resp = request(true)
        .send()
        .await
        .map_err(|e| format!("CurseForge 版本请求失败：{e}"))?;
    if !resp.status().is_success() {
        filtered = false;
        resp = request(false)
            .send()
            .await
            .map_err(|e| format!("CurseForge 版本请求失败：{e}"))?;
    }
    let mut body: CfFilesResponse = resp
        .error_for_status()
        .map_err(|e| format!("CurseForge 版本请求失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("CurseForge 版本解析失败：{e}"))?;
    // 镜像对不存在的 gameVersion / modLoader 组合会返回 200 + 空数组，
    // 这时也要退回全量文件列表，让用户可以手动选择不完全匹配的版本。
    if filtered && body.data.is_empty() {
        body = request(false)
            .send()
            .await
            .map_err(|e| format!("CurseForge 版本请求失败：{e}"))?
            .error_for_status()
            .map_err(|e| format!("CurseForge 版本请求失败：{e}"))?
            .json()
            .await
            .map_err(|e| format!("CurseForge 版本解析失败：{e}"))?;
    }
    let mut out: Vec<ContentVersion> = body
        .data
        .into_iter()
        .filter_map(|v| map_cf_file(v, kind, mc_version, loader))
        .collect();
    if out.is_empty() {
        return Err("CurseForge 没有返回可下载文件（作者可能关闭了第三方下载）".into());
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.compatible));
    let _ = enrich_cf_dependencies(client, &mut out).await;
    Ok(out)
}

/// 查询某个项目的可选版本，并标记是否匹配当前实例。
#[tauri::command]
pub async fn content_versions(
    project_id: String,
    source: String,
    kind: String,
    mc_version: String,
    loader: String,
) -> Result<Vec<ContentVersion>, String> {
    let client = content_client()?;
    if source.eq_ignore_ascii_case("curseforge") || source.eq_ignore_ascii_case("cf") {
        fetch_cf_versions(&client, &project_id, &kind, &mc_version, &loader).await
    } else {
        fetch_modrinth_versions(&client, &project_id, &kind, &mc_version, &loader).await
    }
}

/// 兼容旧前端：只查 Modrinth，且不区分实例。
#[tauri::command]
pub async fn project_versions(project_id: String) -> Result<Vec<ContentVersion>, String> {
    let client = content_client()?;
    fetch_modrinth_versions(&client, &project_id, "mod", "", "").await
}

/// 内容接口统一 UA，Modrinth 要求可识别的 User-Agent。
pub(crate) fn content_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.2.0 (github.com/TaijiSectLeader/rustmc-launcher)")
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())
}

/// 校验下载地址，避免内容接口被篡改后把任意地址写进本地。
pub(crate) fn validate_content_url(raw: &str, source: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(raw).map_err(|_| "下载地址无效".to_string())?;
    if url.scheme() != "https" {
        return Err("内容下载必须使用 https".into());
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let allowed = if source.eq_ignore_ascii_case("curseforge") || source.eq_ignore_ascii_case("cf")
    {
        host == "forgecdn.net"
            || host.ends_with(".forgecdn.net")
            || host == "mcimirror.top"
            || host.ends_with(".mcimirror.top")
    } else {
        host == "modrinth.com" || host.ends_with(".modrinth.com")
    };
    if !allowed {
        return Err(format!("不支持的下载域名：{host}"));
    }
    Ok(())
}

/// CurseForge 文件 ID → 官方 ForgeCDN 地址。
///
/// 文件 ID 的十进制前 4 位与其余位就是 CDN 的两级目录，例如
/// 9882491 → /files/9882/491/<fileName>。
fn curseforge_fallback_url(file_id: i64, file_name: &str) -> Option<String> {
    if file_id <= 0 || file_name.trim().is_empty() {
        return None;
    }
    let digits = file_id.to_string();
    let (head, tail) = if digits.len() > 4 {
        (&digits[..4], &digits[4..])
    } else {
        ("", digits.as_str())
    };
    let base = if head.is_empty() {
        format!("https://mediafilez.forgecdn.net/files/{tail}")
    } else {
        format!("https://mediafilez.forgecdn.net/files/{head}/{tail}")
    };
    let mut url = reqwest::Url::parse(&base).ok()?;
    url.path_segments_mut().ok()?.push(file_name);
    Some(url.to_string())
}

/// 某个版本声明的必需前置（只取 required，不含可选/内置）。
async fn version_dependencies(
    client: &reqwest::Client,
    project_id: &str,
    version_id: &str,
    source: &str,
) -> Result<Vec<ContentDependency>, String> {
    if source.eq_ignore_ascii_case("curseforge") || source.eq_ignore_ascii_case("cf") {
        let url = format!("{CF_BASE}/mods/{project_id}/files/{version_id}");
        let body: CfFileResponse = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("CurseForge 前置信息请求失败：{e}"))?
            .error_for_status()
            .map_err(|e| format!("CurseForge 前置信息请求失败：{e}"))?
            .json()
            .await
            .map_err(|e| format!("CurseForge 前置信息解析失败：{e}"))?;
        Ok(body
            .data
            .dependencies
            .into_iter()
            .filter(|d| d.mod_id > 0)
            .map(|d| {
                let kind = match d.relation_type {
                    1 => "embedded",
                    2 => "optional",
                    3 => "required",
                    5 => "incompatible",
                    _ => "optional",
                };
                ContentDependency {
                    project_id: d.mod_id.to_string(),
                    version_id: String::new(),
                    name: format!("CurseForge 项目 {}", d.mod_id),
                    icon_url: String::new(),
                    kind: kind.into(),
                }
            })
            .collect())
    } else {
        let url = format!("https://api.modrinth.com/v2/version/{version_id}");
        let v: ModrinthVersion = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Modrinth 前置信息请求失败：{e}"))?
            .error_for_status()
            .map_err(|e| format!("Modrinth 前置信息请求失败：{e}"))?
            .json()
            .await
            .map_err(|e| format!("Modrinth 前置信息解析失败：{e}"))?;
        Ok(v.dependencies
            .into_iter()
            .filter(|d| !d.dependency_type.is_empty())
            .filter_map(|d| {
                let project_id = d.project_id.unwrap_or_default();
                if project_id.is_empty() {
                    return None;
                }
                Some(ContentDependency {
                    project_id,
                    version_id: d.version_id.unwrap_or_default(),
                    name: d.file_name.unwrap_or_default(),
                    icon_url: String::new(),
                    kind: d.dependency_type,
                })
            })
            .collect())
    }
}

/// 某个版本声明的必需前置（只取 required，不含可选/内置）。
async fn required_dependencies(
    client: &reqwest::Client,
    project_id: &str,
    version_id: &str,
    source: &str,
) -> Result<Vec<ContentDependency>, String> {
    Ok(version_dependencies(client, project_id, version_id, source)
        .await?
        .into_iter()
        .filter(|d| d.kind == "required")
        .collect())
}

/// 只声明了项目、没有锁定版本时，按实例的 MC 版本 + 加载器选最新兼容文件。
async fn resolve_dependency_version(
    client: &reqwest::Client,
    project_id: &str,
    source: &str,
    mc_version: &str,
    loader: &str,
) -> Result<String, String> {
    if source.eq_ignore_ascii_case("curseforge") || source.eq_ignore_ascii_case("cf") {
        let mut queries: Vec<(&str, String)> = vec![
            ("gameVersion", mc_version.to_string()),
            ("pageSize", "50".into()),
        ];
        if let Some(kind) = cf_loader_type(loader) {
            queries.push(("modLoaderType", kind.to_string()));
        }
        let body: CfFilesResponse = client
            .get(format!("{CF_BASE}/mods/{project_id}/files"))
            .query(&queries)
            .send()
            .await
            .map_err(|e| format!("CurseForge 版本请求失败：{e}"))?
            .error_for_status()
            .map_err(|e| format!("CurseForge 版本请求失败：{e}"))?
            .json()
            .await
            .map_err(|e| format!("CurseForge 版本解析失败：{e}"))?;
        body.data
            .into_iter()
            .find(|f| {
                mc_version.is_empty()
                    || f.game_versions
                        .iter()
                        .any(|v| v.eq_ignore_ascii_case(mc_version))
            })
            .map(|f| f.id.to_string())
            .ok_or_else(|| "该前置没有适配当前游戏版本的 CurseForge 文件".to_string())
    } else {
        let url = format!("https://api.modrinth.com/v2/project/{project_id}/version");
        let list: Vec<ModrinthVersion> = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Modrinth 版本请求失败：{e}"))?
            .error_for_status()
            .map_err(|e| format!("Modrinth 版本请求失败：{e}"))?
            .json()
            .await
            .map_err(|e| format!("Modrinth 版本解析失败：{e}"))?;
        let wanted = loader.to_lowercase();
        list.into_iter()
            .find(|v| {
                (mc_version.is_empty()
                    || v.game_versions
                        .iter()
                        .any(|g| g.eq_ignore_ascii_case(mc_version)))
                    && (wanted.is_empty()
                        || wanted == "vanilla"
                        || v.loaders.is_empty()
                        || v.loaders.iter().any(|l| l.eq_ignore_ascii_case(&wanted)))
            })
            .map(|v| v.id)
            .ok_or_else(|| "该前置没有适配当前游戏版本/加载器的文件".to_string())
    }
}

/// CurseForge 的 modLoaderType 枚举。
fn cf_loader_type(loader: &str) -> Option<u8> {
    match loader.to_lowercase().as_str() {
        "forge" => Some(1),
        "fabric" => Some(4),
        "quilt" => Some(5),
        "neoforge" => Some(6),
        _ => None,
    }
}

/// 自动补全必需前置：BFS 递归安装，单个前置失败只记警告，不阻断主文件。
async fn auto_install_dependencies(
    client: &reqwest::Client,
    target: &ContentTarget,
    project_id: &str,
    version_id: &str,
    source: &str,
    app: Option<&tauri::AppHandle>,
) -> (Vec<String>, Vec<String>) {
    let mut installed = Vec::new();
    let mut warnings = Vec::new();
    let run_dir = &target.root;
    let mc_version = &target.mc_version;
    let loader = &target.loader;
    let dir = match content_dir("mod", run_dir) {
        Ok(dir) => dir,
        Err(e) => return (installed, vec![e]),
    };
    if let Err(e) = fs::create_dir_all(&dir) {
        return (installed, vec![format!("创建 mods 目录失败：{e}")]);
    }
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(project_id.to_string());
    let mut queue: VecDeque<(String, String, usize)> =
        VecDeque::from([(project_id.to_string(), version_id.to_string(), 0)]);

    while let Some((pid, vid, depth)) = queue.pop_front() {
        if crate::cancel::cancelled() {
            warnings.push(crate::cancel::CANCELED.to_string());
            break;
        }
        if depth >= 4 {
            continue;
        }
        let deps = match required_dependencies(client, &pid, &vid, source).await {
            Ok(deps) => deps,
            Err(e) => {
                warnings.push(format!("{pid}: {e}"));
                continue;
            }
        };
        for dep in deps {
            let dep_pid = dep.project_id.trim().to_string();
            if dep_pid.is_empty() || !visited.insert(dep_pid.clone()) {
                continue;
            }
            let dep_vid = if !dep.version_id.is_empty() {
                dep.version_id.clone()
            } else {
                match resolve_dependency_version(client, &dep_pid, source, mc_version, loader).await
                {
                    Ok(v) => v,
                    Err(e) => {
                        warnings.push(format!("{}: {e}", dep.name));
                        continue;
                    }
                }
            };
            let file = match resolve_content_file(client, &dep_pid, &dep_vid, source).await {
                Ok(f) => f,
                Err(e) => {
                    warnings.push(format!("{}: {e}", dep.name));
                    continue;
                }
            };
            if let Err(e) = validate_content_url(&file.url, source) {
                warnings.push(format!("{}: {e}", dep.name));
                continue;
            }
            if file.size > 256 * 1024 * 1024 {
                warnings.push(format!("{}: 前置文件超过 256MB，已跳过", dep.name));
                continue;
            }
            let file_name = safe_file_name(
                &file.file_name,
                &format!("{}-{}.jar", safe_file_name(&dep_pid, "dependency"), dep_vid),
            );
            let dest = dir.join(&file_name);
            if dest.exists() {
                continue;
            }
            emit_content_progress(app, "正在安装必需前置", &file_name, 30, 0, file.size);
            match fetch_content_with_progress(
                client,
                &file.url,
                &dest,
                &file.sha1,
                file.size,
                crate::config::load().file_threads(),
                app,
                "正在安装必需前置",
                &file_name,
            )
            .await
            {
                Ok(()) => {
                    record_content_meta(
                        run_dir, "mod", &file_name, &dep_pid, &dep_vid, source, &file.sha1,
                    );
                    let label = if dep.name.is_empty() {
                        file_name.clone()
                    } else {
                        dep.name.clone()
                    };
                    installed.push(label);
                    queue.push_back((dep_pid, dep_vid, depth + 1));
                }
                Err(e) => {
                    warnings.push(format!("{file_name}: {e}"));
                    if crate::cancel::is_cancel_error(&e) {
                        return (installed, warnings);
                    }
                }
            }
        }
    }
    (installed, warnings)
}

/// 把自动补前置的结果推给前端，主下载完成后提示用户。
fn emit_dependency_result(
    app: Option<&tauri::AppHandle>,
    installed: &[String],
    warnings: &[String],
) {
    use tauri::Emitter;
    if let Some(app) = app {
        let _ = app.emit(
            "content-dependencies",
            serde_json::json!({"installed": installed, "warnings": warnings}),
        );
    }
}

/// 解析指定版本的下载文件（下载前重新向平台确认，前端不能直接指定任意 URL）。
pub(crate) async fn resolve_content_file(
    client: &reqwest::Client,
    project_id: &str,
    version_id: &str,
    source: &str,
) -> Result<ResolvedFile, String> {
    if source.eq_ignore_ascii_case("curseforge") || source.eq_ignore_ascii_case("cf") {
        let url = format!("{CF_BASE}/mods/{project_id}/files/{version_id}");
        let body: CfFileResponse = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("CurseForge 文件信息请求失败：{e}"))?
            .error_for_status()
            .map_err(|e| format!("CurseForge 文件信息请求失败：{e}"))?
            .json()
            .await
            .map_err(|e| format!("CurseForge 文件信息解析失败：{e}"))?;
        let file = body.data;
        let file_name = file.file_name.clone();
        // 部分作者关闭了 CurseForge 第三方 API 下载，API 不返回 downloadUrl；
        // 但文件仍存在于 ForgeCDN，按文件 ID + 文件名可以还原官方 CDN 地址。
        // HMCL / Prism 对这类文件也走同样的 CDN 回退，避免整个整合包安装失败。
        let url = file
            .download_url
            .filter(|u| !u.is_empty())
            .or_else(|| curseforge_fallback_url(file.id, &file_name))
            .ok_or("该 CurseForge 文件没有公开下载地址（作者可能关闭了第三方下载）")?;
        let sha1 = file
            .hashes
            .iter()
            .find(|h| h.algo == 1)
            .map(|h| h.value.clone())
            .unwrap_or_default();
        let (mc_versions, loader_names) = split_cf_versions(&file.game_versions);
        Ok(ResolvedFile {
            url,
            file_name: file.file_name,
            sha1,
            size: file.file_length,
            game_versions: mc_versions
                .split(", ")
                .filter(|v| !v.is_empty())
                .map(|v| v.to_string())
                .collect(),
            loaders: loader_names
                .split(", ")
                .filter(|v| !v.is_empty())
                .map(|v| v.to_string())
                .collect(),
        })
    } else {
        let url = format!("https://api.modrinth.com/v2/version/{version_id}");
        let v: ModrinthVersion = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Modrinth 文件信息请求失败：{e}"))?
            .error_for_status()
            .map_err(|e| format!("Modrinth 文件信息请求失败：{e}"))?
            .json()
            .await
            .map_err(|e| format!("Modrinth 文件信息解析失败：{e}"))?;
        let file = v
            .files
            .iter()
            .find(|f| f.primary && !f.url.is_empty())
            .or_else(|| v.files.iter().find(|f| !f.url.is_empty()))
            .ok_or("该版本没有可下载文件")?;
        Ok(ResolvedFile {
            url: file.url.clone(),
            file_name: file.filename.clone(),
            sha1: file.hashes.get("sha1").cloned().unwrap_or_default(),
            size: file.size,
            game_versions: v.game_versions.clone(),
            loaders: v.loaders.clone(),
        })
    }
}

/// 内容分类对应的游戏目录（相对当前实例的游戏根目录）。
fn content_dir(kind: &str, run_dir: &Path) -> Result<PathBuf, String> {
    let name = match kind {
        "mod" => "mods",
        "shader" => "shaderpacks",
        "resourcepack" => "resourcepacks",
        "world" => "saves",
        "modpack" => "modpacks",
        _ => return Err(format!("不支持的内容分类：{kind}")),
    };
    Ok(run_dir.join(name))
}

/// 清理平台返回的文件名，禁止路径分隔符和 `..`。
pub(crate) fn safe_file_name(raw: &str, fallback: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut name: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    name = name.trim().to_string();
    if name.is_empty() || name == "." || name == ".." {
        name = fallback.to_string();
    }
    if name.len() > 180 {
        name.truncate(180);
    }
    name
}

/// 把世界压缩包解压到实例的 `saves` 目录。
///
/// 多数世界下载是 zip：有的压缩包根目录直接放 `level.dat`，有的外面再套一层
/// 世界文件夹。这里自动识别，保证解压后 Minecraft 能直接识别存档。
fn install_world_archive(archive: &Path, run_dir: &Path) -> Result<PathBuf, String> {
    if archive
        .extension()
        .is_some_and(|ext| !ext.eq_ignore_ascii_case("zip") && !ext.eq_ignore_ascii_case("mcworld"))
    {
        return Ok(archive.to_path_buf());
    }
    let file = fs::File::open(archive).map_err(|e| format!("打开世界压缩包失败：{e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("解析世界压缩包失败：{e}"))?;
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|s| s.ok().map(|name| name.to_string()))
        .collect();
    if names.is_empty() {
        return Err("世界压缩包是空的".into());
    }

    // 只有一个顶层目录且根目录没有散文件时，把它当作真正的存档目录。
    let mut tops: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut has_root_file = false;
    for name in &names {
        match name.split_once('/') {
            Some((top, rest)) => {
                if !top.is_empty() {
                    tops.insert(top);
                }
                if rest.is_empty() {
                    continue;
                }
            }
            None => has_root_file = true,
        }
    }
    let fallback = archive
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "world".into());
    // 单顶层目录时，解压要跳过这一层，否则会变成 `saves/世界名/世界名/level.dat`。
    let strip_top = if tops.len() == 1 && !has_root_file {
        tops.into_iter().next().map(str::to_string)
    } else {
        None
    };
    let folder = strip_top.clone().unwrap_or(fallback);
    let saves = run_dir.join("saves");
    fs::create_dir_all(&saves).map_err(|e| format!("创建 saves 目录失败：{e}"))?;
    let base = safe_file_name(&folder, "world");
    let mut dest = saves.join(&base);
    let mut suffix = 2;
    while dest.exists() {
        dest = saves.join(format!("{base} ({suffix})"));
        suffix += 1;
    }

    let mut extract = || -> Result<(), String> {
        fs::create_dir_all(&dest).map_err(|e| format!("创建存档目录失败：{e}"))?;
        for i in 0..zip.len() {
            let mut entry = zip
                .by_index(i)
                .map_err(|e| format!("读取压缩包条目失败：{e}"))?;
            let Some(mut rel) = entry.enclosed_name() else {
                return Err("压缩包包含非法路径".into());
            };
            if let Some(top) = strip_top.as_deref() {
                match rel.strip_prefix(top) {
                    Ok(stripped) => {
                        if stripped.as_os_str().is_empty() {
                            continue;
                        }
                        rel = stripped.to_path_buf();
                    }
                    Err(_) => return Err("压缩包目录结构异常".into()),
                }
            }
            let out = dest.join(rel);
            if entry.is_dir() {
                fs::create_dir_all(&out).map_err(|e| format!("创建目录失败：{e}"))?;
                continue;
            }
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
            }
            let mut target =
                fs::File::create(&out).map_err(|e| format!("写入存档文件失败：{e}"))?;
            std::io::copy(&mut entry, &mut target).map_err(|e| format!("解压存档文件失败：{e}"))?;
        }
        Ok(())
    };
    if let Err(e) = extract() {
        let _ = fs::remove_dir_all(&dest);
        return Err(e);
    }
    let _ = fs::remove_file(archive);
    Ok(dest)
}

/// 实例内容目录（与下载安装共用同一套目录约定）。
fn instance_content_dir(instance_id: &str, kind: &str) -> Result<PathBuf, String> {
    let meta = crate::versions::load_instance(instance_id)
        .ok_or_else(|| format!("找不到实例：{instance_id}"))?;
    content_dir(kind, &meta.run_dir())
}

/// 列出实例内已安装的模组 / 资源包 / 光影 / 存档。
#[tauri::command]
pub fn list_instance_content(
    instance_id: String,
    kind: String,
) -> Result<Vec<InstanceContentItem>, String> {
    let dir = instance_content_dir(&instance_id, &kind)?;
    let run_dir = dir.parent().map(Path::to_path_buf).unwrap_or_default();
    let index = load_meta_index(&run_dir);
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Ok(out);
    };
    for entry in entries.flatten() {
        let raw = entry.file_name().to_string_lossy().into_owned();
        if raw.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let is_dir = path.is_dir();
        let (name, enabled) = if kind == "mod" && raw.ends_with(".disabled") {
            (raw.trim_end_matches(".disabled").to_string(), false)
        } else {
            (raw, true)
        };
        let size = if is_dir {
            0
        } else {
            entry.metadata().map(|m| m.len()).unwrap_or(0)
        };
        let meta = index
            .get(&meta_key(&kind, &name))
            .cloned()
            .unwrap_or_default();
        out.push(InstanceContentItem {
            name,
            kind: kind.clone(),
            enabled,
            size,
            is_dir,
            project_id: meta.project_id,
            version_id: meta.version_id,
            source: meta.source,
        });
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    Ok(out)
}

/// 在系统文件管理器中打开实例内容目录。
#[tauri::command]
pub fn open_instance_content_dir(instance_id: String, kind: String) -> Result<(), String> {
    let dir = instance_content_dir(&instance_id, &kind)?;
    fs::create_dir_all(&dir).map_err(|e| format!("创建内容目录失败：{e}"))?;
    open_folder(&dir)
}

/// 启用 / 禁用模组（通过 `.disabled` 后缀，和 HMCL 的行为一致）。
#[tauri::command]
pub fn set_instance_content_enabled(
    instance_id: String,
    kind: String,
    name: String,
    enabled: bool,
) -> Result<(), String> {
    if kind != "mod" {
        return Err("只有模组支持启用 / 禁用".into());
    }
    let dir = instance_content_dir(&instance_id, &kind)?;
    let safe = safe_file_name(&name, "");
    if safe.is_empty() || safe != name {
        return Err("文件名无效".into());
    }
    let active = dir.join(&safe);
    let disabled = dir.join(format!("{safe}.disabled"));
    if enabled {
        if active.exists() {
            return Ok(());
        }
        if !disabled.exists() {
            return Err("模组文件不存在".into());
        }
        fs::rename(&disabled, &active).map_err(|e| format!("启用模组失败：{e}"))
    } else {
        if disabled.exists() {
            return Ok(());
        }
        if !active.exists() {
            return Err("模组文件不存在".into());
        }
        fs::rename(&active, &disabled).map_err(|e| format!("禁用模组失败：{e}"))
    }
}

/// 删除实例内容（文件或整个存档目录）。
#[tauri::command]
pub fn delete_instance_content(
    instance_id: String,
    kind: String,
    name: String,
) -> Result<(), String> {
    let dir = instance_content_dir(&instance_id, &kind)?;
    let safe = safe_file_name(&name, "");
    if safe.is_empty() || safe != name {
        return Err("文件名无效".into());
    }
    let mut target = dir.join(&safe);
    if !target.exists() {
        // 已禁用的模组在磁盘上是 `<name>.disabled`，删除时也要能找到。
        let disabled = dir.join(format!("{safe}.disabled"));
        if disabled.exists() {
            target = disabled;
        } else {
            return Err("内容不存在".into());
        }
    }
    if target.is_dir() {
        fs::remove_dir_all(&target).map_err(|e| format!("删除失败：{e}"))?;
    } else {
        fs::remove_file(&target).map_err(|e| format!("删除失败：{e}"))?;
    }
    remove_content_meta(&instance_id, &kind, &safe);
    Ok(())
}

/// 从本地文件导入内容到实例目录。
///
/// 支持一次拖入多个文件；每个文件独立校验、独立复制，单个失败只返回该条错误，
/// 不会让整批导入中断。模组只接受 `.jar`，资源包 / 光影只接受 `.zip`。
#[tauri::command]
pub fn import_instance_content(
    instance_id: String,
    kind: String,
    paths: Vec<String>,
) -> Vec<ContentImportResult> {
    let mut out = Vec::with_capacity(paths.len());
    let allowed_ext: &[&str] = match kind.as_str() {
        "mod" => &["jar"],
        "resourcepack" | "shader" => &["zip"],
        _ => {
            return paths
                .into_iter()
                .map(|path| ContentImportResult {
                    name: file_label(&path),
                    path,
                    ok: false,
                    message: "这个内容分类不支持本地文件导入".into(),
                })
                .collect();
        }
    };

    let dir = match instance_content_dir(&instance_id, &kind) {
        Ok(dir) => dir,
        Err(err) => {
            return paths
                .into_iter()
                .map(|path| ContentImportResult {
                    name: file_label(&path),
                    path,
                    ok: false,
                    message: err.clone(),
                })
                .collect();
        }
    };
    if let Err(err) = fs::create_dir_all(&dir) {
        return paths
            .into_iter()
            .map(|path| ContentImportResult {
                name: file_label(&path),
                path,
                ok: false,
                message: format!("创建内容目录失败：{err}"),
            })
            .collect();
    }

    for path in paths {
        let label = file_label(&path);
        let src = PathBuf::from(&path);
        let result = (|| -> Result<String, String> {
            let meta = fs::metadata(&src).map_err(|e| format!("读取源文件失败：{e}"))?;
            if !meta.is_file() {
                return Err("只能导入文件，不能导入文件夹".into());
            }
            let ext = src
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if !allowed_ext.iter().any(|allowed| ext == *allowed) {
                let expected = allowed_ext
                    .iter()
                    .map(|e| format!(".{e}"))
                    .collect::<Vec<_>>()
                    .join(" / ");
                return Err(format!("只接受 {expected} 文件"));
            }
            let raw_name = src
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .ok_or_else(|| "文件名无效".to_string())?;
            let name = safe_file_name(&raw_name, "");
            if name.is_empty() || name != raw_name {
                return Err("文件名包含不支持的字符".into());
            }
            let dest = dir.join(&name);
            if dest.exists() || dir.join(format!("{name}.disabled")).exists() {
                return Err("同名文件已存在，请先删除或改名".into());
            }
            // 防止把实例目录里的文件拖回自己：复制到同一路径会失败或产生空文件。
            if src
                .canonicalize()
                .ok()
                .is_some_and(|src| src.parent() == dir.canonicalize().ok().as_deref())
            {
                return Err("文件已经在当前内容目录中".into());
            }
            fs::copy(&src, &dest).map_err(|e| format!("复制文件失败：{e}"))?;
            Ok(dest.to_string_lossy().into_owned())
        })();

        match result {
            Ok(dest) => {
                remove_content_meta(&instance_id, &kind, &label);
                out.push(ContentImportResult {
                    name: label,
                    path: dest,
                    ok: true,
                    message: "已导入".into(),
                })
            }
            Err(message) => out.push(ContentImportResult {
                name: label,
                path,
                ok: false,
                message,
            }),
        }
    }
    out
}

/// 批量启用 / 禁用模组。返回每个条目的处理结果。
#[tauri::command]
pub fn set_instance_content_enabled_batch(
    instance_id: String,
    kind: String,
    names: Vec<String>,
    enabled: bool,
) -> Vec<ContentBatchResult> {
    names
        .into_iter()
        .map(|name| {
            match set_instance_content_enabled(
                instance_id.clone(),
                kind.clone(),
                name.clone(),
                enabled,
            ) {
                Ok(()) => ContentBatchResult {
                    name,
                    ok: true,
                    message: if enabled { "已启用" } else { "已禁用" }.into(),
                },
                Err(message) => ContentBatchResult {
                    name,
                    ok: false,
                    message,
                },
            }
        })
        .collect()
}

/// 批量删除内容。
#[tauri::command]
pub fn delete_instance_content_batch(
    instance_id: String,
    kind: String,
    names: Vec<String>,
) -> Vec<ContentBatchResult> {
    names
        .into_iter()
        .map(|name| {
            match delete_instance_content(instance_id.clone(), kind.clone(), name.clone()) {
                Ok(()) => ContentBatchResult {
                    name,
                    ok: true,
                    message: "已删除".into(),
                },
                Err(message) => ContentBatchResult {
                    name,
                    ok: false,
                    message,
                },
            }
        })
        .collect()
}

fn file_label(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string())
}

/// 在所有兼容版本里挑出“比当前版本更新”的最新版本。
///
/// 不能只取列表里第一个与当前 ID 不同的版本：Modrinth / CurseForge 返回的
/// 顺序不保证是严格时间倒序，当前版本恰好是最新时，第一个不同项往往是旧版。
/// 这里用发布日期比较，避免把“更新”做成降级。
fn latest_newer_version(versions: &[ContentVersion], current_id: &str) -> Option<ContentVersion> {
    // 找不到当前版本时不要猜：平台可能只返回最近 50 个文件，盲目取“最新”
    // 可能在旧版本上触发降级。宁可这次不提示，也不装错版本。
    let current_date = versions
        .iter()
        .find(|v| v.version_id == current_id)
        .map(|v| v.date.as_str())?;
    versions
        .iter()
        .filter(|v| v.compatible && v.version_id != current_id)
        .filter(|v| v.date.as_str() > current_date)
        .max_by(|a, b| a.date.cmp(&b.date))
        .cloned()
}

/// 检查实例内已安装内容的可用更新。
#[tauri::command]
pub async fn check_content_updates(instance_id: String) -> Result<Vec<ContentUpdateInfo>, String> {
    let meta = crate::versions::load_instance(&instance_id)
        .ok_or_else(|| format!("找不到实例：{instance_id}"))?;
    let run_dir = meta.run_dir();
    let index = load_meta_index(&run_dir);
    let client = content_client()?;
    let mut out = Vec::new();
    for item in index.values() {
        if !matches!(item.kind.as_str(), "mod" | "resourcepack" | "shader")
            || item.project_id.is_empty()
            || item.source.is_empty()
        {
            continue;
        }
        let Ok(dir) = content_dir(&item.kind, &run_dir) else {
            continue;
        };
        if !dir.join(&item.file_name).exists()
            && !dir.join(format!("{}.disabled", item.file_name)).exists()
        {
            continue;
        }
        let versions = if item.source.eq_ignore_ascii_case("curseforge")
            || item.source.eq_ignore_ascii_case("cf")
        {
            fetch_cf_versions(
                &client,
                &item.project_id,
                &item.kind,
                &meta.local.mc_version,
                &meta.local.loader,
            )
            .await
        } else {
            fetch_modrinth_versions(
                &client,
                &item.project_id,
                &item.kind,
                &meta.local.mc_version,
                &meta.local.loader,
            )
            .await
        };
        let Ok(versions) = versions else {
            continue;
        };
        let current_name = versions
            .iter()
            .find(|v| v.version_id == item.version_id)
            .map(|v| v.name.clone())
            .unwrap_or_else(|| item.version_id.clone());
        let latest = latest_newer_version(&versions, &item.version_id);
        if let Some(latest) = latest {
            out.push(ContentUpdateInfo {
                name: item.file_name.clone(),
                kind: item.kind.clone(),
                project_id: item.project_id.clone(),
                current_version_id: item.version_id.clone(),
                current_name,
                latest_version_id: latest.version_id,
                latest_name: latest.name,
                latest_date: latest.date,
                latest_release_type: latest.release_type,
                source: item.source.clone(),
            });
        }
    }
    Ok(out)
}

/// 读取某个版本的更新说明。Modrinth 直接返回 Markdown；CurseForge 的
/// changelog 是 HTML，这里去掉标签后按纯文本展示，避免前端注入。
#[tauri::command]
pub async fn content_update_changelog(
    project_id: String,
    version_id: String,
    source: String,
) -> Result<String, String> {
    let client = content_client()?;
    if source.eq_ignore_ascii_case("curseforge") || source.eq_ignore_ascii_case("cf") {
        let url = format!("{CF_BASE}/mods/{project_id}/files/{version_id}/changelog");
        let resp = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("CurseForge 更新说明请求失败：{e}"))?;
        // 当前 MCIM 镜像没有实现 changelog 子接口，返回 404 时按“没有说明”处理，
        // 不要让用户看到一个报错弹窗。
        if !resp.status().is_success() {
            return Ok(String::new());
        }
        let body: CfChangelogResponse = resp
            .json()
            .await
            .map_err(|e| format!("CurseForge 更新说明解析失败：{e}"))?;
        return Ok(strip_html_basic(&body.data));
    }
    let url = format!("https://api.modrinth.com/v2/version/{version_id}");
    let version: ModrinthVersion = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Modrinth 更新说明请求失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("Modrinth 更新说明请求失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("Modrinth 更新说明解析失败：{e}"))?;
    Ok(version.changelog)
}

/// 去掉 CurseForge changelog 里的 HTML 标签，保留段落和列表换行。
fn strip_html_basic(input: &str) -> String {
    let mut text = input.to_string();
    for (from, to) in [
        ("<br />", "\n"),
        ("<br/>", "\n"),
        ("<br>", "\n"),
        ("</p>", "\n"),
        ("</li>", "\n"),
        ("<li>", "• "),
        ("</div>", "\n"),
    ] {
        text = text.replace(from, to);
    }
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    for ch in text.chars() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// 更新一个已安装内容：先下载新版本，成功后再删除旧文件，失败不会破坏旧版本。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn update_instance_content(
    instance_id: String,
    kind: String,
    project_id: String,
    version_id: String,
    source: String,
    old_name: String,
    task_id: Option<String>,
    app: tauri::AppHandle,
) -> Result<String, String> {
    crate::cancel::with_task(
        task_id,
        update_instance_content_inner(
            instance_id,
            kind,
            project_id,
            version_id,
            source,
            old_name,
            Some(&app),
        ),
    )
    .await
}

async fn update_instance_content_inner(
    instance_id: String,
    kind: String,
    project_id: String,
    version_id: String,
    source: String,
    old_name: String,
    app: Option<&tauri::AppHandle>,
) -> Result<String, String> {
    let meta = crate::versions::load_instance(&instance_id)
        .ok_or_else(|| format!("找不到实例：{instance_id}"))?;
    let old_name = safe_file_name(&old_name, "");
    let old_dir = content_dir(&kind, &meta.run_dir()).ok();
    let new_path = download_content_inner(
        project_id,
        version_id,
        kind.clone(),
        source,
        instance_id.clone(),
        app,
    )
    .await?;
    if let Some(dir) = old_dir
        && !old_name.is_empty()
    {
        for candidate in [
            dir.join(&old_name),
            dir.join(format!("{old_name}.disabled")),
        ] {
            if candidate.exists() && candidate.to_string_lossy() != new_path {
                let _ = fs::remove_file(&candidate);
            }
        }
    }
    remove_content_meta(&instance_id, &kind, &old_name);
    Ok(new_path)
}

/// 内容安装目标：游戏实例或独立服务器目录。
#[derive(Debug, Clone)]
struct ContentTarget {
    root: PathBuf,
    mc_version: String,
    loader: String,
    is_server: bool,
}

impl ContentTarget {
    fn for_instance(instance_id: &str) -> Result<Self, String> {
        let meta = crate::versions::load_instance(instance_id)
            .ok_or_else(|| format!("找不到实例：{instance_id}"))?;
        Ok(Self {
            root: meta.run_dir(),
            mc_version: meta.local.mc_version.clone(),
            loader: meta.local.loader.clone(),
            is_server: false,
        })
    }

    fn for_server(server_id: &str) -> Result<Self, String> {
        let (root, mc_version, loader, _name) = crate::server::content_target(server_id)?;
        Ok(Self {
            root,
            mc_version,
            loader,
            is_server: true,
        })
    }
}

/// 装到独立服务器前的硬校验：文件声明的 MC 版本 / 加载器必须包含服务端环境。
/// 前端按钮已经过滤过一次，这里再拦一次，避免任务队列或旧界面绕过 UI 装错版本。
fn validate_server_content(
    file: &ResolvedFile,
    kind: &str,
    target: &ContentTarget,
) -> Result<(), String> {
    if !target.is_server || kind != "mod" {
        return Ok(());
    }
    if !file.game_versions.is_empty()
        && !file
            .game_versions
            .iter()
            .any(|v| v.eq_ignore_ascii_case(&target.mc_version))
    {
        return Err(format!(
            "这个模组文件不支持服务器的 Minecraft {}（文件声明：{}）",
            target.mc_version,
            file.game_versions.join(", ")
        ));
    }
    if !file.loaders.is_empty()
        && !file
            .loaders
            .iter()
            .any(|l| l.eq_ignore_ascii_case(&target.loader))
    {
        return Err(format!(
            "这个模组文件不支持服务器的加载器 {}（文件声明：{}）",
            target.loader,
            file.loaders.join(", ")
        ));
    }
    Ok(())
}

/// 解析安装计划：主文件 + 递归必需前置 + 明显冲突，不落盘。
#[tauri::command]
pub async fn plan_content_install(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    instance_id: String,
    dep_overrides: Option<Vec<DepSelection>>,
) -> Result<ContentInstallPlan, String> {
    let target = ContentTarget::for_instance(&instance_id)?;
    plan_content_install_target(
        project_id,
        version_id,
        kind,
        source,
        target,
        &dep_override_map(dep_overrides.as_deref()),
    )
    .await
}

/// 预览“安装到独立服务器”的依赖和冲突，不写入任何文件。
#[tauri::command]
pub async fn plan_content_install_server(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    server_id: String,
    dep_overrides: Option<Vec<DepSelection>>,
) -> Result<ContentInstallPlan, String> {
    let target = ContentTarget::for_server(&server_id)?;
    plan_content_install_target(
        project_id,
        version_id,
        kind,
        source,
        target,
        &dep_override_map(dep_overrides.as_deref()),
    )
    .await
}

async fn plan_content_install_target(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    target: ContentTarget,
    overrides: &HashMap<String, String>,
) -> Result<ContentInstallPlan, String> {
    let client = content_client()?;
    let run_dir = target.root.clone();
    let mc_version = target.mc_version.clone();
    let loader = target.loader.clone();
    // 非模组不按加载器过滤版本。
    let filter_loader = if kind == "mod" {
        loader.as_str()
    } else {
        ""
    };
    let main_dep = resolve_dep_candidate(
        &client,
        &project_id,
        &version_id,
        &source,
        &mc_version,
        filter_loader,
    )
    .await?;
    let file = main_dep.file.clone();
    validate_content_url(&file.url, &source)?;
    validate_server_content(&file, &kind, &target)?;
    if file.size > 512 * 1024 * 1024 {
        return Err("文件超过 512MB，已停止安装".into());
    }
    let dir = content_dir(&kind, &run_dir)?;
    fs::create_dir_all(&dir).map_err(|e| format!("创建内容目录失败：{e}"))?;
    let file_name = safe_file_name(
        &file.file_name,
        &format!(
            "{}-{}.jar",
            safe_file_name(&project_id, "content"),
            version_id
        ),
    );
    let dest = dir.join(&file_name);
    let main_installed = crate::download::file_ok(&dest, &file.sha1, file.size);
    let mut total_size = if main_installed { 0 } else { file.size };
    let main = ContentPlanItem {
        project_id: project_id.clone(),
        version_id: version_id.clone(),
        name: String::new(),
        icon_url: String::new(),
        version_name: main_dep.version_name.clone(),
        file_name: file_name.clone(),
        size: file.size,
        installed: main_installed,
        installed_version_id: String::new(),
        installed_file: String::new(),
        pinned: true,
        role: "main".into(),
        depth: 0,
    };

    let mut dependencies: Vec<ContentPlanItem> = Vec::new();
    let mut warnings = Vec::new();
    let mut conflicts = Vec::new();
    if dest.exists() && !main_installed {
        warnings.push(format!(
            "{} 已存在但校验不一致，安装会覆盖这个文件",
            file_name
        ));
    }

    if kind == "mod" {
        let mut visited: HashSet<String> = HashSet::new();
        visited.insert(project_id.clone());
        let mut queue: VecDeque<(String, String, usize)> =
            VecDeque::from([(project_id.clone(), version_id.clone(), 0)]);
        while let Some((pid, vid, depth)) = queue.pop_front() {
            if depth >= 4 {
                continue;
            }
            let deps = match version_dependencies(&client, &pid, &vid, &source).await {
                Ok(deps) => deps,
                Err(e) => {
                    warnings.push(format!("{pid}: {e}"));
                    continue;
                }
            };
            for dep in deps {
                let dep_pid = dep.project_id.trim().to_string();
                if dep_pid.is_empty() {
                    continue;
                }
                if dep.kind == "incompatible" {
                    conflicts.push(format!(
                        "{} 声明与 {} 不兼容",
                        if pid == project_id {
                            "该模组"
                        } else {
                            pid.as_str()
                        },
                        if dep.name.is_empty() {
                            dep_pid.as_str()
                        } else {
                            dep.name.as_str()
                        }
                    ));
                    continue;
                }
                // 必需 + 可选都列出来，让用户自己决定（HMCL 的做法）。
                if dep.kind != "required" && dep.kind != "optional" {
                    continue;
                }
                if !visited.insert(dep_pid.clone()) {
                    continue;
                }
                let user_pick = overrides
                    .get(&dep_pid)
                    .cloned()
                    .filter(|v| !v.is_empty());
                let preferred = user_pick
                    .clone()
                    .or_else(|| {
                        if dep.version_id.is_empty() {
                            None
                        } else {
                            Some(dep.version_id.clone())
                        }
                    })
                    .unwrap_or_default();
                let resolved = match resolve_dep_candidate(
                    &client,
                    &dep_pid,
                    &preferred,
                    &source,
                    &mc_version,
                    filter_loader,
                )
                .await
                {
                    Ok(v) => v,
                    Err(e) => {
                        warnings.push(format!(
                            "{}: {e}",
                            if dep.name.is_empty() {
                                dep_pid.as_str()
                            } else {
                                dep.name.as_str()
                            }
                        ));
                        continue;
                    }
                };
                if let Err(e) = validate_content_url(&resolved.file.url, &source) {
                    warnings.push(format!("{}: {e}", dep.name));
                    continue;
                }
                if resolved.file.size > 256 * 1024 * 1024 {
                    warnings.push(format!("{}: 前置文件超过 256MB，已跳过", dep.name));
                    continue;
                }
                let dep_name = safe_file_name(
                    &resolved.file.file_name,
                    &format!(
                        "{}-{}.jar",
                        safe_file_name(&dep_pid, "dependency"),
                        resolved.version_id
                    ),
                );
                let dep_dest = dir.join(&dep_name);
                let exact = crate::download::file_ok(&dep_dest, &resolved.file.sha1, resolved.file.size);
                let installed_meta = installed_content_for_project(&run_dir, &dep_pid);
                let installed_version_id = installed_meta
                    .as_ref()
                    .map(|m| m.version_id.clone())
                    .unwrap_or_default();
                let installed_file = installed_meta
                    .as_ref()
                    .map(|m| m.file_name.clone())
                    .unwrap_or_default();
                // 同项目的其他版本已装时不算“已存在”，因为文件名不同，
                // 安装会替换掉旧文件，这里照常计入下载量。
                let installed = exact
                    && (installed_version_id.is_empty()
                        || installed_version_id == resolved.version_id);
                if !installed {
                    total_size = total_size.saturating_add(resolved.file.size);
                }
                dependencies.push(ContentPlanItem {
                    project_id: dep_pid.clone(),
                    version_id: resolved.version_id.clone(),
                    name: if dep.name.is_empty() {
                        dep_pid.clone()
                    } else {
                        dep.name.clone()
                    },
                    icon_url: dep.icon_url.clone(),
                    version_name: resolved.version_name.clone(),
                    file_name: dep_name,
                    size: resolved.file.size,
                    installed,
                    installed_version_id,
                    installed_file,
                    pinned: !preferred.is_empty(),
                    role: if dep.kind == "required" {
                        "required".into()
                    } else {
                        "optional".into()
                    },
                    depth: (depth + 1) as u32,
                });
                if dep.kind == "required" {
                    queue.push_back((dep_pid, resolved.version_id, depth + 1));
                }
            }
        }
    }

    // 批量补全项目标题与图标，失败不影响计划本身。
    let mut ids: Vec<String> = dependencies.iter().map(|d| d.project_id.clone()).collect();
    ids.push(project_id.clone());
    let info = project_info_map(&client, &ids, &source).await;
    let mut main = main;
    if let Some((name, icon)) = info.get(&project_id) {
        main.name = name.clone();
        main.icon_url = icon.clone();
    }
    if main.name.is_empty() {
        main.name = project_id.clone();
    }
    if let Some(meta) = installed_content_for_project(&run_dir, &project_id) {
        main.installed_version_id = meta.version_id;
        main.installed_file = meta.file_name;
    }
    for dep in &mut dependencies {
        if let Some((name, icon)) = info.get(&dep.project_id) {
            dep.name = name.clone();
            if dep.icon_url.is_empty() {
                dep.icon_url = icon.clone();
            }
        }
    }
    dependencies.sort_by(|a, b| {
        a.depth
            .cmp(&b.depth)
            .then_with(|| (a.role == "optional").cmp(&(b.role == "optional")))
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(ContentInstallPlan {
        main,
        dependencies,
        warnings,
        blocked: !conflicts.is_empty(),
        conflicts,
        total_size,
        target_dir: dir.display().to_string(),
        mc_version,
        loader,
        kind,
    })
}

/// 下载指定内容并安装到当前实例的游戏目录。
///
/// 返回实际落盘路径；世界压缩包会解压到 `saves`，其余文件保持原样。
/// 失败时不会留下 `.part` 之外的文件。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn download_content(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    instance_id: String,
    task_id: Option<String>,
    with_dependencies: Option<bool>,
    app: tauri::AppHandle,
) -> Result<String, String> {
    crate::cancel::with_task(
        task_id,
        download_content_inner_opts(
            project_id,
            version_id,
            kind,
            source,
            instance_id,
            with_dependencies.unwrap_or(true),
            Some(&app),
        ),
    )
    .await
}

/// 下载内容并安装到独立服务器的 `mods` 目录。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn download_content_server(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    server_id: String,
    task_id: Option<String>,
    with_dependencies: Option<bool>,
    app: tauri::AppHandle,
) -> Result<String, String> {
    let target = ContentTarget::for_server(&server_id)?;
    crate::cancel::with_task(
        task_id,
        download_content_target(
            project_id,
            version_id,
            kind,
            source,
            target,
            Some(&app),
            with_dependencies.unwrap_or(true),
        ),
    )
    .await
}

/// 按用户手动勾选的前置安装内容（HMCL 式：只装选中的前置，可逐个指定版本）。
///
/// `dependencies` 为空表示只装主文件；安装前前端已经用 `plan_content_install`
/// 把前置列给用户确认过，这里不再自动补全。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn download_content_selected(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    instance_id: Option<String>,
    server_id: Option<String>,
    dependencies: Vec<DepSelection>,
    task_id: Option<String>,
    app: tauri::AppHandle,
) -> Result<String, String> {
    let target = match (server_id.as_deref(), instance_id.as_deref()) {
        (Some(sid), _) if !sid.is_empty() => ContentTarget::for_server(sid)?,
        (_, Some(iid)) if !iid.is_empty() => ContentTarget::for_instance(iid)?,
        _ => return Err("请先选择要安装到的实例或服务器".into()),
    };
    crate::cancel::with_task(
        task_id,
        install_content_with_selected_deps(
            project_id,
            version_id,
            kind,
            source,
            target,
            dependencies,
            Some(&app),
        ),
    )
    .await
}

/// 安装主文件 + 用户勾选的前置。
async fn install_content_with_selected_deps(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    target: ContentTarget,
    dependencies: Vec<DepSelection>,
    app: Option<&tauri::AppHandle>,
) -> Result<String, String> {
    // 主文件先装：这样前置缺失时也能看到主文件已就位，和 HMCL 的提示逻辑一致。
    let main_path = download_content_target(
        project_id.clone(),
        version_id.clone(),
        kind.clone(),
        source.clone(),
        target.clone(),
        app,
        false,
    )
    .await?;
    if kind != "mod" || dependencies.is_empty() {
        return Ok(main_path);
    }
    let client = content_client()?;
    let run_dir = target.root.clone();
    let dir = content_dir("mod", &run_dir)?;
    fs::create_dir_all(&dir).map_err(|e| format!("创建 mods 目录失败：{e}"))?;
    let mut installed: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let total = dependencies.len();
    for (index, dep) in dependencies.iter().enumerate() {
        if crate::cancel::check().is_err() {
            warnings.push(crate::cancel::CANCELED.to_string());
            break;
        }
        let pid = dep.project_id.trim();
        if pid.is_empty() || pid == project_id {
            continue;
        }
        let progress = 30 + ((index as u64 * 60) / total.max(1) as u64) as u8;
        let resolved = match resolve_dep_candidate(
            &client,
            pid,
            dep.version_id.trim(),
            &source,
            &target.mc_version,
            &target.loader,
        )
        .await
        {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("{pid}: {e}"));
                continue;
            }
        };
        if let Err(e) = validate_content_url(&resolved.file.url, &source) {
            warnings.push(format!("{pid}: {e}"));
            continue;
        }
        let file_name = safe_file_name(
            &resolved.file.file_name,
            &format!("{}-{}.jar", safe_file_name(pid, "dependency"), resolved.version_id),
        );
        emit_content_progress(
            app,
            "正在安装前置模组",
            &file_name,
            progress,
            0,
            resolved.file.size,
        );
        let dest = dir.join(&file_name);
        let threads = crate::config::load().file_threads();
        if let Err(e) = fetch_content_with_progress(
            &client,
            &resolved.file.url,
            &dest,
            &resolved.file.sha1,
            resolved.file.size,
            threads,
            app,
            "正在安装前置模组",
            &file_name,
        )
        .await
        {
            warnings.push(format!("{pid}: {e}"));
            continue;
        }
        // 同项目的旧版本文件删掉，避免 mods 里出现两个版本导致启动崩溃。
        if let Some(old) = installed_content_for_project(&run_dir, pid)
            && old.file_name != file_name
        {
            let old_path = dir.join(&old.file_name);
            let _ = fs::remove_file(&old_path);
            remove_content_meta_from_dir(&run_dir, "mod", &old.file_name);
        }
        record_content_meta(
            &run_dir,
            "mod",
            &file_name,
            pid,
            &resolved.version_id,
            &source,
            &resolved.file.sha1,
        );
        installed.push(resolved.version_name.clone());
    }
    emit_dependency_result(app, &installed, &warnings);
    Ok(main_path)
}

/// 下载实现本体（可脱离 AppHandle 测试）。
pub async fn download_content_inner(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    instance_id: String,
    app: Option<&tauri::AppHandle>,
) -> Result<String, String> {
    download_content_inner_opts(project_id, version_id, kind, source, instance_id, true, app).await
}

async fn download_content_inner_opts(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    instance_id: String,
    include_dependencies: bool,
    app: Option<&tauri::AppHandle>,
) -> Result<String, String> {
    let target = ContentTarget::for_instance(&instance_id)?;
    download_content_target(
        project_id,
        version_id,
        kind,
        source,
        target,
        app,
        include_dependencies,
    )
    .await
}

async fn download_content_target(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    target: ContentTarget,
    app: Option<&tauri::AppHandle>,
    include_dependencies: bool,
) -> Result<String, String> {
    let run_dir = &target.root;
    let client = content_client()?;
    let file = resolve_content_file(&client, &project_id, &version_id, &source).await?;
    validate_content_url(&file.url, &source)?;
    validate_server_content(&file, &kind, &target)?;
    if file.size > 512 * 1024 * 1024 {
        return Err("文件超过 512MB，已停止下载".into());
    }

    let dir = content_dir(&kind, run_dir)?;
    fs::create_dir_all(&dir).map_err(|e| format!("创建内容目录失败：{e}"))?;
    let file_name = safe_file_name(
        &file.file_name,
        &format!(
            "{}-{}.jar",
            safe_file_name(&project_id, "content"),
            version_id
        ),
    );
    let dest = dir.join(&file_name);
    let already_installed = crate::download::file_ok(&dest, &file.sha1, file.size);
    emit_content_progress(
        app,
        &format!("正在下载{}", kind_label(&kind)),
        &file_name,
        5,
        0,
        file.size,
    );
    let threads = crate::config::load().file_threads();
    let fetched = fetch_content_with_progress(
        &client,
        &file.url,
        &dest,
        &file.sha1,
        file.size,
        threads,
        app,
        &format!("正在下载{}", kind_label(&kind)),
        &file_name,
    )
    .await;
    if let Err(err) = fetched {
        if !already_installed {
            let _ = fs::remove_file(&dest);
        }
        return Err(err);
    }
    if let Err(err) = crate::cancel::check() {
        if !already_installed {
            let _ = fs::remove_file(&dest);
        }
        return Err(err);
    }
    if matches!(kind.as_str(), "mod" | "resourcepack" | "shader") {
        record_content_meta(
            run_dir,
            &kind,
            &file_name,
            &project_id,
            &version_id,
            &source,
            &file.sha1,
        );
    }
    emit_content_progress(
        app,
        &format!("{}下载完成", kind_label(&kind)),
        &file_name,
        95,
        file.size,
        file.size,
    );
    if kind == "mod" && include_dependencies {
        let (installed, warnings) =
            auto_install_dependencies(&client, &target, &project_id, &version_id, &source, app)
                .await;
        emit_dependency_result(app, &installed, &warnings);
        if let Err(err) = crate::cancel::check() {
            if !already_installed {
                let _ = fs::remove_file(&dest);
                remove_content_meta_from_dir(run_dir, &kind, &file_name);
            }
            return Err(err);
        }
    }
    if kind == "world" {
        return install_world_archive(&dest, run_dir).map(|p| p.to_string_lossy().into_owned());
    }
    Ok(dest.to_string_lossy().into_owned())
}

/// 内容下载的统一进度事件：百分比和字节分开发，任务栏可以同时显示速度和当前文件。
fn emit_content_progress(
    app: Option<&tauri::AppHandle>,
    stage: &str,
    detail: &str,
    progress: u8,
    bytes_done: u64,
    bytes_total: u64,
) {
    use tauri::Emitter;
    if let Some(app) = app {
        let _ = app.emit(
            "content-progress",
            serde_json::json!({
                "stage": stage,
                "detail": detail,
                "progress": progress,
                "done": 0,
                "total": 0,
                "bytes_done": bytes_done,
                "bytes_total": bytes_total,
            }),
        );
    }
}

/// 下载单个内容文件，并在下载期间轮询 `.part` 大小，实时上报速度。
#[allow(clippy::too_many_arguments)]
async fn fetch_content_with_progress(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    sha1: &str,
    size: u64,
    threads: usize,
    app: Option<&tauri::AppHandle>,
    stage: &str,
    detail: &str,
) -> Result<(), String> {
    if app.is_none() {
        return crate::download::fetch_to_file(client, url, dest, sha1, size, threads).await;
    }
    let fetch = crate::download::fetch_to_file(client, url, dest, sha1, size, threads);
    tokio::pin!(fetch);
    loop {
        tokio::select! {
            res = &mut fetch => break res,
            _ = tokio::time::sleep(std::time::Duration::from_millis(350)) => {
                if crate::cancel::cancelled() {
                    break Err(crate::cancel::CANCELED.to_string());
                }
                let done = crate::download::partial_bytes(dest).min(size);
                let pct = match done.saturating_mul(87).checked_div(size) {
                    Some(v) => 5 + v as u8,
                    None => 30,
                };
                emit_content_progress(app, stage, detail, pct.min(92), done, size);
            }
        }
    }
}

/// 展开 `~` 或相对路径，得到可用于创建目录的绝对路径。
fn expand_download_path(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if raw.is_empty() {
        return PathBuf::new();
    }
    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(rest);
    }
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(path)
    }
}

/// 没有指定保存位置时的默认下载目录（旧队列任务或调用方未传 save_path 时使用）：
/// 系统下载目录下的 `MC Weather Launcher`。
pub fn content_download_root() -> PathBuf {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(std::env::temp_dir)
        .join("MC Weather Launcher")
}

/// 同名文件不覆盖，追加 `(1)`、`(2)`。
fn unique_dest(dir: &Path, file_name: &str) -> PathBuf {
    let first = dir.join(file_name);
    if !first.exists() {
        return first;
    }
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "content".into());
    let ext = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    for i in 1..10_000 {
        let candidate = dir.join(format!("{stem} ({i}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-new{ext}"))
}

pub(crate) fn open_folder(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(dir)
        .status();
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(dir).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = std::process::Command::new("xdg-open").arg(dir).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err("打开目录失败".into()),
        Err(e) => Err(format!("打开目录失败：{e}")),
    }
}

/// 计算“下载到本地”的最终保存路径。
///
/// - 传了 `save_path`（用户在系统保存对话框里选的位置）：原样保存到该文件；如果选的是
///   一个目录，就在目录里按默认文件名保存并自动避开同名文件。
/// - 没传 `save_path`：回退到系统下载目录下的 `MC Weather Launcher`，不覆盖同名文件。
fn prepare_export_dest(
    save_path: Option<&str>,
    default_file_name: &str,
) -> Result<PathBuf, String> {
    if let Some(raw) = save_path.map(str::trim).filter(|s| !s.is_empty()) {
        let path = expand_download_path(raw);
        let trailing_sep = raw.ends_with('/') || raw.ends_with('\\');
        if trailing_sep || path.is_dir() {
            fs::create_dir_all(&path).map_err(|e| format!("创建保存目录失败：{e}"))?;
            return Ok(unique_dest(&path, default_file_name));
        }
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| format!("创建保存目录失败：{e}"))?;
        }
        return Ok(path);
    }
    let dir = content_download_root();
    fs::create_dir_all(&dir).map_err(|e| format!("创建下载目录失败：{e}"))?;
    Ok(unique_dest(&dir, default_file_name))
}

/// 把内容文件下载到用户选择的位置（未选择时回退默认下载目录），不安装到任何实例；
/// 整合包保留原始文件。`save_path` 由前端在点击“下载到本地”后通过系统保存对话框取得。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn download_content_export(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    save_path: Option<String>,
    task_id: Option<String>,
    app: tauri::AppHandle,
) -> Result<String, String> {
    crate::cancel::with_task(
        task_id,
        download_content_export_inner(project_id, version_id, kind, source, save_path, Some(&app)),
    )
    .await
}

async fn download_content_export_inner(
    project_id: String,
    version_id: String,
    kind: String,
    source: String,
    save_path: Option<String>,
    app: Option<&tauri::AppHandle>,
) -> Result<String, String> {
    let client = content_client()?;
    let file = resolve_content_file(&client, &project_id, &version_id, &source).await?;
    validate_content_url(&file.url, &source)?;
    if file.size > 2 * 1024 * 1024 * 1024 {
        return Err("文件超过 2GB，已停止下载".into());
    }
    let file_name = safe_file_name(
        &file.file_name,
        &format!(
            "{}-{}.{}",
            safe_file_name(&project_id, "content"),
            version_id,
            if kind == "modpack" { "mrpack" } else { "bin" }
        ),
    );
    let dest = prepare_export_dest(save_path.as_deref(), &file_name)?;
    let existed = dest.exists();
    let display_name = dest
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.clone());
    let label = kind_label(&kind);
    emit_content_progress(
        app,
        &format!("正在下载{label}到本地"),
        &display_name,
        5,
        0,
        file.size,
    );
    let fetched = fetch_content_with_progress(
        &client,
        &file.url,
        &dest,
        &file.sha1,
        file.size,
        crate::config::load().file_threads(),
        app,
        &format!("正在下载{label}到本地"),
        &display_name,
    )
    .await;
    if let Err(err) = fetched {
        // 覆盖保存时若下载失败，保留用户原来的文件，只清理本次新建的文件。
        if !existed {
            let _ = fs::remove_file(&dest);
        }
        return Err(err);
    }
    if let Err(err) = crate::cancel::check() {
        if !existed {
            let _ = fs::remove_file(&dest);
        }
        return Err(err);
    }
    emit_content_progress(
        app,
        &format!("{label}已保存到本地"),
        &display_name,
        95,
        file.size,
        file.size,
    );
    Ok(dest.to_string_lossy().into_owned())
}

fn kind_label(kind: &str) -> &str {
    match kind {
        "mod" => "模组",
        "modpack" => "整合包",
        "shader" => "光影",
        "resourcepack" => "资源包",
        "world" => "存档",
        _ => "内容",
    }
}

/// 分类对应的本地目录（旧版全局目录，保留给已安装内容管理命令）。
fn install_dir(kind: &str) -> std::path::PathBuf {
    match kind {
        "mod" => paths::mods_dir(),
        "shader" => paths::shaderpacks_dir(),
        "resourcepack" => paths::resourcepacks_dir(),
        "world" => paths::worlds_dir(),
        "modpack" => paths::integrations_dir(),
        _ => paths::mods_dir(),
    }
}

/// 列出本地已安装内容（按目录扫描文件名）。
#[tauri::command]
pub fn list_installed(kind: String) -> Vec<ContentEntry> {
    let dir = install_dir(&kind);
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == "instance.json" {
                continue;
            }
            out.push(ContentEntry {
                project_id: String::new(),
                title: name,
                author: String::new(),
                downloads: 0,
                icon_url: String::new(),
                summary: String::new(),
                kind: kind.clone(),
                loader: String::new(),
                ..Default::default()
            });
        }
    }
    out
}

/// 删除本地已安装条目。
#[tauri::command]
pub fn delete_installed(kind: String, title: String) -> Result<(), String> {
    let dir = install_dir(&kind);
    let target = dir.join(&title);
    if target.exists() {
        if target.is_dir() {
            fs::remove_dir_all(&target).map_err(|e| e.to_string())
        } else {
            fs::remove_file(&target).map_err(|e| e.to_string())
        }
    } else {
        Err("条目不存在".into())
    }
}

/// 导入本地内容文件 / 压缩包到对应目录。
#[tauri::command]
pub fn import_local(kind: String, path: String) -> Result<String, String> {
    let src = std::path::PathBuf::from(&path);
    if !src.exists() {
        return Err("源文件不存在".into());
    }
    let dir = install_dir(&kind);
    let dest = dir.join(src.file_name().ok_or("文件名无效")?);
    fs::copy(&src, &dest).map_err(|e| e.to_string())?;
    Ok(dest.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_changelog_is_stripped() {
        let text = strip_html_basic(
            "<p>修复崩溃 &amp; 优化性能</p><ul><li>兼容 1.21</li><li>更新依赖</li></ul>",
        );
        assert!(text.contains("修复崩溃 & 优化性能"));
        assert!(text.contains("• 兼容 1.21"));
        assert!(!text.contains('<'));
    }

    #[test]
    fn update_picker_never_downgrades() {
        let version = |id: &str, date: &str, compatible: bool| ContentVersion {
            version_id: id.into(),
            date: date.into(),
            compatible,
            ..Default::default()
        };
        let versions = vec![
            version("new", "2026-12-05T00:00:00Z", true),
            version("old", "2026-12-01T00:00:00Z", true),
            version("incompatible", "2026-12-10T00:00:00Z", false),
        ];
        assert_eq!(
            latest_newer_version(&versions, "old").unwrap().version_id,
            "new"
        );
        assert!(latest_newer_version(&versions, "new").is_none());
        assert!(latest_newer_version(&versions, "missing").is_none());
    }

    #[tokio::test]
    #[ignore = "需要联网访问 CurseForge 镜像"]
    async fn cf_search_parses() {
        let entries = search_curseforge("mod".into(), "".into(), "", "", "")
            .await
            .expect("CF 搜索应成功");
        assert!(!entries.is_empty(), "CF 应返回模组条目");
        let e = &entries[0];
        assert!(!e.project_id.is_empty());
        assert!(!e.title.is_empty());
    }

    #[tokio::test]
    #[ignore = "需要联网下载 Iris / Sodium，验证必需前置自动补全"]
    async fn mod_install_pulls_required_dependency() {
        let id = format!("test-deps-{}", std::process::id());
        let meta = crate::versions::InstanceMeta {
            local: crate::model::LocalVersion {
                id: id.clone(),
                name: id.clone(),
                version_type: "release".into(),
                mc_version: "1.20.1".into(),
                loader: "Fabric".into(),
                loader_version: "0.15".into(),
                installed_at: crate::versions::chrono_like_now_reexport(),
                ..Default::default()
            },
            jar: "server.jar".into(),
            ..Default::default()
        };
        crate::versions::save_instance(&meta).unwrap();
        // Iris 1.7.6 的必需前置是 Sodium（只声明 project+version）。
        let result = download_content_inner(
            "YL57xq9U".into(),
            "s5eFLITc".into(),
            "mod".into(),
            "modrinth".into(),
            id.clone(),
            None,
        )
        .await
        .expect("Iris 应下载成功");
        assert!(Path::new(&result).is_file());
        let mods = crate::versions::instance_dir(&id).join("mods");
        let names: Vec<String> = fs::read_dir(&mods)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().any(|n| n.contains("iris")),
            "应安装 Iris：{names:?}"
        );
        assert!(
            names.iter().any(|n| n.contains("sodium")),
            "应自动补 Sodium：{names:?}"
        );
        let _ = fs::remove_dir_all(crate::versions::instance_dir(&id));
    }

    #[test]
    fn import_and_batch_manage_local_mods() {
        let id = format!("test-import-{}", std::process::id());
        let meta = crate::versions::InstanceMeta {
            local: crate::model::LocalVersion {
                id: id.clone(),
                name: id.clone(),
                version_type: "release".into(),
                mc_version: "1.20.1".into(),
                loader: "Fabric".into(),
                loader_version: "0.15".into(),
                installed_at: crate::versions::chrono_like_now_reexport(),
                ..Default::default()
            },
            ..Default::default()
        };
        crate::versions::save_instance(&meta).unwrap();
        let root = std::env::temp_dir().join(format!(
            "mc-content-import-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        fs::create_dir_all(&root).unwrap();
        let jar = root.join("example.jar");
        fs::write(&jar, b"jar-bytes").unwrap();
        let txt = root.join("readme.txt");
        fs::write(&txt, b"no").unwrap();

        let result = import_instance_content(
            id.clone(),
            "mod".into(),
            vec![
                jar.to_string_lossy().into_owned(),
                txt.to_string_lossy().into_owned(),
            ],
        );
        assert_eq!(result.len(), 2);
        assert!(result[0].ok, "jar 应导入成功：{:?}", result[0]);
        assert!(!result[1].ok, "非 jar 应被拒绝");
        let mods = crate::versions::instance_dir(&id).join("mods");
        assert!(mods.join("example.jar").is_file());

        let duplicate = import_instance_content(
            id.clone(),
            "mod".into(),
            vec![jar.to_string_lossy().into_owned()],
        );
        assert!(!duplicate[0].ok, "同名文件不应被静默覆盖");

        let disabled = set_instance_content_enabled_batch(
            id.clone(),
            "mod".into(),
            vec!["example.jar".into()],
            false,
        );
        assert!(disabled[0].ok);
        assert!(mods.join("example.jar.disabled").is_file());
        assert!(!mods.join("example.jar").exists());

        let deleted =
            delete_instance_content_batch(id.clone(), "mod".into(), vec!["example.jar".into()]);
        assert!(deleted[0].ok);
        assert!(!mods.join("example.jar.disabled").exists());
        let _ = fs::remove_dir_all(crate::versions::instance_dir(&id));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn modrinth_search_facets_filter_game_version() {
        assert_eq!(
            modrinth_facets("mod", "1.20.1").unwrap(),
            r#"[["project_type:mod"],["versions:1.20.1"]]"#
        );
        assert_eq!(
            modrinth_facets("resourcepack", "").unwrap(),
            r#"[["project_type:resourcepack"]]"#
        );
    }

    #[test]
    fn modrinth_version_uses_id_and_primary_file() {
        let v: ModrinthVersion = serde_json::from_value(serde_json::json!({
            "id": "abc123",
            "name": "Sodium 1.0",
            "game_versions": ["1.20.1"],
            "loaders": ["fabric"],
            "downloads": 12,
            "date_published": "2026-01-01T00:00:00Z",
            "version_type": "beta",
            "dependencies": [{
                "project_id": "fabric-api",
                "version_id": "ver-fapi",
                "dependency_type": "required"
            }],
            "files": [{
                "url": "https://cdn.modrinth.com/data/x/versions/abc123/sodium.jar",
                "filename": "sodium.jar",
                "primary": true,
                "size": 100,
                "hashes": {"sha1": "deadbeef"}
            }]
        }))
        .unwrap();
        let mapped = map_modrinth_version(v, "mod", "1.20.1", "Fabric").unwrap();
        assert_eq!(mapped.version_id, "abc123");
        assert!(mapped.compatible);
        assert_eq!(mapped.sha1, "deadbeef");
        assert_eq!(mapped.size, 100);
        assert_eq!(mapped.file_name, "sodium.jar");
        assert_eq!(mapped.release_type, "beta");
        assert_eq!(mapped.dependencies.len(), 1);
        assert_eq!(mapped.dependencies[0].project_id, "fabric-api");
        assert_eq!(mapped.dependencies[0].version_id, "ver-fapi");
        assert_eq!(mapped.dependencies[0].kind, "required");
    }

    #[test]
    fn compatibility_checks_mc_and_loader() {
        assert!(is_compatible(
            "mod",
            &["1.20.1".into()],
            &["fabric".into()],
            "1.20.1",
            "Fabric"
        ));
        assert!(!is_compatible(
            "mod",
            &["1.20.1".into()],
            &["forge".into()],
            "1.20.1",
            "Fabric"
        ));
        assert!(!is_compatible(
            "mod",
            &["1.19.2".into()],
            &["fabric".into()],
            "1.20.1",
            "Fabric"
        ));
        // 光影 / 资源包只看 MC 版本，加载器不同也应允许下载。
        assert!(is_compatible(
            "shader",
            &["1.20.1".into()],
            &["iris".into()],
            "1.20.1",
            "Fabric"
        ));
        assert!(is_compatible(
            "resourcepack",
            &["1.20.1".into()],
            &[],
            "1.20.1",
            "Forge"
        ));
    }

    #[test]
    fn cf_file_maps_sha1_and_compatibility() {
        let f: CfFile = serde_json::from_value(serde_json::json!({
            "id": 9882491,
            "displayName": "JEI 1.20.1",
            "fileName": "jei.jar",
            "fileLength": 6669563,
            "downloadUrl": "https://mediafilez.forgecdn.net/files/9882/491/jei.jar",
            "fileDate": "2026-01-01T00:00:00Z",
            "gameVersions": ["Client", "Fabric", "1.20.1", "Server"],
            "releaseType": 2,
            "dependencies": [
                {"modId": 123, "relationType": 3},
                {"modId": 456, "relationType": 2},
                {"modId": 789, "relationType": 5}
            ],
            "hashes": [{"value": "abc", "algo": 1}, {"value": "def", "algo": 2}]
        }))
        .unwrap();
        let mapped = map_cf_file(f, "mod", "1.20.1", "Fabric").unwrap();
        assert_eq!(mapped.version_id, "9882491");
        assert_eq!(mapped.sha1, "abc");
        assert_eq!(mapped.mc_version, "1.20.1");
        assert_eq!(mapped.loader, "Fabric");
        assert_eq!(mapped.release_type, "beta");
        assert_eq!(mapped.dependencies.len(), 3);
        assert!(
            mapped
                .dependencies
                .iter()
                .any(|d| d.kind == "required" && d.project_id == "123")
        );
        assert!(
            mapped
                .dependencies
                .iter()
                .any(|d| d.kind == "optional" && d.project_id == "456")
        );
        assert!(
            mapped
                .dependencies
                .iter()
                .any(|d| d.kind == "incompatible" && d.project_id == "789")
        );
        assert!(mapped.compatible);
    }

    #[test]
    fn cf_fallback_url_uses_mediafilez_directory_split() {
        // CF 官方 CDN 的 edge 主机会对 Range 探测返回 404，回退必须用支持分片的 mediafilez。
        let url = curseforge_fallback_url(4763645, "entity culling.jar").unwrap();
        assert_eq!(
            url,
            "https://mediafilez.forgecdn.net/files/4763/645/entity%20culling.jar"
        );
    }

    #[test]
    fn safe_file_name_blocks_traversal() {
        assert_eq!(safe_file_name("../../evil.jar", "fallback.jar"), "evil.jar");
        assert_eq!(safe_file_name("..", "fallback.jar"), "fallback.jar");
        assert_eq!(safe_file_name("a:b?.jar", "fallback.jar"), "a_b_.jar");
    }

    #[test]
    fn world_archive_extracts_without_double_folder() {
        use std::io::Write as _;
        let root = std::env::temp_dir().join(format!("mc-world-zip-{}", std::process::id()));
        let run = root.join("instance");
        std::fs::create_dir_all(&run).unwrap();
        let zip_path = root.join("My World.zip");
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        writer.add_directory("My World/", opts).unwrap();
        writer.start_file("My World/level.dat", opts).unwrap();
        writer.write_all(b"level").unwrap();
        writer
            .start_file("My World/region/r.0.0.mca", opts)
            .unwrap();
        writer.write_all(b"region").unwrap();
        writer.finish().unwrap();

        let dest = install_world_archive(&zip_path, &run).expect("世界应解压成功");
        assert_eq!(dest, run.join("saves").join("My World"));
        assert_eq!(std::fs::read(dest.join("level.dat")).unwrap(), b"level");
        assert!(dest.join("region/r.0.0.mca").is_file());
        assert!(!zip_path.exists(), "解压后应删除临时 zip");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn download_path_expands_home_and_keeps_absolute() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_download_path("~"), home);
        assert_eq!(
            expand_download_path("~/Downloads/MC"),
            home.join("Downloads/MC")
        );
        assert_eq!(
            expand_download_path("~/Downloads/MC"),
            home.join("Downloads").join("MC")
        );
        assert_eq!(expand_download_path("/tmp/mc"), Path::new("/tmp/mc"));
    }

    #[test]
    fn unique_dest_appends_suffix_instead_of_overwriting() {
        let dir = std::env::temp_dir().join(format!("mc-unique-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = unique_dest(&dir, "sodium.jar");
        assert_eq!(first, dir.join("sodium.jar"));
        std::fs::write(&first, b"one").unwrap();
        assert_eq!(unique_dest(&dir, "sodium.jar"), dir.join("sodium (1).jar"));
        std::fs::write(dir.join("sodium (1).jar"), b"two").unwrap();
        assert_eq!(unique_dest(&dir, "sodium.jar"), dir.join("sodium (2).jar"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_save_path_uses_chosen_file_and_handles_directory() {
        let root = std::env::temp_dir().join(format!("mc-export-dest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let chosen = root.join("nested").join("我的整合包.mrpack");
        let dest = prepare_export_dest(Some(chosen.to_str().unwrap()), "fallback.mrpack")
            .expect("显式保存路径应成功");
        assert_eq!(dest, chosen);
        assert!(chosen.parent().unwrap().is_dir(), "应自动创建父目录");

        // 选中的是现有目录：在目录内用默认文件名并避开同名文件。
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("sodium.jar"), b"old").unwrap();
        let in_dir = prepare_export_dest(Some(root.to_str().unwrap()), "sodium.jar").unwrap();
        assert_eq!(in_dir, root.join("sodium (1).jar"));

        // 结尾带分隔符也按目录处理，继续避开同名文件。
        std::fs::write(root.join("sodium (1).jar"), b"old2").unwrap();
        let trailing = format!("{}/", root.display());
        let in_trailing = prepare_export_dest(Some(&trailing), "sodium.jar").unwrap();
        assert_eq!(in_trailing, root.join("sodium (2).jar"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn content_dirs_are_instance_scoped() {
        let root = Path::new("/tmp/instance");
        assert_eq!(content_dir("mod", root).unwrap(), root.join("mods"));
        assert_eq!(
            content_dir("shader", root).unwrap(),
            root.join("shaderpacks")
        );
        assert_eq!(
            content_dir("resourcepack", root).unwrap(),
            root.join("resourcepacks")
        );
        assert_eq!(content_dir("world", root).unwrap(), root.join("saves"));
        assert!(content_dir("unknown", root).is_err());
    }

    #[tokio::test]
    #[ignore = "需要联网访问 Modrinth"]
    async fn modrinth_versions_have_download_urls() {
        let client = content_client().unwrap();
        let versions = fetch_modrinth_versions(&client, "AANobbMI", "mod", "1.21.1", "NeoForge")
            .await
            .expect("Modrinth 版本应成功");
        assert!(!versions.is_empty());
        assert!(
            versions
                .iter()
                .any(|v| v.compatible && !v.download_url.is_empty())
        );
    }

    #[tokio::test]
    #[ignore = "需要联网访问 CurseForge 镜像"]
    async fn cf_versions_have_download_urls() {
        let client = content_client().unwrap();
        let versions = fetch_cf_versions(&client, "238222", "mod", "1.20.1", "Fabric")
            .await
            .expect("CF 版本应成功");
        assert!(!versions.is_empty());
        assert!(
            versions
                .iter()
                .any(|v| v.compatible && !v.download_url.is_empty())
        );
    }

    fn test_instance(id: &str, mc: &str, loader: &str) {
        use crate::model::LocalVersion;
        use crate::versions::{self, InstanceMeta};
        let meta = InstanceMeta {
            local: LocalVersion {
                id: id.into(),
                name: id.into(),
                version_type: "release".into(),
                mc_version: mc.into(),
                loader: loader.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        versions::save_instance(&meta).unwrap();
    }

    #[tokio::test]
    #[ignore = "需要联网访问 CurseForge 镜像"]
    async fn cf_versions_fall_back_when_filter_is_empty() {
        let client = content_client().unwrap();
        // DeepCore 只有 1.12.2 文件；用 1.20.4 + Fabric 过滤会得到空数组，
        // 此时必须退回全量列表，否则前端会误报“没有可下载文件”。
        let versions = fetch_cf_versions(&client, "1327927", "mod", "1.20.4", "Fabric")
            .await
            .expect("空过滤结果应退回全量文件列表");
        assert!(!versions.is_empty());
        assert!(versions.iter().any(|v| !v.compatible));
    }

    #[tokio::test]
    #[ignore = "需要联网下载真实 Modrinth 文件"]
    async fn modrinth_download_writes_instance_mods() {
        let id = format!("content-smoke-mr-{}", std::process::id());
        test_instance(&id, "1.20.4", "Fabric");
        let client = content_client().unwrap();
        let versions = fetch_modrinth_versions(&client, "AANobbMI", "mod", "1.20.4", "Fabric")
            .await
            .expect("版本查询应成功");
        let version = versions
            .iter()
            .find(|v| v.compatible)
            .expect("应有兼容版本")
            .version_id
            .clone();
        let path = download_content_inner(
            "AANobbMI".into(),
            version,
            "mod".into(),
            "modrinth".into(),
            id.clone(),
            None,
        )
        .await
        .expect("下载应成功");
        assert!(Path::new(&path).is_file(), "文件应落盘：{path}");
        assert!(path.contains("/mods/"), "模组应写入实例的 mods：{path}");
        let _ = fs::remove_dir_all(crate::versions::instance_dir(&id));
    }

    #[tokio::test]
    #[ignore = "需要联网下载真实 CurseForge 文件"]
    async fn curseforge_download_writes_instance_mods() {
        let id = format!("content-smoke-cf-{}", std::process::id());
        test_instance(&id, "1.20.1", "Fabric");
        let client = content_client().unwrap();
        let versions = fetch_cf_versions(&client, "238222", "mod", "1.20.1", "Fabric")
            .await
            .expect("版本查询应成功");
        let version = versions
            .iter()
            .find(|v| v.compatible)
            .expect("应有兼容版本")
            .version_id
            .clone();
        let path = download_content_inner(
            "238222".into(),
            version,
            "mod".into(),
            "curseforge".into(),
            id.clone(),
            None,
        )
        .await
        .expect("下载应成功");
        assert!(Path::new(&path).is_file(), "文件应落盘：{path}");
        assert!(path.contains("/mods/"), "模组应写入实例的 mods：{path}");
        let _ = fs::remove_dir_all(crate::versions::instance_dir(&id));
    }

    #[test]
    fn content_meta_index_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "mc-meta-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        fs::create_dir_all(&dir).unwrap();
        let key = "mod:example.jar".to_string();
        let meta = InstalledContentMeta {
            file_name: "example.jar".into(),
            project_id: "abc123".into(),
            version_id: "ver456".into(),
            source: "modrinth".into(),
            kind: "mod".into(),
            sha1: "deadbeef".into(),
            installed_at: "2026-12-10T00:00:00Z".into(),
        };
        let mut index = HashMap::new();
        index.insert(key.clone(), meta);
        save_meta_index(&dir, &index);
        let loaded = load_meta_index(&dir);
        assert_eq!(loaded.get(&key).unwrap().project_id, "abc123");
        assert_eq!(loaded.get(&key).unwrap().version_id, "ver456");
        assert_eq!(loaded.get(&key).unwrap().source, "modrinth");
        let _ = fs::remove_dir_all(&dir);
    }
}

/// 把远程图标转成 data URI 返回给前端。
///
/// 直接用 `<img src>` 加载时，部分 CDN 会因 Referer / TLS 策略拒绝，
/// 这里由后端代取并缓存到内存，保证图标稳定显示。
#[tauri::command]
pub async fn fetch_icon(url: String) -> Result<String, String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));

    if !url.starts_with("https://") {
        return Err("仅允许 https 图片地址".into());
    }
    if let Some(hit) = cache.lock().ok().and_then(|c| c.get(&url).cloned()) {
        return Ok(hit);
    }

    let client = reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.1")
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("图标下载失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("图标下载失败：{e}"))?;

    let mime = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/png")
        .split(';')
        .next()
        .unwrap_or("image/png")
        .to_string();
    if !mime.starts_with("image/") {
        return Err(format!("不是图片：{mime}"));
    }

    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("图标过大".into());
    }
    let data = format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    );
    if let Ok(mut c) = cache.lock() {
        c.insert(url, data.clone());
    }
    Ok(data)
}
