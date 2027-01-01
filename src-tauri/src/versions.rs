//! 游戏版本：在线清单拉取、本地实例扫描、版本下载框架。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

use crate::model::{LocalVersion, VersionEntry};
use crate::paths;

/// 本地实例元数据（落盘到实例目录的 `instance.json`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstanceMeta {
    #[serde(flatten)]
    pub local: LocalVersion,
    /// 版本 JSON 地址（在线版本才有）。
    pub version_url: String,
    /// 客户端 jar 文件名。
    pub jar: String,
    /// 主类名（下载时从版本 JSON 缓存，避免每次启动联网拉取）。
    #[serde(default)]
    pub main_class: String,
    /// 外部游戏根目录（原地登记其他启动器的实例时使用；空表示本启动器目录）。
    #[serde(default)]
    pub game_root: String,
    /// 外部版本 JSON 的绝对路径（原地登记时直接读它，不复制）。
    #[serde(default)]
    pub external_json: String,
    /// 外部客户端 jar 的绝对路径（原地登记时使用）。
    #[serde(default)]
    pub external_jar: String,
    /// 外部实例对应的版本目录（原地登记时记录，通常是
    /// `<game_root>/versions/<id>`）。用于版本隔离时定位它自己的
    /// mods / saves / logs，而不是误读 `.minecraft` 根目录。
    #[serde(default)]
    pub external_version_dir: String,
    /// 外部实例是否启用版本隔离。
    ///
    /// `None` 表示默认开启：只要外部实例存在自己的版本目录，就读
    /// `<game_root>/versions/<id>`，与 HMCL 的版本隔离一致；用户在实例
    /// 设置里关闭后写入 `Some(false)`，才回到对方 `.minecraft` 根目录。
    /// 本启动器自己的实例永远隔离，不读取这个字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolated: Option<bool>,
    /// 是否与其它版本共享游戏目录（false = 版本隔离，每个实例独立）。
    /// 缺省 false，保证老实例升级后仍然各自独立。
    #[serde(default)]
    pub shared: bool,
}

impl InstanceMeta {
    /// 实例的游戏根目录：外部实例用对方的 .minecraft，自己下载的用本启动器目录。
    pub fn base_root(&self) -> PathBuf {
        if self.game_root.is_empty() {
            paths::root_dir()
        } else {
            PathBuf::from(&self.game_root)
        }
    }

    /// 是否原地登记的外部实例。
    pub fn is_external(&self) -> bool {
        !self.game_root.is_empty()
    }

    /// 外部实例对应的版本目录。
    ///
    /// 原地登记时优先用 `external_version_dir`；老元数据没有这个字段，
    /// 就从外部 version JSON 的父目录推导。Prism / MultiMC 这类本来
    /// 就是一个实例一个 `.minecraft` 的目录没有 `versions/<id>`，此时
    /// 返回 `None`，继续用实例根目录。
    pub fn external_version_dir_path(&self) -> Option<PathBuf> {
        if !self.is_external() {
            return None;
        }
        if !self.external_version_dir.is_empty() {
            return Some(PathBuf::from(&self.external_version_dir));
        }
        if !self.external_json.is_empty() {
            let path = PathBuf::from(&self.external_json);
            if let Some(parent) = path.parent()
                && parent.file_name().and_then(|s| s.to_str()) == Some(self.local.id.as_str())
            {
                return Some(parent.to_path_buf());
            }
        }
        let candidate = PathBuf::from(&self.game_root)
            .join("versions")
            .join(&self.local.id);
        candidate.is_dir().then_some(candidate)
    }

    /// 外部实例是否提供“版本隔离”开关。
    ///
    /// Prism / MultiMC 的实例根目录本身就是独立游戏目录，再套一层
    /// `versions/<id>` 反而会读错，所以对它们不提供开关。
    pub fn supports_isolation_switch(&self) -> bool {
        if !self.is_external() || self.external_version_dir_path().is_none() {
            return false;
        }
        !self.local.source.contains("Prism") && !self.local.source.contains("MultiMC")
    }

