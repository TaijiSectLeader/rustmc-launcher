//! 游戏依赖供给：依赖库、资源文件、原生库解压与 classpath 组装。
//!
//! 流程对齐 HMCL / Prism Launcher 等主流启动器的标准做法：
//! 1. 按 `rules` 过滤当前系统可用的依赖库；
//! 2. 下载客户端 jar 与全部 libraries（含当前平台的原生库分类器）；
//! 3. 下载资源索引与 objects，必要时生成 virtual / resources 目录；
//! 4. 解压原生库到实例 `natives/` 目录；
//! 5. 组装 classpath 与游戏 / JVM 参数。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use tauri::Emitter;

use crate::paths;

const RESOURCES_BASE: &str = "https://resources.download.minecraft.net";

/* ---------------- 版本 JSON 结构 ---------------- */

/// 官方版本 JSON（只声明启动所需的字段）。
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VersionDetail {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub main_class: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub assets: String,
    #[serde(default)]
    pub asset_index: Option<AssetIndexRef>,
    #[serde(default)]
    #[allow(dead_code)]
    pub downloads: HashMap<String, Artifact>,
    #[serde(default)]
    pub libraries: Vec<Library>,
    #[serde(default)]
    pub arguments: Option<Arguments>,
    #[serde(default)]
    pub minecraft_arguments: String,
    #[serde(default)]
    pub java_version: Option<JavaVersion>,
    #[serde(rename = "type", default)]
    pub version_type: String,
    /// 继承的原版版本 id（Fabric / Quilt 等加载器 profile 使用）。
    #[serde(default)]
    pub inherits_from: String,
    /// LiteLoader 等 launchwrapper profile 的 tweakClass。
    #[serde(default)]
    pub launchwrapper: Option<LaunchWrapper>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LaunchWrapper {
    #[serde(default)]
    pub tweak_class: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Artifact {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AssetIndexRef {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Library {
    #[serde(default)]
    pub name: String,
    /// Maven 仓库基地址（加载器 profile 常用这种写法，没有 downloads 字段）。
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub downloads: Option<LibDownloads>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub natives: HashMap<String, String>,
    #[serde(default)]
    pub extract: Option<Extract>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct LibDownloads {
    #[serde(default)]
    pub artifact: Option<Artifact>,
    #[serde(default)]
    pub classifiers: HashMap<String, Artifact>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Rule {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub os: Option<OsRule>,
    #[serde(default)]
    pub features: Option<HashMap<String, bool>>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct OsRule {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub version: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Extract {
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<Value>,
    #[serde(default)]
    pub jvm: Vec<Value>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct JavaVersion {
    #[serde(default)]
    #[allow(dead_code)]
    pub component: String,
    #[serde(default)]
    pub major_version: u32,
}

#[derive(Debug, Deserialize)]
struct AssetIndexFile {
    #[serde(default)]
    objects: HashMap<String, AssetObject>,
    #[serde(rename = "virtual", default)]
    is_virtual: bool,
    #[serde(rename = "map_to_resources", default)]
    map_to_resources: bool,
}

#[derive(Debug, Deserialize)]
struct AssetObject {
    hash: String,
    #[serde(default)]
    size: u64,
}

/* ---------------- 平台判定 ---------------- */

/// 当前系统在版本 JSON 中的名称。
pub fn os_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    }
}

/// 当前架构在版本 JSON 中的名称。
pub fn os_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86" => "x86",
        "aarch64" => "arm64",
        _ => "x86_64",
    }
}

/// classpath 分隔符。
pub fn classpath_separator() -> &'static str {
    if cfg!(target_os = "windows") {
        ";"
    } else {
        ":"
    }
}

/// 按官方规则判断一组 rule 在当前环境下是否放行。
///
/// 语义：无 rule 时默认放行；否则按顺序匹配，最后一条命中规则决定结果。
pub fn rule_allows(rules: &[Rule]) -> bool {
    if rules.is_empty() {
        return true;
    }
    let mut allowed = false;
    for rule in rules {
        let mut applies = true;
        if let Some(os) = &rule.os {
            if !os.name.is_empty() && os.name != os_name() {
                applies = false;
            }
            if !os.arch.is_empty() && os.arch != os_arch() {
                applies = false;
            }
        }
        if let Some(features) = &rule.features {
            // 启动器未开放 demo / 自定义分辨率等开关，一律按 false 处理。
            if features.values().any(|v| *v) {
                applies = false;
            }
        }
        if applies {
            allowed = rule.action == "allow";
        }
    }
    allowed
}

/// 由 Maven 坐标推导库文件相对路径，如 `net.foo:bar:1.0` → `net/foo/bar/1.0/bar-1.0.jar`。
fn maven_path(name: &str) -> Option<String> {
    let mut parts = name.split(':');
    let group = parts.next()?;
    let artifact = parts.next()?;
    let version = parts.next()?;
    let classifier = parts.next();
    let file = match classifier {
        Some(c) => format!("{artifact}-{version}-{c}.jar"),
        None => format!("{artifact}-{version}.jar"),
    };
    Some(format!(
        "{}/{artifact}/{version}/{file}",
        group.replace('.', "/")
    ))
}

/* ---------------- 下载基础能力 ---------------- */

struct Job {
    /// 该文件的所有候选地址（镜像 / 官方 / 加载器 Maven）。
    urls: Vec<String>,
    dest: PathBuf,
    sha1: String,
    size: u64,
    /// 给用户看的文件名。资源对象在磁盘上叫 sha1，进度里显示 `sounds/...ogg`
    /// 这类真实资源名，比一串哈希更容易判断下载到哪一步。
    label: Option<String>,
}

/// 下载单个任务（已存在且校验通过则跳过）。
///
/// 官方的依赖库 / 资源对象会自动补一个 BMCLAPI 镜像地址；镜像失败或
/// 校验不一致时回退官方源，用户不需要手动切源。
async fn run_job(client: &reqwest::Client, job: Job, file_threads: usize) -> Result<(), String> {
    let mut last_err = String::new();
    let mut candidates: Vec<String> = Vec::new();
    for raw in &job.urls {
        for url in crate::mirror::resource_urls(raw) {
            if !candidates.contains(&url) {
                candidates.push(url);
            }
        }
    }
    let candidate_count = candidates.len();
    for (idx, url) in candidates.iter().enumerate() {
        let from_mirror = url.starts_with(crate::mirror::BMCLAPI);
        // 镜像等非最后候选只快速尝试 1 次，失败立刻换官方源；最后一个候选重试 3 次。
        let attempts = if idx + 1 < candidate_count { 1 } else { 3 };
        match crate::download::fetch_to_file_tries(
            client,
            url,
            &job.dest,
            &job.sha1,
            job.size,
            file_threads,
            attempts,
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(e) => {
                if from_mirror {
                    // 镜像 429 / 连接被重置 / 超时后不要每个文件都再等三次；
                    // 短暂优先官方源，避免整个安装被镜像拖死。
                    crate::mirror::mark_mirror_failure();
                }
                last_err = e;
            }
        }
    }
    Err(last_err)
}

/// 并发执行下载任务，按阶段回报进度。
async fn run_jobs(
    client: &reqwest::Client,
    jobs: Vec<Job>,
    stage: &str,
    app: Option<&tauri::AppHandle>,
    task_threads: usize,
    file_threads: usize,
) -> Result<(), String> {
    use futures::StreamExt;

    let total = jobs.len();
    if total == 0 {
        return Ok(());
    }
    // 任务栏除了文件数，还要显示“已下载 / 总量”和速度，方便和 HMCL 一样
    // 判断当前网络是否还在动。没有提供大小的库按 0 计入，只影响显示。
    let total_bytes: u64 = jobs.iter().map(|job| job.size).sum();
    // 两个维度彼此独立：task_threads 控制同时下几个文件，
    // file_threads 控制每个文件内部切几片。
    //
    // 上限不要直接沿用用户配置的 256：资源文件通常只有几十 KB，
    // 256 个并发连接会在 macOS / 部分路由器上直接触发 connect 失败，
    // 表现为“error sending request for url”，启动卡在资源下载。
    // 16 个并发文件足以跑满带宽，同时明显更稳；单文件最多 8 片。
    const MAX_PARALLEL_FILES: usize = 64;
    let configured_threads = crate::download::clamp_threads(task_threads).min(MAX_PARALLEL_FILES);
    let file_threads = crate::download::clamp_threads(file_threads).min(8);
    // 资源文件有几千个、每个只有几十 KB 到几百 KB。默认配置只有 4 路时，
    // 安装时间几乎全耗在等 HTTP 往返上；这里对“大量小文件”自动提高并发，
    // 大文件或少量文件仍尊重用户设置，避免把带宽和连接数打满。
    let average_size = if total > 0 {
        total_bytes / total as u64
    } else {
        0
    };
    // 大文件数量不多时也适当提高文件并发；大量小资源（几百到几千个）直接
    // 拉满到 64 路，像 HMCL 一样把 HTTP 往返延迟藏起来。
    let task_threads = if average_size <= 2 * 1024 * 1024 {
        if total >= 120 {
            configured_threads.max(64)
        } else if total >= 40 {
            configured_threads.max(32)
        } else if total >= 12 {
            configured_threads.max(16)
        } else {
            configured_threads
        }
    } else if total >= 12 {
        configured_threads.max(16)
    } else {
        configured_threads
    };
    // 把目标文件名带进结果，任务列表才能显示“正在下载哪一个文件”。
    // 资源对象优先用逻辑名（sounds/...），库文件用文件名。
    let jobs: Vec<(Job, String)> = jobs
        .into_iter()
        .map(|job| {
            let label = job
                .label
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    job.dest
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| {
                    job.urls
                        .first()
                        .and_then(|u| u.rsplit('/').next())
                        .unwrap_or("文件")
                        .to_string()
                });
            (job, label)
        })
        .collect();
    let mut stream = futures::stream::iter(jobs.into_iter().map(|(job, label)| {
        let client = client.clone();
        let size = job.size;
        async move {
            run_job(&client, job, file_threads)
                .await
                .map(|_| (label, size))
        }
    }))
    .buffer_unordered(task_threads);

    let mut done = 0usize;
    let mut done_bytes = 0u64;
    let mut failed = None;
    // 进度事件按时间节流（约 8 次/秒）：几千个文件命中校验缓存时任务会瞬间完成，
    // 以前每 3 个文件发一次事件，上千次 IPC 反而比校验本身还慢。
    let mut last_emit = std::time::Instant::now();
    while let Some(result) = stream.next().await {
        match result {
            Ok((label, size)) => {
                done += 1;
                done_bytes = done_bytes.saturating_add(size);
                let due = done == total
                    || last_emit.elapsed() >= std::time::Duration::from_millis(120);
                if due
                    && let Some(app) = app
                {
                    last_emit = std::time::Instant::now();
                    let _ = app.emit(
                        "provision-progress",
                        serde_json::json!({
                            "stage": stage,
                            "detail": label,
                            "done": done,
                            "total": total,
                            "bytes_done": done_bytes,
                            "bytes_total": total_bytes,
                        }),
                    );
                }
            }
            Err(err) => {
                failed = Some(err);
                break;
            }
        }
    }
    // 本轮校验过哪些文件统一记进校验缓存，下次启动只做 stat。
    crate::verify_cache::flush();
    match failed {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// 把一组加载器 profile 的 libraries 预取到指定根目录。
///
/// 主要给 Forge / NeoForge 安装器使用：官方 installer 自己下载 libraries 时
/// 是串行的，也不走启动器的 BMCLAPI 镜像；先把 installer 声明的所有库按本
/// 启动器的并发 / 镜像链路下载好，installer 发现文件已存在就会跳过下载，
/// 只负责跑处理器。这样既保留官方 installer 的补丁链，又接近 HMCL 的安装速度。
pub(crate) async fn prefetch_libraries(
    lib_root: &Path,
    libs: &[Library],
    app: Option<&tauri::AppHandle>,
    stage: &str,
) -> Result<usize, String> {
    let client = crate::download::http_client()?;
    let cfg = crate::config::load();
    let mut jobs = Vec::new();
    let mut seen = HashSet::new();

    for lib in libs {
        if !rule_allows(&lib.rules) {
            continue;
        }
        let artifact = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref());
        let rel = artifact
            .map(|a| a.path.clone())
            .filter(|p| !p.is_empty())
            .or_else(|| maven_path(&lib.name));
        let Some(rel) = rel else {
            continue;
        };
        let dest = lib_root.join(&rel);
        if !seen.insert(dest.clone()) {
            continue;
        }
        let base = lib
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_end_matches('/').to_string());
        let (urls, sha1, size) = if let Some(artifact) = artifact {
            let urls = if !artifact.url.is_empty() {
                vec![artifact.url.clone()]
            } else if let Some(base) = &base {
                vec![format!("{base}/{rel}")]
            } else {
                continue;
            };
            (urls, artifact.sha1.clone(), artifact.size)
        } else if let Some(base) = &base {
            (vec![format!("{base}/{rel}")], String::new(), 0)
        } else {
            continue;
        };
        jobs.push(Job {
            urls,
            dest,
            sha1,
            size,
            label: rel.rsplit('/').next().map(|s| s.to_string()),
        });
    }

    let count = jobs.len();
    run_jobs(
        &client,
        jobs,
        stage,
        app,
        cfg.task_threads(),
        cfg.file_threads(),
    )
    .await?;
    Ok(count)
}

/* ---------------- 供给主流程 ---------------- */

/// 供给完成后的启动所需信息。
pub struct Provisioned {
    pub classpath: String,
    #[allow(dead_code)]
    pub natives_dir: PathBuf,
    #[allow(dead_code)]
    pub assets_dir: PathBuf,
    pub asset_index: String,
    pub main_class: String,
    pub java_major: Option<u32>,
    pub jvm_args: Vec<String>,
    pub game_args: Vec<String>,
    pub version_type: String,
}

/// 读取实例目录下缓存的 `version.json`。
#[allow(dead_code)]
pub fn load_detail(version_id: &str) -> Option<VersionDetail> {
    let path = crate::versions::instance_dir(version_id).join("version.json");
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// 读取实例的版本 JSON：外部实例直接读对方目录，自己下载的读缓存的 `version.json`。
pub fn load_detail_for(meta: &crate::versions::InstanceMeta) -> Option<VersionDetail> {
    let text = fs::read_to_string(meta.version_json_path()).ok()?;
    serde_json::from_str(&text).ok()
}

/// 在指定游戏根目录下查找某个版本的 JSON（兼容 `<id>.json` 与 `version.json` 两种命名）。
fn load_version_json_at(root: &std::path::Path, version_id: &str) -> Option<VersionDetail> {
    let dir = root.join("versions").join(version_id);
    for name in [format!("{version_id}.json"), "version.json".to_string()] {
        if let Ok(text) = fs::read_to_string(dir.join(name))
            && let Ok(detail) = serde_json::from_str::<VersionDetail>(&text)
        {
            return Some(detail);
        }
    }
    None
}

/// 读取某个已安装版本的 `version.json`。
#[allow(dead_code)]
fn load_version_json(version_id: &str) -> Option<VersionDetail> {
    let path = crate::versions::instance_dir(version_id).join("version.json");
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// 把父版本（原版）与子版本（加载器 profile）合并成完整描述。
fn merge_detail(parent: VersionDetail, child: VersionDetail) -> VersionDetail {
    let mut merged = parent;
    if !child.main_class.is_empty() {
        merged.main_class = child.main_class.clone();
    }
    merged.id = if child.id.is_empty() {
        merged.id
    } else {
        child.id.clone()
    };
    if child.java_version.is_some() {
        merged.java_version = child.java_version.clone();
    }
    if child.launchwrapper.is_some() {
        merged.launchwrapper = child.launchwrapper.clone();
    }
    if child.asset_index.is_some() {
        merged.asset_index = child.asset_index.clone();
    }
    if !child.version_type.is_empty() {
        merged.version_type = child.version_type.clone();
    }
    if !child.downloads.is_empty() {
        merged.downloads = child.downloads.clone();
    }

    // 加载器库优先，随后是原版库。
    let mut libraries = child.libraries.clone();
    libraries.extend(merged.libraries.clone());
    merged.libraries = libraries;

    let base_args = merged.arguments.take();
    merged.arguments = match (base_args, child.arguments.clone()) {
        (Some(mut base), Some(extra)) => {
            base.game.extend(extra.game);
            base.jvm.extend(extra.jvm);
            Some(base)
        }
        (Some(base), None) => Some(base),
        (None, Some(extra)) => Some(extra),
        (None, None) => None,
    };
    if !child.minecraft_arguments.is_empty() {
        merged.minecraft_arguments = child.minecraft_arguments.clone();
    }
    merged
}

/// 沿 `inheritsFrom` 链向上合并，最多 5 层，防止配置异常导致死循环。
#[allow(dead_code)]
fn resolve_inheritance(detail: VersionDetail) -> Result<VersionDetail, String> {
    resolve_inheritance_at(detail, &crate::paths::root_dir())
}

/// 在指定游戏根目录下解析继承链：外部实例的父版本也在对方目录里。
fn resolve_inheritance_at(
    mut detail: VersionDetail,
    root: &std::path::Path,
) -> Result<VersionDetail, String> {
    let mut depth = 0;
    while !detail.inherits_from.is_empty() {
        if depth >= 5 {
            return Err("版本继承链过深，请检查版本 JSON".into());
        }
        let parent_id = detail.inherits_from.clone();
        let parent = load_version_json_at(root, &parent_id)
            .ok_or_else(|| format!("缺少父版本 {parent_id}，请先下载该原版版本"))?;
        detail = merge_detail(parent, detail);
        depth += 1;
    }
    Ok(detail)
}

/// 组装启动参数中的占位符取值。
struct Placeholders {
    values: HashMap<String, String>,
}

impl Placeholders {
    /// 按启动上下文构建全部占位符。
    #[allow(clippy::too_many_arguments)]
    fn build(
        version_id: &str,
        game_dir: &Path,
        classpath: &str,
        natives_dir: &Path,
        assets_dir: &Path,
        asset_index: &str,
        version_type: &str,
        session: &crate::accounts::Session,
    ) -> Self {
        let mut values = HashMap::new();
        values.insert("auth_player_name".to_string(), session.name.clone());
        values.insert("version_name".to_string(), version_id.to_string());
        values.insert(
            "game_directory".to_string(),
            game_dir.to_string_lossy().into_owned(),
        );
        values.insert(
            "assets_root".to_string(),
            assets_dir.to_string_lossy().into_owned(),
        );
        values.insert("assets_index_name".to_string(), asset_index.to_string());
        values.insert("auth_uuid".to_string(), session.uuid.replace('-', ""));
        values.insert(
            "auth_access_token".to_string(),
            session.access_token.clone(),
        );
        values.insert("clientid".to_string(), String::new());
        values.insert("auth_xuid".to_string(), String::new());
        values.insert("user_type".to_string(), session.user_type.clone());
        values.insert("version_type".to_string(), version_type.to_string());
        values.insert(
            "natives_directory".to_string(),
            natives_dir.to_string_lossy().into_owned(),
        );
        values.insert("launcher_name".to_string(), "MCWeatherLauncher".to_string());
        values.insert(
            "launcher_version".to_string(),
            env!("CARGO_PKG_VERSION").to_string(),
        );
        values.insert("classpath".to_string(), classpath.to_string());
        values.insert(
            "classpath_separator".to_string(),
            classpath_separator().to_string(),
        );
        values.insert(
            "library_directory".to_string(),
            paths::libraries_dir().to_string_lossy().into_owned(),
        );
        Self { values }
    }

    /// 替换 `${key}` 形式的占位符；未知占位符原样保留。
    fn expand(&self, raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(start) = rest.find("${") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            match after.find('}') {
                Some(end) => {
                    let key = &after[..end];
                    match self.values.get(key) {
                        Some(v) => out.push_str(v),
                        None => {
                            out.push_str("${");
                            out.push_str(key);
                            out.push('}');
                        }
                    }
                    rest = &after[end + 1..];
                }
                None => {
                    out.push_str("${");
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }
}

/// 把 arguments 中的字符串 / 带 rules 的对象展开为参数列表。
fn expand_argument_list(list: &[Value], ph: &Placeholders) -> Vec<String> {
    let mut out = Vec::new();
    for item in list {
        match item {
            Value::String(s) => out.push(ph.expand(s)),
            Value::Object(map) => {
                let rules = map
                    .get("rules")
                    .and_then(|v| serde_json::from_value::<Vec<Rule>>(v.clone()).ok())
                    .unwrap_or_default();
                if !rule_allows(&rules) {
                    continue;
                }
                match map.get("value") {
                    Some(Value::String(s)) => out.push(ph.expand(s)),
                    Some(Value::Array(items)) => {
                        for v in items {
                            if let Some(s) = v.as_str() {
                                out.push(ph.expand(s));
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    out
}

/// 把旧版 `minecraftArguments` 字符串切成参数（支持双引号包裹的片段）。
fn split_legacy_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    for ch in raw.chars() {
        match ch {
            '"' => in_quote = !in_quote,
            ' ' if !in_quote => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// 解压原生库 jar 到目录，跳过 `extract.exclude` 指定的前缀。
/// 返回本次写出的相对路径，供解压缓存判断文件是否齐全。
fn extract_natives(jar: &Path, dest: &Path, exclude: &[String]) -> Result<Vec<String>, String> {
    let file = fs::File::open(jar).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut written = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let name_str = name.to_string_lossy().replace('\\', "/");
        if entry.is_dir() {
            continue;
        }
        if exclude.iter().any(|prefix| name_str.starts_with(prefix)) {
            continue;
        }
        let out = dest.join(&name);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        fs::write(&out, buf).map_err(|e| e.to_string())?;
        written.push(name_str);
    }
    Ok(written)
}

/// 原生库解压缓存的标记文件内容。
#[derive(serde::Serialize, serde::Deserialize)]
struct NativesStamp {
    /// 原生库 jar 列表（路径、大小、修改时间、排除列表）的指纹。
    source: String,
    /// 上次解压出的文件（相对 natives 目录）。
    files: Vec<String>,
}

fn mtime_nanos(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

/// 原生库解压来源的指纹：jar 被替换（大小或修改时间变化）或列表变化都会变。
fn natives_source(native_jars: &[(PathBuf, Vec<String>)]) -> String {
    let mut out = String::from("v1\n");
    for (jar, exclude) in native_jars {
        let (len, mtime) = fs::metadata(jar)
            .map(|m| (m.len(), mtime_nanos(&m)))
            .unwrap_or((0, 0));
        out.push_str(&format!(
            "{}\t{len}\t{mtime}\t{}\n",
            jar.to_string_lossy(),
            exclude.join(",")
        ));
    }
    out
}

/// 供给指定实例的全部依赖，返回启动所需信息。
pub async fn provision(
    version_id: &str,
    username: &str,
    uuid: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<Provisioned, String> {
    // 兼容旧调用：按离线会话供给。
    let session = crate::accounts::Session {
        name: username.to_string(),
        uuid: uuid.to_string(),
        access_token: "offline".into(),
        user_type: "legacy".into(),
        auth_server: String::new(),
    };
    provision_with_session(version_id, &session, app).await
}

/// 带登录会话的依赖供给：把真实 accessToken / UUID / userType 写进启动参数。
pub async fn provision_with_session(
    version_id: &str,
    session: &crate::accounts::Session,
    app: Option<&tauri::AppHandle>,
) -> Result<Provisioned, String> {
    let meta = crate::versions::load_instance(version_id)
        .ok_or_else(|| "实例不存在，请先下载该版本".to_string())?;
    let mut detail =
        load_detail_for(&meta).ok_or_else(|| "实例缺少版本元数据，请重新下载该版本".to_string())?;
    detail = resolve_inheritance_at(detail, &meta.base_root())?;

    let client = crate::download::http_client()?;
    // 安装/补全依赖前先自动测速选源（缓存 180 秒，不会重复探测）。
    crate::mirror::auto_select_source(&client).await;

    let lib_root = meta.libraries_root();
    let assets_root = meta.assets_root();
    let natives_dir = crate::versions::instance_dir(version_id).join("natives");
    fs::create_dir_all(&natives_dir).map_err(|e| e.to_string())?;

    // 1. 依赖库与原生库。
    let mut jobs = Vec::new();
    let mut classpath_entries: Vec<PathBuf> = Vec::new();
    let mut native_jars: Vec<(PathBuf, Vec<String>)> = Vec::new();

    for lib in &detail.libraries {
        if !rule_allows(&lib.rules) {
            continue;
        }
        // 没有 downloads、但有 maven 基地址的库（加载器 profile 常见写法）。
        let Some(downloads) = &lib.downloads else {
            if let (Some(base), Some(rel)) = (&lib.url, maven_path(&lib.name))
                && !base.is_empty()
                && !rel.is_empty()
            {
                let dest = lib_root.join(&rel);
                jobs.push(Job {
                    urls: vec![format!("{}/{rel}", base.trim_end_matches('/'))],
                    dest: dest.clone(),
                    sha1: String::new(),
                    size: 0,
                    label: None,
                });
                classpath_entries.push(dest);
            }
            continue;
        };

        if let Some(artifact) = &downloads.artifact {
            let rel = if artifact.path.is_empty() {
                maven_path(&lib.name).unwrap_or_default()
            } else {
                artifact.path.clone()
            };
            if !rel.is_empty() {
                let dest = lib_root.join(&rel);
                // 本地生成的库（OptiFine 补丁、launchwrapper）没有下载地址，
                // 只要文件已经落盘就加入 classpath；远程库则交给下载队列补齐。
                if !artifact.url.is_empty() {
                    jobs.push(Job {
                        urls: vec![artifact.url.clone()],
                        dest: dest.clone(),
                        sha1: artifact.sha1.clone(),
                        size: artifact.size,
                        label: None,
                    });
                    classpath_entries.push(dest);
                } else if dest.is_file() {
                    classpath_entries.push(dest);
                }
            }
        }

        // 原生库：取当前平台对应的 classifier。
        if let Some(classifier_raw) = lib.natives.get(os_name()) {
            let classifier = classifier_raw.replace("${arch}", os_arch());
            if let Some(artifact) = downloads.classifiers.get(&classifier)
                && !artifact.url.is_empty()
            {
                let rel = if artifact.path.is_empty() {
                    maven_path(&format!("{}:{}", lib.name, classifier)).unwrap_or_default()
                } else {
                    artifact.path.clone()
                };
                if !rel.is_empty() {
                    let dest = lib_root.join(&rel);
                    jobs.push(Job {
                        urls: vec![artifact.url.clone()],
                        dest: dest.clone(),
                        sha1: artifact.sha1.clone(),
                        size: artifact.size,
                        label: None,
                    });
                    let exclude = lib
                        .extract
                        .as_ref()
                        .map(|e| e.exclude.clone())
                        .unwrap_or_default();
                    native_jars.push((dest, exclude));
                }
            }
        }
    }

    let cfg = crate::config::load();
    let task_threads = cfg.task_threads();
    let file_threads = cfg.file_threads();
    run_jobs(
        &client,
        jobs,
        "正在下载依赖库",
        app,
        task_threads,
        file_threads,
    )
    .await?;

    // 2. 资源索引与资源对象。
    let mut asset_index_id = String::new();
    if let Some(index) = &detail.asset_index {
        asset_index_id = index.id.clone();
        if !index.url.is_empty() {
            let index_path = assets_root
                .join("indexes")
                .join(format!("{}.json", index.id));
            run_jobs(
                &client,
                vec![Job {
                    urls: crate::mirror::asset_index_urls(&index.id, &index.url),
                    dest: index_path.clone(),
                    sha1: index.sha1.clone(),
                    size: index.size,
                    label: Some(format!("{}.json", index.id)),
                }],
                "正在下载资源索引",
                app,
                task_threads,
                file_threads,
            )
            .await?;

            let text = fs::read_to_string(&index_path).map_err(|e| e.to_string())?;
            let index_file: AssetIndexFile =
                serde_json::from_str(&text).map_err(|e| format!("资源索引解析失败：{e}"))?;

            let mut jobs = Vec::with_capacity(index_file.objects.len());
            // 用资源逻辑名（sounds/...、textures/...）作为进度标签，而不是 sha1。
            for (asset_name, object) in &index_file.objects {
                if object.hash.len() < 2 {
                    continue;
                }
                let dest = assets_root
                    .join("objects")
                    .join(&object.hash[..2])
                    .join(&object.hash);
                jobs.push(Job {
                    urls: vec![format!(
                        "{}/{}/{}",
                        RESOURCES_BASE,
                        &object.hash[..2],
                        object.hash
                    )],
                    dest,
                    sha1: object.hash.clone(),
                    size: object.size,
                    label: Some(asset_name.clone()),
                });
            }
            run_jobs(
                &client,
                jobs,
                "正在下载资源文件",
                app,
                task_threads,
                file_threads,
            )
            .await?;

            // 老版本（1.7 以前）游戏从虚拟目录 / resources 目录读资源。
            if index_file.is_virtual || index_file.map_to_resources {
                let virtual_root = assets_root.join("virtual").join(&index.id);
                let legacy_root = meta.resources_dir();
                for (name, object) in &index_file.objects {
                    let src = assets_root
                        .join("objects")
                        .join(&object.hash[..2])
                        .join(&object.hash);
                    if index_file.is_virtual {
                        let dest = virtual_root.join(name);
                        if let Some(parent) = dest.parent() {
                            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                        }
                        if !dest.exists() {
                            let _ = fs::copy(&src, &dest);
                        }
                    }
                    if index_file.map_to_resources {
                        let dest = legacy_root.join(name);
                        if let Some(parent) = dest.parent() {
                            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                        }
                        if !dest.exists() {
                            let _ = fs::copy(&src, &dest);
                        }
                    }
                }
            }
        }
    }

    // 3. 解压原生库。jar 没变、上次解压出的文件也都还在时直接跳过，
    //    不必每次启动都把 dll/so 重新写一遍（Windows 上还会触发杀毒扫描）。
    fs::create_dir_all(&natives_dir).map_err(|e| e.to_string())?;
    if !native_jars.is_empty() {
        let stamp_path = natives_dir.join(".mcw-natives.json");
        let source = natives_source(&native_jars);
        let stamped = fs::read_to_string(&stamp_path)
            .ok()
            .and_then(|text| serde_json::from_str::<NativesStamp>(&text).ok())
            .is_some_and(|stamp| {
                stamp.source == source
                    && stamp
                        .files
                        .iter()
                        .all(|rel| natives_dir.join(rel).is_file())
            });
        if !stamped {
            let mut files = Vec::new();
            for (jar, exclude) in &native_jars {
                files.extend(extract_natives(jar, &natives_dir, exclude)?);
            }
            files.sort();
            files.dedup();
            let stamp = NativesStamp { source, files };
            if let Ok(text) = serde_json::to_string(&stamp) {
                let _ = fs::write(&stamp_path, text);
            }
        }
    }

    // 4. classpath：客户端 jar 在前，其余库按版本 JSON 顺序。
    let jar = meta.jar_path();
    if !jar.exists() {
        return Err("客户端 jar 缺失，请重新下载该版本".into());
    }
    let mut cp_parts = vec![jar.to_string_lossy().into_owned()];
    cp_parts.extend(
        classpath_entries
            .iter()
            .map(|p| p.to_string_lossy().into_owned()),
    );
    let classpath = cp_parts.join(classpath_separator());

    // 5. 先构造占位符上下文（参数里要引用 classpath 等）。
    let mut prov = Provisioned {
        classpath,
        natives_dir: natives_dir.clone(),
        assets_dir: assets_root.clone(),
        asset_index: asset_index_id,
        main_class: detail.main_class.clone(),
        java_major: detail.java_version.as_ref().and_then(|j| {
            if j.major_version > 0 {
                Some(j.major_version)
            } else {
                None
            }
        }),
        jvm_args: Vec::new(),
        game_args: Vec::new(),
        version_type: if detail.version_type.is_empty() {
            meta.local.version_type.clone()
        } else {
            detail.version_type.clone()
        },
    };

    let version_name = if detail.id.is_empty() {
        meta.local.id.clone()
    } else {
        detail.id.clone()
    };
    let ph = Placeholders::build(
        &version_name,
        &meta.run_dir(),
        &prov.classpath,
        &natives_dir,
        &assets_root,
        &prov.asset_index,
        &prov.version_type,
        session,
    );

    // 6. JVM 参数。
    let mut jvm_args: Vec<String> = Vec::new();
    if let Some(args) = &detail.arguments {
        jvm_args = expand_argument_list(&args.jvm, &ph);
    }
    if jvm_args.is_empty() {
        // 旧版本没有 arguments 字段，使用等价默认值。
        jvm_args.push(format!(
            "-Djava.library.path={}",
            natives_dir.to_string_lossy()
        ));
        jvm_args.push("-cp".into());
        jvm_args.push(prov.classpath.clone());
    }
    prov.jvm_args = jvm_args;

    // 7. 游戏参数。
    let mut game_args = Vec::new();
    if let Some(args) = &detail.arguments {
        game_args = expand_argument_list(&args.game, &ph);
    }
    if game_args.is_empty() && !detail.minecraft_arguments.is_empty() {
        game_args = split_legacy_args(&detail.minecraft_arguments)
            .into_iter()
            .map(|s| ph.expand(&s))
            .collect();
    }
    // LiteLoader / LaunchWrapper：启动器原本负责把 tweakClass 传给主类。
    if let Some(lw) = &detail.launchwrapper
        && !lw.tweak_class.is_empty()
    {
        game_args.push("--tweakClass".into());
        game_args.push(lw.tweak_class.clone());
    }
    prov.game_args = game_args;

    Ok(prov)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maven_path_standard() {
        assert_eq!(
            maven_path("org.lwjgl:lwjgl:3.3.3").unwrap(),
            "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar"
        );
        assert_eq!(
            maven_path("org.lwjgl:lwjgl:3.3.3:natives-linux").unwrap(),
            "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar"
        );
    }

    #[test]
    fn rules_empty_allows() {
        assert!(rule_allows(&[]));
    }

    #[test]
    fn rules_os_filter() {
        // 只允许「不是当前系统」的规则应被拒绝，反之放行。
        let other = if os_name() == "windows" {
            "linux"
        } else {
            "windows"
        };
        let allow_other = vec![Rule {
            action: "allow".into(),
            os: Some(OsRule {
                name: other.to_string(),
                arch: String::new(),
                version: String::new(),
            }),
            features: None,
        }];
        assert!(!rule_allows(&allow_other));

        let allow_self = vec![Rule {
            action: "allow".into(),
            os: Some(OsRule {
                name: os_name().to_string(),
                arch: String::new(),
                version: String::new(),
            }),
            features: None,
        }];
        assert!(rule_allows(&allow_self));
    }

    #[test]
    fn rules_disallow_after_allow() {
        let rules = vec![
            Rule {
                action: "allow".into(),
                os: None,
                features: None,
            },
            Rule {
                action: "disallow".into(),
                os: Some(OsRule {
                    name: os_name().to_string(),
                    arch: String::new(),
                    version: String::new(),
                }),
                features: None,
            },
        ];
        assert!(!rule_allows(&rules));
    }

    #[test]
    fn placeholder_expands_known_and_keeps_unknown() {
        let ph = Placeholders::build(
            "1.20.4",
            Path::new("/tmp/inst"),
            "a.jar:b.jar",
            Path::new("/tmp/natives"),
            Path::new("/tmp/assets"),
            "5",
            "release",
            &crate::accounts::Session {
                name: "Steve".into(),
                uuid: "uuid-1".into(),
                access_token: "offline".into(),
                user_type: "legacy".into(),
                auth_server: String::new(),
            },
        );
        assert_eq!(
            ph.expand("--username ${auth_player_name}"),
            "--username Steve"
        );
        assert_eq!(ph.expand("--version ${version_name}"), "--version 1.20.4");
        assert_eq!(ph.expand("${unknown_key}"), "${unknown_key}");
        assert_eq!(
            ph.expand("-cp ${classpath}"),
            format!("-cp a.jar{}b.jar", classpath_separator())
        );
    }

    #[test]
    fn legacy_args_split_respects_quotes() {
        let args = split_legacy_args("--username ${auth_player_name} --demo --width 800");
        assert_eq!(
            args,
            vec![
                "--username",
                "${auth_player_name}",
                "--demo",
                "--width",
                "800"
            ]
        );
    }

    #[test]
    fn natives_source_changes_when_jar_changes() {
        let dir = std::env::temp_dir().join(format!("mcw-nstatus-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let jar = dir.join("n.jar");
        fs::write(&jar, b"one").unwrap();
        let jars = vec![(jar.clone(), vec!["META-INF/".to_string()])];
        let a = natives_source(&jars);
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&jar, b"two-two").unwrap();
        let b = natives_source(&jars);
        assert_ne!(a, b, "jar 大小/修改时间变化后指纹必须变化");
        assert_eq!(b, natives_source(&jars), "没变化时指纹应稳定");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 本机实测用：连续供给两次，第一次是冷缓存（逐个 SHA-1），第二次应命中缓存。
    /// 需要本机已下载对应实例，默认忽略。
    #[test]
    #[ignore = "本机实测用，需要已下载实例"]
    fn bench_provision_cache() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let session = crate::accounts::Session {
                name: "Bench".into(),
                uuid: crate::accounts::offline_uuid("Bench"),
                access_token: "offline".into(),
                user_type: "legacy".into(),
                auth_server: String::new(),
            };
            let version = std::env::var("MCW_BENCH_INSTANCE")
                .unwrap_or_else(|_| "1.20.1-forge-47.4.29".to_string());
            let t = std::time::Instant::now();
            provision_with_session(&version, &session, None)
                .await
                .expect("首次供给失败");
            println!("provision cold: {:?}", t.elapsed());
            let t = std::time::Instant::now();
            provision_with_session(&version, &session, None)
                .await
                .expect("二次供给失败");
            println!("provision warm: {:?}", t.elapsed());
        });
    }

    /// 端到端拉取一个真实版本的完整依赖，校验 classpath 与资源落盘。
    ///
    /// 需要联网，默认忽略；用 `cargo test e2e_provision -- --ignored --nocapture` 运行。
    #[test]
    #[ignore = "需要联网下载完整版本依赖"]
    fn e2e_provision_vanilla() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let version = "1.20.4";
            let local = crate::versions::download_version_inner(version, None)
                .await
                .expect("版本下载失败");
            assert_eq!(local.mc_version, version);

            let uuid = crate::accounts::offline_uuid("Steve");
            let prov = provision(version, "Steve", &uuid, None)
                .await
                .expect("依赖供给失败");

            let entries: Vec<&str> = prov.classpath.split(classpath_separator()).collect();
            assert!(entries.len() > 40, "classpath 条目过少：{}", entries.len());
            for entry in &entries {
                assert!(Path::new(entry).exists(), "classpath 缺少文件：{entry}");
            }
            // 1.19 起原生库以 classifier 库形式进入 classpath，不再走 natives 解压；
            // 旧版本则在版本 JSON 里声明 natives 映射，必须解压到实例目录。
            let detail = load_detail(version).expect("版本元数据缺失");
            let detail = resolve_inheritance(detail).expect("版本继承解析失败");
            let declares_natives = detail.libraries.iter().any(|l| !l.natives.is_empty());
            if declares_natives {
                assert!(
                    prov.natives_dir
                        .read_dir()
                        .map(|mut d| d.next().is_some())
                        .unwrap_or(false),
                    "旧版原生库未解压"
                );
            } else {
                assert!(
                    entries.iter().any(|e| e.contains("natives-")),
                    "现代版本的原生库未进入 classpath"
                );
            }
            assert!(!prov.asset_index.is_empty(), "缺少资源索引 id");
            assert!(
                prov.assets_dir
                    .join("indexes")
                    .join(format!("{}.json", prov.asset_index))
                    .exists(),
                "资源索引文件缺失"
            );
            assert!(prov.game_args.iter().any(|a| a == "--username"));
            assert!(prov.game_args.iter().any(|a| a == "Steve"));
            assert!(
                prov.jvm_args
                    .iter()
                    .any(|a| a.contains("java.library.path"))
            );
            println!("classpath 条目数：{}", entries.len());
            println!("资源目录：{}", prov.assets_dir.display());
        });
    }

    /// 真实启动验证：下载 Java 17 → 供给依赖 → 拉起客户端，检查日志无类加载错误。
    ///
    /// 需要图形环境（可用 Xvfb）与联网，默认忽略。
    #[test]
    #[ignore = "需要图形环境与联网"]
    fn e2e_launch_vanilla() {
        use std::process::Stdio;

        let display_ok = std::env::var("DISPLAY")
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        if !display_ok {
            eprintln!("跳过：未设置 DISPLAY");
            return;
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let version = "1.20.4";
            let java = crate::java::download_jre_inner(17)
                .await
                .expect("JRE 17 下载失败");
            println!("Java: {java}");

            let uuid = crate::accounts::offline_uuid("Steve");
            let prov = provision(version, "Steve", &uuid, None)
                .await
                .expect("依赖供给失败");

            let dir = crate::versions::instance_dir(version);
            let mut cmd = crate::launch::build_command(&java, &prov, 1024, 2048, &[], "", None);
            cmd.current_dir(&dir)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            let mut child = cmd.spawn().expect("启动进程失败");
            std::thread::sleep(std::time::Duration::from_secs(30));
            let running = child.try_wait().ok().flatten().is_none();
            let _ = child.kill();
            let _ = child.wait();

            let log = fs::read_to_string(dir.join("logs/latest.log")).unwrap_or_default();
            println!("进程仍在运行：{running}");
            for line in log.lines().take(30) {
                println!("[log] {line}");
            }

            assert!(
                !log.contains("UnsupportedClassVersionError"),
                "Java 版本不匹配"
            );
            assert!(!log.contains("ClassNotFoundException"), "classpath 不完整");
            assert!(
                log.contains("Setting user") || log.contains("Backend library") || running,
                "游戏未能进入初始化阶段（日志为空或立即崩溃）"
            );
        });
    }

    #[test]
    fn classpath_separator_matches_platform() {
        if cfg!(target_os = "windows") {
            assert_eq!(classpath_separator(), ";");
        } else {
            assert_eq!(classpath_separator(), ":");
        }
    }
}