    /// 外部实例当前是否按版本隔离目录运行。
    fn external_isolated(&self) -> bool {
        if !self.supports_isolation_switch() {
            return false;
        }
        // 老数据没有显式选择时默认隔离。HMCL / PCL2 / 官方启动器的
        // 版本目录本来就是按版本分的，实例管理应当先看它自己的
        // mods / saves / logs，而不是 `.minecraft` 根目录里的公共内容。
        // 想共用公共目录的用户可以在实例设置里关闭。
        self.isolated.unwrap_or(true)
    }

    /// 启动时的工作目录（存档、mods、options.txt 都在这里）。
    ///
    /// 本启动器自己的实例强制版本隔离：每个实例都用自己的目录，mods、
    /// 资源包、光影、存档和配置互不影响。外部实例默认原地读取对方的
    /// `.minecraft`；如果它自己的版本目录已经隔离，或用户在实例设置里
    /// 打开了“版本隔离”，则读 `<game_root>/versions/<id>`，与 HMCL 的
    /// 版本隔离行为一致。
    ///
    /// 旧版本允许通过 `shared` + 全局开关关闭隔离；这里不再读取这两个值，
    /// 避免历史配置把两个游戏重新混到同一个根目录。
    pub fn run_dir(&self) -> PathBuf {
        if self.is_external() {
            if self.external_isolated()
                && let Some(dir) = self.external_version_dir_path()
            {
                return dir;
            }
            PathBuf::from(&self.game_root)
        } else {
            instance_dir(&self.local.id)
        }
    }

    /// 依赖库根目录。
    pub fn libraries_root(&self) -> PathBuf {
        self.base_root().join("libraries")
    }

    /// 资源文件根目录。
    pub fn assets_root(&self) -> PathBuf {
        self.base_root().join("assets")
    }

    /// 版本 JSON 路径：外部实例读对方的 `<id>.json`，自己的读缓存的 version.json。
    pub fn version_json_path(&self) -> PathBuf {
        if !self.external_json.is_empty() {
            PathBuf::from(&self.external_json)
        } else {
            instance_dir(&self.local.id).join("version.json")
        }
    }

    /// 客户端 jar 路径。
    pub fn jar_path(&self) -> PathBuf {
        if !self.external_jar.is_empty() {
            PathBuf::from(&self.external_jar)
        } else {
            instance_dir(&self.local.id).join(&self.jar)
        }
    }

    /// 老版本（1.7 以前）resources 目录。
    pub fn resources_dir(&self) -> PathBuf {
        if self.is_external() {
            self.base_root().join("resources")
        } else {
            instance_dir(&self.local.id).join("resources")
        }
    }
}

#[derive(Debug, Deserialize)]
struct ManifestResponse {
    versions: Vec<ManifestItem>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestItem {
    id: String,
    #[serde(rename = "type")]
    item_type: String,
    #[serde(default)]
    release_time: String,
    url: String,
}

/// 拉取 Mojang 在线版本清单。
#[tauri::command]
pub async fn get_manifest() -> Result<Vec<VersionEntry>, String> {
    let client = crate::download::http_client()?;
    let manifest = fetch_manifest_with_mirror(&client).await?;

    Ok(manifest
        .versions
        .into_iter()
        .map(|v| VersionEntry {
            id: v.id.clone(),
            version_type: v.item_type,
            name: v.id,
            release_time: v.release_time,
        })
        .collect())
}

/// 扫描本地已安装实例。
#[tauri::command]
pub fn list_local_versions() -> Vec<LocalVersion> {
    let mut out = Vec::new();
    let root = paths::versions_dir();
    let Ok(entries) = fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let meta_path = dir.join("instance.json");
        if let Ok(text) = fs::read_to_string(meta_path)
            && let Ok(meta) = serde_json::from_str::<InstanceMeta>(&text)
        {
            out.push(meta.local);
        }
    }
    out.sort_by(|a, b| b.installed_at.cmp(&a.installed_at));
    out
}

/// 实例目录路径。
pub fn instance_dir(version_id: &str) -> PathBuf {
    paths::versions_dir().join(version_id)
}

/// 保存实例元数据。
pub fn save_instance(meta: &InstanceMeta) -> Result<(), String> {
    let dir = instance_dir(&meta.local.id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?;
    fs::write(dir.join("instance.json"), text).map_err(|e| e.to_string())
}

/// 读取实例元数据。
pub fn load_instance(version_id: &str) -> Option<InstanceMeta> {
    let path = instance_dir(version_id).join("instance.json");
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str::<InstanceMeta>(&text).ok()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionJson {
    #[serde(default)]
    downloads: std::collections::HashMap<String, DownloadArtifact>,
    #[serde(default, rename = "mainClass")]
    main_class: String,
}

#[derive(Debug, Deserialize)]
struct DownloadArtifact {
    url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    sha1: String,
}

async fn fetch_manifest_url(client: &reqwest::Client, url: &str) -> Result<ManifestResponse, String> {
    let resp = client
        .get(url)
        .timeout(std::time::Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("清单请求失败 {url}：{e}"))?;
    let manifest = resp
        .json::<ManifestResponse>()
        .await
        .map_err(|e| format!("清单解析失败 {url}：{e}"))?;
    if manifest.versions.is_empty() {
        return Err(format!("清单为空：{url}"));
    }
    Ok(manifest)
}

/// 拉版本清单：镜像与官方同时请求，谁先返回完整清单就用谁，避免镜像挂起时
/// 干等数秒甚至几十秒。
async fn fetch_manifest_with_mirror(client: &reqwest::Client) -> Result<ManifestResponse, String> {
    let urls = crate::mirror::manifest_urls();
    if urls.len() <= 1 {
        return fetch_manifest_url(client, &urls[0]).await;
    }
    let (tx, mut rx) = tokio::sync::mpsc::channel(urls.len());
    for url in urls {
        let tx = tx.clone();
        let client = client.clone();
        tokio::spawn(async move {
            let result = fetch_manifest_url(&client, &url).await;
            let _ = tx.send(result).await;
        });
    }
    drop(tx);
    let mut errors = Vec::new();
    while let Some(result) = rx.recv().await {
        match result {
            Ok(manifest) => return Ok(manifest),
            Err(e) => errors.push(e),
        }
    }
    Err(errors.join("；"))
}

async fn fetch_version_json_url(
    client: &reqwest::Client,
    url: &str,
) -> Result<(String, VersionJson), String> {
    let resp = client
        .get(url)
        .timeout(std::time::Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("版本 JSON 请求失败 {url}：{e}"))?
        .error_for_status()
        .map_err(|e| format!("版本 JSON 请求失败 {url}：{e}"))?;
    let text = resp
        .text()
        .await
        .map_err(|e| format!("版本 JSON 读取失败 {url}：{e}"))?;
    let vjson = serde_json::from_str::<VersionJson>(&text)
        .map_err(|e| format!("版本 JSON 解析失败 {url}：{e}"))?;
    if !vjson.downloads.contains_key("client") {
        return Err(format!("版本 JSON 缺少 client：{url}"));
    }
    Ok((text, vjson))
}

/// 拉某个版本的 JSON：镜像与官方同时请求，谁先返回可用的版本 JSON 就用谁。
async fn fetch_version_json_with_mirror(
    client: &reqwest::Client,
    version_id: &str,
    official_url: &str,
) -> Result<(String, VersionJson), String> {
    let urls = crate::mirror::version_json_urls(version_id, official_url);
    if urls.len() <= 1 {
        return fetch_version_json_url(client, &urls[0]).await;
    }
    let (tx, mut rx) = tokio::sync::mpsc::channel(urls.len());
    for url in urls {
        let tx = tx.clone();
        let client = client.clone();
        tokio::spawn(async move {
            let result = fetch_version_json_url(&client, &url).await;
            let _ = tx.send(result).await;
        });
    }
    drop(tx);
    let mut errors = Vec::new();
    while let Some(result) = rx.recv().await {
        match result {
            Ok(data) => return Ok(data),
            Err(e) => errors.push(e),
        }
    }
    Err(errors.join("；"))
}

/// Windows 下不能用作文件夹名的保留设备名。
const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// 校验用户填写的实例名。
///
/// 规则：
/// - 只允许英文（ASCII）字符，长度 1–64；
/// - **开头和结尾**必须是英文字母或数字，不能是空格或特殊符号；
/// - 中间允许常见特殊符号（如 `.`、`+`、`(`、`)`、`&`、`!` 等）和空格，
///   因为这些名字会直接作为实例目录名，只拒绝文件夹名不允许的字符
///   `\ / : * ? " < > |`、控制字符以及 Windows 保留设备名。
pub fn validate_instance_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("实例名不能为空".into());
    }
    if name.chars().count() > 64 {
        return Err("实例名最多 64 个字符".into());
    }
    for ch in name.chars() {
        if !ch.is_ascii() {
            return Err("实例名必须是英文，不能用中文或其他语言".into());
        }
        if ch.is_ascii_control() {
            return Err("实例名不能包含控制字符".into());
        }
        if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            return Err(format!(
                "实例名不能包含「{ch}」，这些字符不能用在文件夹名里"
            ));
        }
    }
    let first = name.chars().next().unwrap_or(' ');
    let last = name.chars().last().unwrap_or(' ');
    if !first.is_ascii_alphanumeric() {
        return Err("实例名开头必须是英文字母或数字，不能是空格或特殊符号".into());
    }
    if !last.is_ascii_alphanumeric() {
        return Err("实例名结尾必须是英文字母或数字，不能是空格或特殊符号".into());
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_uppercase();
    if WINDOWS_RESERVED_NAMES.contains(&stem.as_str()) {
        return Err(format!("「{name}」是 Windows 保留名称，不能用作实例名"));
    }
    Ok(name.to_string())
}

/// 实例目录里是否已经有一个实例（用于拦截重名）。
pub fn instance_exists(instance_id: &str) -> bool {
    instance_dir(instance_id).join("instance.json").exists()
}

/// 解析用户填写的实例名：校验通过后检查重名，返回最终 ID。
pub fn claim_instance_name(raw: &str) -> Result<String, String> {
    let name = validate_instance_name(raw)?;
    if instance_exists(&name) {
        return Err(format!("实例「{name}」已经存在，换一个名字"));
    }
    Ok(name)
}

/// 下载指定版本：拉版本 JSON → 下载客户端 jar → 下载依赖库与资源 → 登记本地实例。
#[tauri::command]
pub async fn download_version(
    app: tauri::AppHandle,
    version_id: String,
    instance_name: Option<String>,
) -> Result<LocalVersion, String> {
    let name = match instance_name {
        Some(raw) => Some(claim_instance_name(&raw)?),
        None => None,
    };
    download_version_named(&version_id, name.as_deref(), Some(&app)).await
}

/// 只准备加载器安装所需的最小原版文件：版本 JSON + 客户端 jar。
///
/// 与 `download_version_inner` 的区别是**不在这里下载资源、依赖库和原生库**；
/// 加载器安装完成后会由 `loaders::finish_loader_provision` 一次性补齐，因此
/// 不会先下一整份原版再开始装加载器，行为与 HMCL 的安装向导一致。
pub async fn ensure_vanilla_base(
    mc_version: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<InstanceMeta, String> {
    let dir = instance_dir(mc_version);
    let jar_name = format!("{mc_version}.jar");
    let jar_path = dir.join(&jar_name);
    let json_path = dir.join("version.json");
    // 已经下载过原版（完整安装或只下过最小基础）都直接复用，
    // 不重复登记成实例；加载器实例会单独出现在实例列表里。
    if jar_path.exists()
        && json_path.exists()
        && let Ok(text) = fs::read_to_string(&json_path)
        && let Ok(vjson) = serde_json::from_str::<VersionJson>(&text)
    {
        let local = load_instance(mc_version)
            .map(|m| m.local)
            .unwrap_or_else(|| LocalVersion {
                id: mc_version.to_string(),
                name: mc_version.to_string(),
                version_type: "release".into(),
                mc_version: mc_version.to_string(),
                loader: "Vanilla".into(),
                java: String::new(),
                installed_at: chrono_like_now(),
                ..Default::default()
            });
        return Ok(InstanceMeta {
            local,
            version_url: String::new(),
            jar: jar_name,
            main_class: vjson.main_class,
            ..Default::default()
        });
    }

    fs::create_dir_all(&dir).map_err(|e| format!("创建原版目录失败：{e}"))?;
    emit_loader(
        app,
        "正在准备原版元数据",
        &format!("Minecraft {mc_version}"),
    );
    let client = crate::download::http_client()?;
    let (_, manifest) = tokio::join!(
        crate::mirror::auto_select_source(&client),
        fetch_manifest_with_mirror(&client)
    );
    let manifest = manifest?;
    let item = manifest
        .versions
        .into_iter()
        .find(|v| v.id == mc_version)
        .ok_or_else(|| format!("清单中未找到 Minecraft {mc_version}"))?;

    let (body_text, vjson) = fetch_version_json_with_mirror(&client, mc_version, &item.url).await?;
    let client_jar = vjson
        .downloads
        .get("client")
        .ok_or_else(|| "版本 JSON 中缺少 client 下载项".to_string())?;

    if !json_path.exists() {
        fs::write(&json_path, &body_text).map_err(|e| format!("写入版本 JSON 失败：{e}"))?;
    }
    if !jar_path.exists() {
        emit_loader(
            app,
            "正在下载原版客户端",
            &format!("{mc_version}.jar（仅 jar，不下载资源）"),
        );
        crate::download::fetch_to_file_any(
            &client,
            &crate::mirror::client_jar_urls(mc_version, &client_jar.url),
            &jar_path,
            &client_jar.sha1,
            client_jar.size,
            crate::config::load().file_threads().max(16),
        )
        .await
        .map_err(|e| format!("下载原版客户端失败：{e}"))?;
    }

    let meta = InstanceMeta {
        local: LocalVersion {
            id: mc_version.to_string(),
            name: mc_version.to_string(),
            version_type: item.item_type,
            mc_version: mc_version.to_string(),
            loader: "Vanilla".into(),
            loader_version: String::new(),
            java: String::new(),
            installed_at: chrono_like_now(),
            ..Default::default()
        },
        version_url: item.url,
        jar: jar_name,
        main_class: vjson.main_class,
        shared: !crate::config::load().version_isolation,
        ..Default::default()
    };
    // 最小基础版本不写 instance.json：它只是加载器的依赖缓存，
    // 不应该作为一个“可启动实例”出现在实例列表里。
    Ok(meta)
}

/// 加载器安装进度事件（前端任务列表消费）。
fn emit_loader(app: Option<&tauri::AppHandle>, stage: &str, detail: &str) {
    if let Some(app) = app {
        use tauri::Emitter;
        let _ = app.emit(
            "loader-progress",
            serde_json::json!({"stage": stage, "detail": detail, "done": 0, "total": 1}),
        );
    }
}

/// 下载实现本体（脱离 AppHandle，仅测试使用）。
#[allow(dead_code)]
pub async fn download_version_inner(
    version_id: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    download_version_named(version_id, None, app).await
}

/// 与原版下载相同的实现，但允许把实例安装到自定义名称的目录里。
pub async fn download_version_named(
    version_id: &str,
    instance_name: Option<&str>,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    let client = crate::download::http_client()?;
    let mc_version = version_id.to_string();
    // 目录 ID 用用户填写的名字；没有自定义时沿用 MC 版本号。
    let version_id = instance_name
        .map(|n| n.trim().to_string())
        .unwrap_or_else(|| mc_version.clone());

    // 0. 本地已完整安装（jar + 版本 JSON + 依赖完成标记）时直接返回，避免重复下载。
    //    只有 jar 存在但依赖没下完时继续走供给流程，支持断点续传。
    let dir = instance_dir(&version_id);
    let provisioned = dir.join(".provisioned");
    if dir.join(format!("{version_id}.jar")).exists()
        && dir.join("version.json").exists()
        && provisioned.exists()
        && let Some(meta) = load_instance(&version_id)
    {
        return Ok(meta.local);
    }

    // 1. 同时做下载源测速和清单拉取，找到该版本的 JSON 地址。
    let (_, manifest) = tokio::join!(
        crate::mirror::auto_select_source(&client),
        fetch_manifest_with_mirror(&client)
    );
    let manifest = manifest?;
    let item = manifest
        .versions
        .into_iter()
        .find(|v| v.id == mc_version)
        .ok_or_else(|| "清单中未找到该版本".to_string())?;

    // 2. 拉版本 JSON。
    let (body_text, vjson) =
        fetch_version_json_with_mirror(&client, &mc_version, &item.url).await?;

    let client_jar = vjson
        .downloads
        .get("client")
        .ok_or_else(|| "版本 JSON 中缺少 client 下载项".to_string())?;

    // 3. 下载客户端 jar。
    let dir = instance_dir(&version_id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let jar_name = format!("{version_id}.jar");
    if let Some(app) = app {
        use tauri::Emitter;
        let _ = app.emit(
            "provision-progress",
            serde_json::json!({
                "stage": "正在下载客户端 jar",
                "detail": jar_name,
                "done": 0,
                "total": 1,
            }),
        );
    }
    // 客户端 jar 体积较大，走多线程分片下载（线程数取自设置）。
    let threads = crate::config::load().file_threads().max(16);
    crate::download::fetch_to_file_any(
        &client,
        &crate::mirror::client_jar_urls(&mc_version, &client_jar.url),
        &dir.join(&jar_name),
        &client_jar.sha1,
        client_jar.size,
        threads,
    )
    .await?;
    // 缓存完整版本 JSON，启动与依赖供给都以此为准，避免再次联网。
    fs::write(dir.join("version.json"), &body_text).map_err(|e| e.to_string())?;

    let now = chrono_like_now();
    let meta = InstanceMeta {
        local: LocalVersion {
            id: version_id.clone(),
            name: if version_id == mc_version {
                mc_version.clone()
            } else {
                version_id.clone()
            },
            version_type: item.item_type,
            mc_version: mc_version.clone(),
            loader: "Vanilla".into(),
            loader_version: String::new(),
            java: String::new(),
            installed_at: now,
            ..Default::default()
        },
        version_url: item.url,
        jar: jar_name,
        main_class: vjson.main_class.clone(),
        shared: !crate::config::load().version_isolation,
        ..Default::default()
    };
    save_instance(&meta)?;

    // 4. 下载依赖库与资源文件；失败时保留已下载部分，重试可续传。
    let uuid = crate::accounts::offline_uuid("Player");
    crate::provision::provision(&version_id, "Player", &uuid, app)
        .await
        .map_err(|e| format!("版本已登记，但依赖下载未完成：{e}"))?;
    let _ = fs::write(provisioned, b"ok");

    Ok(meta.local)
}

/// 简易本地时间戳（避免引入 chrono 依赖）。
fn chrono_like_now() -> String {
    chrono_like_now_reexport()
}

/// 供其他模块复用的时间戳导出。
pub fn chrono_like_now_reexport() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 外部实例元数据必须能完整往返，且不能出现重复的 `source` 字段。
    #[test]
    fn external_meta_roundtrip() {
        let meta = InstanceMeta {
            local: LocalVersion {
                id: "1.20.4-ext".into(),
                name: "1.20.4".into(),
                version_type: "release".into(),
                mc_version: "1.20.4".into(),
                loader: "Vanilla".into(),
                external: true,
                source: "官方 / HMCL / PCL2".into(),
                installed_at: "1".into(),
                ..Default::default()
            },
            jar: "1.20.4.jar".into(),
            game_root: "/tmp/.minecraft".into(),
            external_json: "/tmp/.minecraft/versions/1.20.4/1.20.4.json".into(),
            external_jar: "/tmp/.minecraft/versions/1.20.4/1.20.4.jar".into(),
            ..Default::default()
        };
        let text = serde_json::to_string(&meta).expect("序列化");
        assert_eq!(
            text.matches("\"source\"").count(),
            1,
            "source 字段重复：{text}"
        );
        let back: InstanceMeta = serde_json::from_str(&text).expect("反序列化");
        assert!(back.local.external);
        assert_eq!(back.game_root, "/tmp/.minecraft");
        assert_eq!(back.local.source, "官方 / HMCL / PCL2");
    }

    /// 版本隔离必须强制生效：即使旧实例里残留 shared=true，也不能回落到
    /// 启动器根目录，否则两个整合包的 mods / 存档会互相串。
    #[test]
    fn every_instance_gets_its_own_run_dir() {
        let meta = InstanceMeta {
            local: LocalVersion {
                id: "__isolation_test__".into(),
                name: "隔离测试".into(),
                mc_version: "1.20.1".into(),
                loader: "Vanilla".into(),
                ..Default::default()
            },
            shared: true,
            ..Default::default()
        };
        let run = meta.run_dir();
        assert_eq!(run, instance_dir("__isolation_test__"));
        assert_ne!(run, paths::root_dir());
    }

    /// 外部实例可以按版本隔离目录读取，而不是永远读 `.minecraft` 根目录。
    #[test]
    fn external_instance_can_use_its_own_version_dir() {
        let meta = InstanceMeta {
            local: LocalVersion {
                id: "1.20.1-forge-47.4.5".into(),
                name: "Forge".into(),
                mc_version: "1.20.1".into(),
                loader: "Forge".into(),
                external: true,
                source: "官方 / HMCL / PCL2".into(),
                ..Default::default()
            },
            game_root: "/tmp/.minecraft".into(),
            external_version_dir: "/tmp/.minecraft/versions/1.20.1-forge-47.4.5".into(),
            isolated: Some(true),
            ..Default::default()
        };
        assert_eq!(
            meta.run_dir(),
            PathBuf::from("/tmp/.minecraft/versions/1.20.1-forge-47.4.5")
        );
    }

    /// 老外部实例没有 `isolated` 字段时，默认读它自己的版本目录，
    /// 不能继续回落到 `.minecraft` 根目录。
    #[test]
    fn external_instance_defaults_to_version_isolation() {
        let meta = InstanceMeta {
            local: LocalVersion {
                id: "1.20.1".into(),
                name: "官方 1.20.1".into(),
                mc_version: "1.20.1".into(),
                loader: "Vanilla".into(),
                external: true,
                source: "官方启动器".into(),
                ..Default::default()
            },
            game_root: "/tmp/.minecraft".into(),
            external_json: "/tmp/.minecraft/versions/1.20.1/1.20.1.json".into(),
            isolated: None,
            ..Default::default()
        };
        assert_eq!(
            meta.run_dir(),
            PathBuf::from("/tmp/.minecraft/versions/1.20.1")
        );
    }

    /// Prism / MultiMC 的实例根目录本来就是独立目录，即使误写 isolated
    /// 也不能再套一层 `versions/<id>`。
    #[test]
    fn prism_instance_stays_at_instance_root() {
        let meta = InstanceMeta {
            local: LocalVersion {
                id: "fabric-1.20.1".into(),
                name: "Prism".into(),
                mc_version: "1.20.1".into(),
                loader: "Fabric".into(),
                external: true,
                source: "Prism Launcher".into(),
                ..Default::default()
            },
            game_root: "/tmp/prism/instances/fabric/minecraft".into(),
            external_version_dir: "/tmp/prism/instances/fabric/minecraft/versions/fabric-1.20.1"
                .into(),
            isolated: Some(true),
            ..Default::default()
        };
        assert_eq!(
            meta.run_dir(),
            PathBuf::from("/tmp/prism/instances/fabric/minecraft")
        );
    }

    #[test]
    fn instance_name_allows_symbols_in_middle_but_not_at_ends() {
        // 中间可以有特殊符号，首尾必须是英文字母或数字
        for ok in [
            "My Pack (1.20.1) v2",
            "1.20.1-Forge+OptiFine",
            "Create & [Test] v1",
            "Pack.v2",
            "A_B-C D",
            "1.20.1",
        ] {
            assert_eq!(validate_instance_name(ok).unwrap(), *ok, "应允许：{ok}");
        }
        let too_long = "a".repeat(65);
        for bad in [
            "",
            "   ",
            "(Pack)",
            ".Pack",
            "Pack!",
            "My Pack (1.20.1)",
            "Create & [Test]!",
            "-Pack",
            "_Pack",
            "Pack_",
            "包 (1)",
            "Pack: 1",
            "Pack/1",
            "Pack\\1",
            "Pack*1",
            "Pack?1",
            "Pack\"1",
            "Pack<1",
            "Pack>1",
            "Pack|1",
            "CON",
            "nul.txt",
            too_long.as_str(),
        ] {
            assert!(validate_instance_name(bad).is_err(), "应拒绝：{bad:?}");
        }
    }

}
