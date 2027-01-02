//! 独立 Minecraft 服务器：创建、启停、控制台、server.properties 与模组/插件管理。
//!
//! 服务器实例放在数据目录的 `servers/<id>/` 下，每个实例一个独立目录：
//! `server.jar`（或 Forge/NeoForge 的 libraries + args 文件）、`server.properties`、
//! `eula.txt`、`mods/`、`plugins/`、`logs/`。
//! 运行中的进程由 `ServerManager` 持有，控制台输出同时写入 `logs/latest.log`
//! 并通过 `server-log` 事件推给前端。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};

use crate::{config, download, java, mirror, paths};

const DEFAULT_PORT: u16 = 25565;
const DEFAULT_MAX_PLAYERS: u32 = 20;
const STOP_WAIT: Duration = Duration::from_secs(10);

/// 服务器实例元数据（落盘为 `server.json`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerInstance {
    pub id: String,
    pub name: String,
    pub mc_version: String,
    /// vanilla / paper / fabric / forge / neoforge / quilt / custom
    pub loader: String,
    #[serde(default)]
    pub loader_version: String,
    /// 启动 jar 文件名，默认 server.jar。
    pub jar: String,
    pub port: u16,
    #[serde(default)]
    pub max_players: u32,
    #[serde(default)]
    pub online_mode: bool,
    /// 实例级 Java 路径；空表示自动检测。
    #[serde(default)]
    pub java: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory_mb: Option<u32>,
    #[serde(default)]
    pub jvm_args: String,
    pub created_at: String,
    #[serde(default)]
    pub eula: bool,
    /// 进程异常退出后自动重启（最多连续 3 次）。
    #[serde(default = "default_auto_restart")]
    pub auto_restart: bool,
    /// 外部已有服务器目录（空表示由启动器在 servers/<id>/ 下创建和管理）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub external_dir: String,
}

fn default_auto_restart() -> bool {
    true
}

/// 运行状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerStatus {
    pub running: bool,
    pub ready: bool,
    pub pid: Option<u32>,
    pub started_at: String,
    pub players: Vec<String>,
    pub player_count: usize,
    pub log_path: String,
}

/// 外部服务器目录扫描结果（导入前预览）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalServerPreview {
    pub dir: String,
    pub name: String,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: String,
    pub jar: String,
    pub port: u16,
    pub max_players: u32,
    pub online_mode: bool,
    pub eula: bool,
    /// 目录根部的候选服务端 jar（供导入时选择）。
    pub jars: Vec<String>,
    /// Forge / NeoForge 是否已经存在 libraries 参数文件（此时 jar 可为空）。
    pub uses_args: bool,
    pub warnings: Vec<String>,
}

/// 导入外部服务器的可编辑选项；未提供的字段沿用自动识别结果。
#[derive(Debug, Deserialize, Default)]
pub struct ImportExternalServerOptions {
    pub dir: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub mc_version: Option<String>,
    #[serde(default)]
    pub loader: Option<String>,
    #[serde(default)]
    pub loader_version: Option<String>,
    #[serde(default)]
    pub jar: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub max_players: Option<u32>,
    #[serde(default)]
    pub online_mode: Option<bool>,
    #[serde(default)]
    pub min_memory_mb: Option<u32>,
    #[serde(default)]
    pub max_memory_mb: Option<u32>,
    #[serde(default)]
    pub jvm_args: Option<String>,
    #[serde(default)]
    pub eula: Option<bool>,
}

/// 列表 / 详情统一返回：实例 + 目录 + 实时状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerView {
    #[serde(flatten)]
    pub server: ServerInstance,
    pub dir: String,
    pub status: ServerStatus,
}

/// server.properties 的一行键值（保留文件中的顺序）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerProperty {
    pub key: String,
    pub value: String,
}

/// 服务器目录里的一个模组 / 插件文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerFile {
    /// 逻辑文件名，启用和禁用都叫这个名字（.jar）。
    pub name: String,
    pub size: u64,
    pub enabled: bool,
    pub folder: String,
}

/// 服务器备份文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerBackup {
    pub name: String,
    pub size: u64,
    /// Unix 毫秒时间戳。
    pub created_at: u64,
}

/// 玩家管理面板一次返回白名单、OP、封禁和在线玩家。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerPlayers {
    pub whitelist: Vec<String>,
    pub ops: Vec<String>,
    pub banned: Vec<String>,
    pub online: Vec<String>,
    pub whitelist_enabled: bool,
}

#[derive(Debug, Deserialize)]
pub struct CreateServerOptions {
    pub name: String,
    pub mc_version: String,
    #[serde(default)]
    pub loader: String,
    #[serde(default)]
    pub loader_version: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub max_players: Option<u32>,
    #[serde(default)]
    pub online_mode: Option<bool>,
    #[serde(default)]
    pub min_memory_mb: Option<u32>,
    #[serde(default)]
    pub max_memory_mb: Option<u32>,
    #[serde(default)]
    pub jvm_args: String,
    #[serde(default)]
    pub eula: bool,
    /// 自定义服务端 jar 的本地路径（loader=custom 时必填）。
    #[serde(default)]
    pub jar_path: String,
}

#[derive(Debug, Deserialize, Default)]
pub struct ServerSettings {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub min_memory_mb: Option<u32>,
    #[serde(default)]
    pub max_memory_mb: Option<u32>,
    #[serde(default)]
    pub jvm_args: Option<String>,
    #[serde(default)]
    pub java: Option<String>,
    #[serde(default)]
    pub auto_restart: Option<bool>,
}

struct ServerProcess {
    child: Arc<Mutex<Child>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    pid: u32,
    started_at: String,
    ready: Arc<AtomicBool>,
    players: Arc<Mutex<BTreeSet<String>>>,
    alive: Arc<AtomicBool>,
    /// 用户主动停止/删除/强杀时置位，避免被自动重启。
    stopping: Arc<AtomicBool>,
    /// 本次启动前已经连续自动重启的次数，用于限制崩溃循环。
    restart_attempt: u32,
    log_path: PathBuf,
}

/// Tauri 管理的运行中服务器表。
#[derive(Default)]
pub struct ServerManager {
    inner: Arc<Mutex<HashMap<String, Arc<ServerProcess>>>>,
}

impl ServerManager {
    /// 是否至少有一个托管服务器正在运行。
    ///
    /// 启动游戏前用它决定启动器是否自动退出：没有服务器运行时交给轻量监控程序看护，
    /// 有服务器运行则保持启动器打开并继续由启动器内部监控。
    pub fn any_running(&self) -> bool {
        self.inner
            .lock()
            .map(|map| {
                map.values()
                    .any(|proc| proc.alive.load(Ordering::SeqCst))
            })
            .unwrap_or(false)
    }
}

fn now_secs() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_else(|_| "0".into())
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if (c.is_whitespace() || c == '-' || c == '_') && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 24 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "server".into() } else { out }
}

pub(crate) fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id == "."
        || id == ".."
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("服务器 ID 不合法".into());
    }
    Ok(())
}

/// 启动器里保存服务器元数据（server.json / 外部实例备份）的目录。
pub(crate) fn server_meta_dir(id: &str) -> Result<PathBuf, String> {
    validate_id(id)?;
    Ok(paths::servers_dir().join(id))
}

/// 服务器实际数据目录：外部登记的服务器指向原目录，其余指向 servers/<id>/。
pub(crate) fn server_dir(id: &str) -> Result<PathBuf, String> {
    let meta = server_meta_dir(id)?;
    if let Ok(text) = fs::read_to_string(meta.join("server.json"))
        && let Ok(server) = serde_json::from_str::<ServerInstance>(&text)
    {
        let external = server.external_dir.trim();
        if !external.is_empty() {
            return Ok(PathBuf::from(external));
        }
    }
    Ok(meta)
}

pub(crate) fn load_server(id: &str) -> Result<ServerInstance, String> {
    let path = server_meta_dir(id)?.join("server.json");
    let text = fs::read_to_string(&path).map_err(|_| "服务器实例不存在".to_string())?;
    serde_json::from_str(&text).map_err(|e| format!("服务器配置损坏：{e}"))
}

/// 供内容下载复用：返回服务器根目录、MC 版本、加载器和显示名。
///
/// 服务器加载器在 `server.json` 里是小写（fabric/forge/neoforge/quilt），
/// 内容接口需要首字母大写的展示名；这里统一转换，避免依赖解析按错误加载器过滤。
pub(crate) fn content_target(id: &str) -> Result<(PathBuf, String, String, String), String> {
    let server = load_server(id)?;
    let loader = match server.loader.to_ascii_lowercase().as_str() {
        "fabric" => "Fabric",
        "forge" => "Forge",
        "neoforge" => "NeoForge",
        "quilt" => "Quilt",
        "paper" => "Paper",
        "vanilla" => "Vanilla",
        "custom" => "Custom",
        other => other,
    }
    .to_string();
    Ok((
        server_dir(&server.id)?,
        server.mc_version,
        loader,
        server.name,
    ))
}

fn save_server(server: &ServerInstance) -> Result<(), String> {
    // 元数据始终写在启动器自己的 servers/<id>/ 下；外部服务器不往原目录写 server.json。
    let dir = server_meta_dir(&server.id)?;
    fs::create_dir_all(&dir).map_err(|e| format!("创建服务器目录失败：{e}"))?;
    let text = serde_json::to_string_pretty(server).map_err(|e| e.to_string())?;
    fs::write(dir.join("server.json"), text).map_err(|e| format!("保存服务器配置失败：{e}"))
}

fn status_for(proc: Option<&Arc<ServerProcess>>) -> ServerStatus {
    let Some(proc) = proc else {
        return ServerStatus::default();
    };
    let running = proc.alive.load(Ordering::SeqCst);
    let players = if running {
        proc.players
            .lock()
            .map(|p| p.iter().cloned().collect::<Vec<_>>())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    ServerStatus {
        running,
        ready: running && proc.ready.load(Ordering::SeqCst),
        pid: running.then_some(proc.pid),
        started_at: proc.started_at.clone(),
        player_count: players.len(),
        players,
        log_path: proc.log_path.to_string_lossy().into_owned(),
    }
}

fn view_for(manager: &ServerManager, server: ServerInstance) -> Result<ServerView, String> {
    let dir = server_dir(&server.id)?;
    let proc = manager
        .inner
        .lock()
        .map_err(|_| "服务器状态锁损坏".to_string())?
        .get(&server.id)
        .cloned();
    Ok(ServerView {
        server,
        dir: dir.to_string_lossy().into_owned(),
        status: status_for(proc.as_ref()),
    })
}

fn managed(manager: &ServerManager, id: &str) -> Result<Option<Arc<ServerProcess>>, String> {
    managed_map(&manager.inner, id)
}

/// 供服务器 AI 上下文读取实时运行状态。
pub(crate) fn ai_status_for(id: &str, manager: &ServerManager) -> ServerStatus {
    match managed(manager, id) {
        Ok(Some(proc)) => status_for(Some(&proc)),
        _ => ServerStatus::default(),
    }
}

fn managed_map(
    map: &Arc<Mutex<HashMap<String, Arc<ServerProcess>>>>,
    id: &str,
) -> Result<Option<Arc<ServerProcess>>, String> {
    Ok(map
        .lock()
        .map_err(|_| "服务器状态锁损坏".to_string())?
        .get(id)
        .cloned())
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent(concat!(
            "MCWeatherLauncher/",
            env!("CARGO_PKG_VERSION"),
            " (+https://github.com/TaijiSectLeader/rustmc-launcher)"
        ))
        .build()
        .unwrap_or_default()
}

fn emit_progress(app: &tauri::AppHandle, stage: &str, detail: &str, progress: u8) {
    let _ = app.emit(
        "server-progress",
        serde_json::json!({
            "stage": stage,
            "detail": detail,
            "progress": progress,
        }),
    );
}

/// 列出所有服务器。
#[tauri::command]
pub fn list_servers(manager: State<'_, ServerManager>) -> Result<Vec<ServerView>, String> {
    let mut out = Vec::new();
    let root = paths::servers_dir();
    let Ok(entries) = fs::read_dir(root) else {
        return Ok(out);
    };
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path().join("server.json")) else {
            continue;
        };
        let Ok(server) = serde_json::from_str::<ServerInstance>(&text) else {
            continue;
        };
        if let Ok(view) = view_for(&manager, server) {
            out.push(view);
        }
    }
    out.sort_by(|a, b| b.server.created_at.cmp(&a.server.created_at));
    Ok(out)
}

/// 读取单个服务器（含状态）。
#[tauri::command]
pub fn get_server(id: String, manager: State<'_, ServerManager>) -> Result<ServerView, String> {
    view_for(&manager, load_server(&id)?)
}

/// 读取服务器状态。
#[tauri::command]
pub fn get_server_status(
    id: String,
    manager: State<'_, ServerManager>,
) -> Result<ServerStatus, String> {
    let proc = managed(&manager, &id)?;
    Ok(status_for(proc.as_ref()))
}

/// 供服务器联机使用：读取服务端配置和实时状态。
pub(crate) fn runtime_for_lan(
    id: &str,
    manager: &ServerManager,
) -> Result<(ServerInstance, ServerStatus), String> {
    let server = load_server(id)?;
    let proc = managed(manager, id)?;
    Ok((server, status_for(proc.as_ref())))
}


fn normalize_server_loader(raw: &str) -> Result<String, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "vanilla" => Ok("vanilla".to_string()),
        "paper" => Ok("paper".to_string()),
        "fabric" => Ok("fabric".to_string()),
        "forge" => Ok("forge".to_string()),
        "neoforge" | "neo-forge" => Ok("neoforge".to_string()),
        "quilt" => Ok("quilt".to_string()),
        "custom" => Ok("custom".to_string()),
        other => Err(format!("不支持的服务端类型：{other}")),
    }
}

fn read_property_map(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(text) = fs::read_to_string(dir.join("server.properties")) else {
        return out;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            out.insert(key.trim().to_string(), value.trim().to_string());
        }
    }
    out
}

/// 从任意字符串里提取形如 1.20.1 / 1.21 / 1.7.10 的 Minecraft 版本号。
fn extract_mc_versions(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'1'
            && bytes[i + 1] == b'.'
            && bytes[i + 2].is_ascii_digit()
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        {
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.') {
                j += 1;
            }
            let mut token = &text[i..j];
            while token.ends_with('.') {
                token = &token[..token.len() - 1];
            }
            let parts = token.split('.').collect::<Vec<_>>();
            if (2..=3).contains(&parts.len())
                && parts
                    .iter()
                    .all(|part| !part.is_empty() && part.len() <= 3 && part.chars().all(|c| c.is_ascii_digit()))
            {
                out.push(token.to_string());
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

fn neoforge_mc_from_version(version: &str) -> String {
    let mut parts = version.split('.');
    let major = parts.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    match (major, minor) {
        (20, 2) => "1.20.2".to_string(),
        (20, 3) => "1.20.3".to_string(),
        (20, 4) => "1.20.4".to_string(),
        (20, 5) => "1.20.5".to_string(),
        (20, 6) => "1.20.6".to_string(),
        (21, 0) => "1.21".to_string(),
        (21, m) => format!("1.21.{m}"),
        _ => String::new(),
    }
}

fn detect_mc_version_from_log(dir: &Path) -> Option<String> {
    let path = dir.join("logs").join("latest.log");
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(256 * 1024);
    if start > 0 {
        file.seek(SeekFrom::Start(start)).ok()?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    for marker in [
        "Starting minecraft server version ",
        "Minecraft Version: ",
        "minecraft_version\":\"",
        "minecraft_version\": \"",
    ] {
        if let Some(pos) = text.rfind(marker) {
            let rest = &text[pos + marker.len()..];
            let head = rest.chars().take(120).collect::<String>();
            if let Some(v) = extract_mc_versions(&head).into_iter().next() {
                return Some(v);
            }
        }
    }
    None
}

fn collect_args_files_any(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_args_files_any(&path, depth + 1, out);
        } else if path.file_name().and_then(|n| n.to_str()) == Some("unix_args.txt")
            || path.file_name().and_then(|n| n.to_str()) == Some("win_args.txt")
        {
            out.push(path);
        }
    }
}

struct LoaderArgsDetection {
    loader: String,
    mc_version: String,
    loader_version: String,
}

fn detect_loader_args(dir: &Path) -> Option<LoaderArgsDetection> {
    let mut found = Vec::new();
    collect_args_files_any(&dir.join("libraries"), 0, &mut found);
    // 当前系统对应的参数文件优先。
    let preferred = if cfg!(windows) { "win_args.txt" } else { "unix_args.txt" };
    found.sort_by_key(|p| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == preferred { 0 } else { 1 }
    });
    for path in found {
        let full = path.to_string_lossy().to_ascii_lowercase();
        let loader = if full.contains("neoforge") || full.contains("neoforged") {
            "neoforge"
        } else if full.contains("minecraftforge") {
            "forge"
        } else {
            continue;
        };
        let rel = path.strip_prefix(dir.join("libraries")).unwrap_or(&path);
        let comps = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let mut version_seg = String::new();
        for i in 0..comps.len() {
            let c = comps[i].to_ascii_lowercase();
            if (c == "forge" || c == "neoforge" || c == "neoforged")
                && let Some(next) = comps.get(i + 1)
            {
                if next.ends_with(".txt") {
                    continue;
                }
                version_seg = next.clone();
            }
        }
        let mut mc_version = String::new();
        let mut loader_version = String::new();
        if let Some((left, right)) = version_seg.split_once('-')
            && !left.is_empty()
            && left.starts_with("1.")
        {
            mc_version = left.to_string();
            loader_version = right.to_string();
        }
        if loader_version.is_empty() && !version_seg.is_empty() {
            loader_version = version_seg.clone();
            if loader == "neoforge" {
                mc_version = neoforge_mc_from_version(&version_seg);
            }
        }
        if mc_version.is_empty() {
            mc_version = extract_mc_versions(&full).into_iter().next().unwrap_or_default();
        }
        return Some(LoaderArgsDetection {
            loader: loader.to_string(),
            mc_version,
            loader_version,
        });
    }
    None
}

fn first_subdir_name(path: &Path) -> Option<String> {
    let mut names = fs::read_dir(path)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect::<Vec<_>>();
    names.sort();
    names.pop()
}

fn detect_lib_loader_version(dir: &Path, loader: &str, mc_version: &str) -> Option<String> {
    let libs = dir.join("libraries");
    match loader {
        "fabric" => first_subdir_name(&libs.join("net/fabricmc/fabric-loader")),
        "quilt" => first_subdir_name(&libs.join("org/quiltmc/quilt-loader")),
        "forge" => {
            let base = libs.join("net/minecraftforge/forge");
            let entries = fs::read_dir(base).ok()?;
            let mut found = entries
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .collect::<Vec<_>>();
            found.sort();
            if !mc_version.is_empty()
                && let Some(hit) = found.iter().rev().find(|n| n.starts_with(&format!("{mc_version}-")))
            {
                return Some(hit.trim_start_matches(&format!("{mc_version}-")).to_string());
            }
            found.pop().map(|v| v.split_once('-').map(|(_, r)| r.to_string()).unwrap_or(v))
        }
        "neoforge" => first_subdir_name(&libs.join("net/neoforged/neoforge"))
            .or_else(|| {
                let base = libs.join("net/neoforged/forge");
                let entries = fs::read_dir(base).ok()?;
                let found = entries
                    .flatten()
                    .filter_map(|e| e.file_name().to_str().map(str::to_string))
                    .collect::<Vec<_>>();
                let hit = if !mc_version.is_empty() {
                    found.iter().find(|n| n.starts_with(&format!("{mc_version}-"))).cloned()
                } else {
                    found.first().cloned()
                }?;
                Some(hit.split_once('-').map(|(_, r)| r.to_string()).unwrap_or(hit))
            }),
        _ => None,
    }
}

fn detect_jar_from_scripts(dir: &Path) -> Option<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "sh" | "bat" | "cmd") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let lower = text.to_ascii_lowercase();
        let mut search_from = 0usize;
        while let Some(pos) = lower[search_from..].find("-jar") {
            let abs = search_from + pos + 4;
            let rest = text[abs..].trim_start();
            let token = rest
                .split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ';' || c == '&')
                .next()
                .unwrap_or("")
                .trim_matches(|c| c == '"' || c == '\'');
            if token.ends_with(".jar")
                && let Some(name) = Path::new(token).file_name().and_then(|n| n.to_str())
                && dir.join(name).is_file()
            {
                return Some(name.to_string());
            }
            search_from = abs;
        }
    }
    None
}

#[derive(Debug, Clone)]
struct DetectedJar {
    name: String,
    loader: String,
    mc_version: String,
    loader_version: String,
    score: i32,
}

fn classify_external_jar(dir: &Path, name: &str) -> DetectedJar {
    let lower = name.to_ascii_lowercase();
    let path = dir.join(name);
    let name_versions = extract_mc_versions(&lower);
    let mut mc_version = name_versions.first().cloned().unwrap_or_default();
    let mut loader = String::new();
    let mut loader_version = String::new();

    if lower.contains("neoforge") {
        loader = "neoforge".to_string();
        if let Some(rest) = lower.split("neoforge-").nth(1) {
            loader_version = rest.trim_end_matches(".jar").to_string();
            if mc_version.is_empty() {
                mc_version = neoforge_mc_from_version(&loader_version);
            }
        }
    } else if lower.contains("forge") {
        loader = "forge".to_string();
        if let Some(first) = name_versions.first()
            && let Some(pos) = lower.find(first)
        {
            let rest = &lower[pos + first.len()..];
            if let Some(v) = rest.strip_prefix('-') {
                loader_version = v.trim_end_matches(".jar").to_string();
            }
        }
    } else if lower.contains("fabric") {
        loader = "fabric".to_string();
        if let Some(pos) = lower.find("-loader.") {
            let rest = &lower[pos + 8..];
            loader_version = rest
                .split("-launcher")
                .next()
                .unwrap_or(rest)
                .trim_end_matches(".jar")
                .to_string();
        }
    } else if lower.contains("quilt") {
        loader = "quilt".to_string();
    } else if lower.contains("paper")
        || lower.contains("purpur")
        || lower.contains("spigot")
        || lower.contains("folia")
        || lower.contains("pufferfish")
        || lower.contains("craftbukkit")
    {
        loader = "paper".to_string();
        if let Some(first) = name_versions.first()
            && let Some(pos) = lower.find(first)
        {
            let rest = &lower[pos + first.len()..];
            if let Some(v) = rest.strip_prefix('-') {
                loader_version = v.trim_end_matches(".jar").to_string();
            }
        }
    }

    if let Ok(file) = fs::File::open(&path)
        && let Ok(mut zip) = zip::ZipArchive::new(file)
    {
        let mut manifest = String::new();
        if let Ok(mut entry) = zip.by_name("META-INF/MANIFEST.MF") {
            let _ = entry.read_to_string(&mut manifest);
        }
        let manifest_lower = manifest.to_ascii_lowercase();
        if loader.is_empty() {
            if manifest_lower.contains("paperclip")
                || manifest_lower.contains("io.papermc")
                || manifest_lower.contains("org.bukkit")
            {
                loader = "paper".to_string();
            } else if manifest_lower.contains("fabric") {
                loader = "fabric".to_string();
            } else if manifest_lower.contains("quilt") {
                loader = "quilt".to_string();
            } else if manifest_lower.contains("neoforged") {
                loader = "neoforge".to_string();
            } else if manifest_lower.contains("minecraftforge") {
                loader = "forge".to_string();
            } else if manifest_lower.contains("net.minecraft.server.main") {
                loader = "vanilla".to_string();
            }
        }
        let mut patch_text = String::new();
        if let Ok(mut entry) = zip.by_name("patch.properties") {
            let _ = entry.read_to_string(&mut patch_text);
            if loader.is_empty() {
                loader = "paper".to_string();
            }
        }
        if mc_version.is_empty() {
            let mut extra = patch_text.clone();
            if let Ok(mut entry) = zip.by_name("version.json") {
                let mut text = String::new();
                let _ = entry.read_to_string(&mut text);
                extra.push('\n');
                extra.push_str(&text);
            }
            if let Some(v) = extract_mc_versions(&extra).into_iter().next() {
                mc_version = v;
            }
        }
        if loader.is_empty() && zip.by_name("fabric.mod.json").is_ok() {
            loader = "fabric".to_string();
        }
        if loader.is_empty() && zip.by_name("quilt.mod.json").is_ok() {
            loader = "quilt".to_string();
        }
    }
    if loader.is_empty() {
        loader = if lower.contains("minecraft_server") {
            "vanilla"
        } else {
            "custom"
        }
        .to_string();
    }
    if mc_version.is_empty()
        && loader_version.is_empty()
        && let Some(v) = detect_lib_loader_version(dir, &loader, "")
    {
        loader_version = v;
    }
    let mut score = 0;
    if loader != "custom" {
        score += 50;
    }
    if !mc_version.is_empty() {
        score += 10;
    }
    if name == "server.jar" {
        score += 25;
    }
    if !loader_version.is_empty() {
        score += 5;
    }
    if lower.starts_with("server") || lower.starts_with("paper") || lower.starts_with("fabric-server") {
        score += 8;
    }
    DetectedJar {
        name: name.to_string(),
        loader,
        mc_version,
        loader_version,
        score,
    }
}

fn inspect_external_server_dir(dir_raw: &str) -> Result<(PathBuf, ExternalServerPreview), String> {
    let raw = dir_raw.trim();
    if raw.is_empty() {
        return Err("请选择服务器目录".into());
    }
    let dir = fs::canonicalize(raw).map_err(|e| format!("无法读取服务器目录：{e}"))?;
    if !dir.is_dir() {
        return Err("选择的路径不是文件夹".into());
    }
    let folder_name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("server")
        .to_string();
    let props = read_property_map(&dir);
    let port = props
        .get("server-port")
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or(DEFAULT_PORT);
    let max_players = props
        .get("max-players")
        .and_then(|v| v.parse::<u32>().ok())
        .map(|v| v.clamp(1, 1000))
        .unwrap_or(DEFAULT_MAX_PLAYERS);
    let online_mode = props
        .get("online-mode")
        .map(|v| v.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let eula = eula_accepted(&dir);

    let mut jar_names = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".jar")
                && !lower.contains("installer")
                && !lower.contains("sources")
                && !lower.contains("javadoc")
            {
                jar_names.push(name.to_string());
            }
        }
    }
    jar_names.sort();

    let script_jar = detect_jar_from_scripts(&dir);
    let mut detected = jar_names
        .iter()
        .map(|name| classify_external_jar(&dir, name))
        .collect::<Vec<_>>();
    for item in &mut detected {
        if script_jar.as_deref() == Some(item.name.as_str()) {
            item.score += 200;
        }
    }
    detected.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.cmp(&b.name)));

    let args_info = detect_loader_args(&dir);
    let mut warnings = Vec::new();
    let (loader, mut mc_version, mut loader_version, jar, uses_args) = if let Some(info) = args_info {
        (
            info.loader,
            info.mc_version,
            info.loader_version,
            String::new(),
            true,
        )
    } else if let Some(best) = detected.first() {
        (
            best.loader.clone(),
            best.mc_version.clone(),
            best.loader_version.clone(),
            best.name.clone(),
            false,
        )
    } else {
        ("custom".to_string(), String::new(), String::new(), String::new(), false)
    };

    if mc_version.is_empty()
        && let Some(v) = detect_mc_version_from_log(&dir)
    {
        mc_version = v;
    }
    if mc_version.is_empty()
        && let Some(v) = extract_mc_versions(&folder_name).into_iter().next()
    {
        mc_version = v;
    }
    if mc_version.is_empty() {
        warnings.push("没有自动识别到 Minecraft 版本，请手动填写".to_string());
    }
    if loader_version.is_empty()
        && let Some(v) = detect_lib_loader_version(&dir, &loader, &mc_version)
    {
        loader_version = v;
    }
    if !uses_args && jar.is_empty() {
        warnings.push("目录根部没有找到可用的服务端 jar，请确认目录是否正确或换一个服务端核心".to_string());
    }
    if !dir.join("server.properties").is_file() {
        warnings.push("目录里没有 server.properties，首次启动后服务端会自动生成".to_string());
    }
    if !eula {
        warnings.push("检测到该目录尚未同意 Minecraft EULA，启动前需要勾选同意或到服务器设置里同意".to_string());
    }

    let preview = ExternalServerPreview {
        dir: dir.to_string_lossy().into_owned(),
        name: folder_name,
        mc_version,
        loader,
        loader_version,
        jar,
        port,
        max_players,
        online_mode,
        eula,
        jars: jar_names,
        uses_args,
        warnings,
    };
    Ok((dir, preview))
}

/// 扫描一个已有的外部服务器目录，返回自动识别结果（不修改目录）。
#[tauri::command]
pub fn inspect_external_server(dir: String) -> Result<ExternalServerPreview, String> {
    inspect_external_server_dir(&dir).map(|(_, preview)| preview)
}

fn validate_external_jar_name(dir: &Path, jar: &str) -> Result<String, String> {
    let jar = jar.trim();
    if jar.is_empty()
        || jar.contains('/')
        || jar.contains('\\')
        || jar.contains("..")
        || !jar.to_ascii_lowercase().ends_with(".jar")
    {
        return Err("请选择目录根部有效的服务端 jar".into());
    }
    let path = dir.join(jar);
    if !path.is_file() {
        return Err(format!("目录里找不到服务端 jar：{jar}"));
    }
    validate_jar(&path).map_err(|e| format!("服务端 jar 不可用（{jar}）：{e}"))?;
    Ok(jar.to_string())
}

/// 把一个外部已经构建好的服务器目录登记进启动器，原地管理其启停、控制台、配置、模组、备份等。
#[tauri::command]
pub fn import_external_server(
    options: ImportExternalServerOptions,
    manager: State<'_, ServerManager>,
) -> Result<ServerView, String> {
    let (dir, preview) = inspect_external_server_dir(&options.dir)?;
    let name = options
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(&preview.name)
        .to_string();
    if name.is_empty() {
        return Err("服务器名称不能为空".into());
    }
    if name.chars().count() > 48 {
        return Err("服务器名称不能超过 48 个字符".into());
    }
    let mc_version = options
        .mc_version
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&preview.mc_version)
        .to_string();
    if mc_version.is_empty() {
        return Err("请填写 Minecraft 版本".into());
    }
    let loader = normalize_server_loader(options.loader.as_deref().unwrap_or(&preview.loader))?;
    let loader_version = options
        .loader_version
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&preview.loader_version)
        .to_string();
    let jar = if matches!(loader.as_str(), "forge" | "neoforge") {
        if find_loader_args(&dir, &loader).is_ok() {
            String::new()
        } else {
            let candidate = options
                .jar
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or(&preview.jar);
            if candidate.is_empty() {
                return Err(format!(
                    "没有找到 {} 的 libraries 参数文件，也没有可用的服务端 jar，请先确认目录完整",
                    if loader == "forge" { "Forge" } else { "NeoForge" }
                ));
            }
            validate_external_jar_name(&dir, candidate)?
        }
    } else {
        let candidate = options
            .jar
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&preview.jar);
        if candidate.is_empty() {
            return Err("目录根部没有可用的服务端 jar，请在导入时选择一个 jar".into());
        }
        validate_external_jar_name(&dir, candidate)?
    };

    // 同一个外部目录避免重复登记。
    if let Ok(entries) = fs::read_dir(paths::servers_dir()) {
        for entry in entries.flatten() {
            let meta = entry.path().join("server.json");
            let Ok(text) = fs::read_to_string(meta) else {
                continue;
            };
            let Ok(existing) = serde_json::from_str::<ServerInstance>(&text) else {
                continue;
            };
            let ext = existing.external_dir.trim();
            if ext.is_empty() {
                continue;
            }
            let same = fs::canonicalize(ext)
                .map(|p| p == dir)
                .unwrap_or_else(|_| Path::new(ext) == dir.as_path());
            if same {
                return Err(format!("这个服务器目录已经在管理列表中：{}", existing.name));
            }
        }
    }

    let port = options.port.unwrap_or(preview.port);
    if port == 0 {
        return Err("端口必须在 1–65535 之间".into());
    }
    let max_players = options.max_players.unwrap_or(preview.max_players).clamp(1, 1000);
    let online_mode = options.online_mode.unwrap_or(preview.online_mode);
    let cfg = config::load();
    let min_memory = options
        .min_memory_mb
        .unwrap_or_else(|| cfg.min_memory_mb.max(1024));
    let max_memory = options
        .max_memory_mb
        .unwrap_or_else(|| cfg.max_memory_mb.clamp(2048, 16384));
    if min_memory == 0 || max_memory == 0 {
        return Err("内存设置必须大于 0 MB".into());
    }
    if min_memory > max_memory {
        return Err("最小内存不能大于最大内存".into());
    }
    let eula = options.eula.unwrap_or(preview.eula);
    if eula && !eula_accepted(&dir) {
        write_eula(&dir, true)?;
    }
    // 导入弹窗里改过的端口 / 最大玩家数 / 正版验证同步写回原目录的 server.properties。
    if dir.join("server.properties").is_file() {
        let mut updates = BTreeMap::new();
        if port != preview.port {
            updates.insert("server-port".to_string(), port.to_string());
        }
        if max_players != preview.max_players {
            updates.insert("max-players".to_string(), max_players.to_string());
        }
        if online_mode != preview.online_mode {
            updates.insert("online-mode".to_string(), online_mode.to_string());
        }
        if !updates.is_empty() {
            merge_properties(&dir, &updates)?;
        }
    }

    let mut id = format!("ext-{}-{}", slug(&name), now_millis());
    while paths::servers_dir().join(&id).exists() {
        id.push('_');
    }
    let server = ServerInstance {
        id: id.clone(),
        name,
        mc_version,
        loader,
        loader_version,
        jar,
        port,
        max_players,
        online_mode,
        java: String::new(),
        min_memory_mb: Some(min_memory),
        max_memory_mb: Some(max_memory),
        jvm_args: options.jvm_args.unwrap_or_default().trim().to_string(),
        created_at: now_secs(),
        eula,
        auto_restart: true,
        external_dir: dir.to_string_lossy().into_owned(),
    };
    save_server(&server)?;
    view_for(&manager, server)
}

/// 创建服务器并下载对应服务端。
#[tauri::command]
pub async fn create_server(
    app: tauri::AppHandle,
    options: CreateServerOptions,
    manager: State<'_, ServerManager>,
) -> Result<ServerView, String> {
    let name = options.name.trim();
    if name.is_empty() {
        return Err("服务器名称不能为空".into());
    }
    if name.chars().count() > 48 {
        return Err("服务器名称不能超过 48 个字符".into());
    }
    let mc_version = options.mc_version.trim();
    if mc_version.is_empty() {
        return Err("请填写 Minecraft 版本".into());
    }
    let loader = match options.loader.trim().to_ascii_lowercase().as_str() {
        "" | "vanilla" => "vanilla".to_string(),
        "paper" => "paper".to_string(),
        "fabric" => "fabric".to_string(),
        "forge" => "forge".to_string(),
        "neoforge" | "neo-forge" => "neoforge".to_string(),
        "quilt" => "quilt".to_string(),
        "custom" => "custom".to_string(),
        other => return Err(format!("不支持的服务端类型：{other}")),
    };
    let id = format!("{}-{}", slug(name), now_millis());
    let dir = server_dir(&id)?;
    if dir.exists() {
        return Err("服务器目录已存在，请重试".into());
    }
    fs::create_dir_all(dir.join("mods")).map_err(|e| format!("创建服务器目录失败：{e}"))?;
    fs::create_dir_all(dir.join("plugins")).map_err(|e| format!("创建服务器目录失败：{e}"))?;
    fs::create_dir_all(dir.join("logs")).map_err(|e| format!("创建服务器目录失败：{e}"))?;

    let port = options.port.unwrap_or(DEFAULT_PORT);
    if port == 0 {
        return Err("端口必须在 1–65535 之间".into());
    }
    let max_players = options
        .max_players
        .unwrap_or(DEFAULT_MAX_PLAYERS)
        .clamp(1, 1000);
    let online_mode = options.online_mode.unwrap_or(false);
    let cfg = config::load();
    let min_memory = options
        .min_memory_mb
        .unwrap_or_else(|| cfg.min_memory_mb.max(1024));
    let max_memory = options
        .max_memory_mb
        .unwrap_or_else(|| cfg.max_memory_mb.clamp(2048, 16384));
    if min_memory == 0 || max_memory == 0 {
        return Err("内存设置必须大于 0 MB".into());
    }
    if min_memory > max_memory {
        return Err("最小内存不能大于最大内存".into());
    }

    let jar_path = dir.join("server.jar");
    let mut loader_version = options.loader_version.trim().to_string();
    let loaded = match loader.as_str() {
        "vanilla" => {
            emit_progress(&app, "正在准备原版服务端", mc_version, 8);
            download_vanilla_server(mc_version, &jar_path, &app).await
        }
        "paper" => {
            emit_progress(&app, "正在查询 Paper 构建", mc_version, 8);
            download_paper_server(mc_version, &jar_path, &app)
                .await
                .map(|v| {
                    loader_version = v;
                })
        }
        "fabric" => {
            emit_progress(&app, "正在查询 Fabric 服务端", mc_version, 8);
            download_fabric_server(mc_version, &loader_version, &jar_path, &app)
                .await
                .map(|v| {
                    loader_version = v;
                })
        }
        "forge" => {
            emit_progress(&app, "正在安装 Forge 服务端", mc_version, 8);
            install_forge_server(mc_version, &loader_version, &dir, &app)
                .await
                .map(|v| loader_version = v)
        }
        "neoforge" => {
            emit_progress(&app, "正在安装 NeoForge 服务端", mc_version, 8);
            install_neoforge_server(mc_version, &loader_version, &dir, &app)
                .await
                .map(|v| loader_version = v)
        }
        "quilt" => {
            emit_progress(&app, "正在安装 Quilt 服务端", mc_version, 8);
            install_quilt_server(mc_version, &loader_version, &dir, &app)
                .await
                .map(|v| loader_version = v)
        }
        "custom" => custom_server_jar(&options.jar_path, &jar_path).map(|_| ()),
        _ => unreachable!(),
    };
    if let Err(err) = loaded {
        let _ = fs::remove_dir_all(&dir);
        return Err(err);
    }
    let server_jar = match loader.as_str() {
        "forge" | "neoforge" => String::new(),
        "quilt" => "quilt-server-launch.jar".to_string(),
        _ => "server.jar".to_string(),
    };
    if server_jar.is_empty() {
        if let Err(err) = find_loader_args(&dir, &loader) {
            let _ = fs::remove_dir_all(&dir);
            return Err(format!("加载器安装未完成：{err}"));
        }
    } else if let Err(err) = validate_jar(&dir.join(&server_jar)) {
        let _ = fs::remove_dir_all(&dir);
        return Err(format!("服务端 jar 不可用：{err}"));
    }

    let server = ServerInstance {
        id: id.clone(),
        name: name.to_string(),
        mc_version: mc_version.to_string(),
        loader,
        loader_version,
        jar: server_jar,
        port,
        max_players,
        online_mode,
        java: String::new(),
        min_memory_mb: Some(min_memory),
        max_memory_mb: Some(max_memory),
        jvm_args: options.jvm_args.trim().to_string(),
        created_at: now_secs(),
        eula: options.eula,
        auto_restart: true,
        external_dir: String::new(),
    };
    write_eula(&dir, server.eula)?;
    write_properties(&dir, &default_properties(&server))?;
    save_server(&server)?;
    emit_progress(&app, "服务器创建完成", &server.name, 100);
    view_for(&manager, server)
}

fn default_properties(server: &ServerInstance) -> String {
    let motd = server.name.replace(['\r', '\n'], " ");
    format!(
        "server-port={}\nmotd={}\nmax-players={}\nonline-mode={}\ndifficulty=easy\ngamemode=survival\npvp=true\nlevel-name=world\nallow-flight=false\nenable-command-block=false\nview-distance=10\nsimulation-distance=10\nplayer-idle-timeout=0\nwhite-list=false\nenforce-whitelist=false\nspawn-protection=16\n",
        server.port,
        motd,
        server.max_players,
        if server.online_mode { "true" } else { "false" }
    )
}

fn write_properties(dir: &Path, text: &str) -> Result<(), String> {
    fs::write(dir.join("server.properties"), text)
        .map_err(|e| format!("写入 server.properties 失败：{e}"))
}

fn write_eula(dir: &Path, accepted: bool) -> Result<(), String> {
    fs::write(
        dir.join("eula.txt"),
        format!(
            "#By changing the setting below to TRUE you are indicating your agreement to our EULA (https://aka.ms/MinecraftEULA).\neula={}\n",
            if accepted { "true" } else { "false" }
        ),
    )
    .map_err(|e| format!("写入 eula.txt 失败：{e}"))
}

/// 以 server.properties 里的实际端口为准；文件里没有时回退到元数据。
fn effective_port(server: &ServerInstance) -> u16 {
    let Ok(dir) = server_dir(&server.id) else {
        return server.port;
    };
    let Ok(text) = fs::read_to_string(dir.join("server.properties")) else {
        return server.port;
    };
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "server-port").then(|| value.trim().parse::<u16>().ok())?
        })
        .next()
        .unwrap_or(server.port)
}

fn eula_accepted(dir: &Path) -> bool {
    fs::read_to_string(dir.join("eula.txt"))
        .map(|text| {
            text.lines().any(|line| {
                let line = line.trim();
                line.eq_ignore_ascii_case("eula=true") || line.eq_ignore_ascii_case("eula = true")
            })
        })
        .unwrap_or(false)
}

fn validate_jar(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("找不到服务端 jar：{e}"))?;
    // Quilt 的 quilt-server-launch.jar 只有几百字节的引导器，不能按完整服务端大小判断。
    if !meta.is_file() || meta.len() < 256 {
        return Err("服务端 jar 为空或过小".into());
    }
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic[..2] != b"PK" {
        return Err("文件不是有效的 jar / zip".into());
    }
    Ok(())
}

fn custom_server_jar(source: &str, dest: &Path) -> Result<(), String> {
    if source.trim().is_empty() {
        return Err("请选择本地服务端 jar".into());
    }
    let source = Path::new(source);
    validate_jar(source)?;
    fs::copy(source, dest).map_err(|e| format!("复制服务端 jar 失败：{e}"))?;
    Ok(())
}

async fn get_json(client: &reqwest::Client, url: &str) -> Result<serde_json::Value, String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("请求失败 {url}：{e}"))?
        .error_for_status()
        .map_err(|e| format!("请求失败 {url}：{e}"))?;
    resp.json()
        .await
        .map_err(|e| format!("响应解析失败 {url}：{e}"))
}

async fn first_json(urls: &[String]) -> Result<serde_json::Value, String> {
    let client = http_client();
    let mut last = String::new();
    for url in urls {
        match get_json(&client, url).await {
            Ok(value) => return Ok(value),
            Err(err) => last = err,
        }
    }
    Err(last)
}

async fn download_vanilla_server(
    mc_version: &str,
    dest: &Path,
    app: &tauri::AppHandle,
) -> Result<(), String> {
    let manifest = first_json(&mirror::manifest_urls()).await?;
    let item = manifest
        .get("versions")
        .and_then(|v| v.as_array())
        .and_then(|versions| {
            versions
                .iter()
                .find(|v| v.get("id").and_then(|i| i.as_str()) == Some(mc_version))
        })
        .ok_or_else(|| format!("版本清单中未找到 Minecraft {mc_version}"))?;
    let official = item
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "版本清单缺少 JSON 地址".to_string())?;
    let version_json = first_json(&mirror::version_json_urls(mc_version, official)).await?;
    let server = version_json
        .get("downloads")
        .and_then(|d| d.get("server"))
        .ok_or_else(|| format!("Minecraft {mc_version} 没有可下载的原版服务端"))?;
    let url = server
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "服务端下载项缺少 url".to_string())?;
    let sha1 = server.get("sha1").and_then(|v| v.as_str()).unwrap_or("");
    let size = server.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
    emit_progress(app, "正在下载原版服务端", mc_version, 20);
    let client = http_client();
    download::fetch_to_file_any(
        &client,
        &mirror::server_jar_urls(mc_version, url),
        dest,
        sha1,
        size,
        config::load().file_threads(),
    )
    .await
    .map_err(|e| format!("下载原版服务端失败：{e}"))
}

async fn download_paper_server(
    mc_version: &str,
    dest: &Path,
    app: &tauri::AppHandle,
) -> Result<String, String> {
    // PaperMC 已废弃 api.papermc.io/v2（返回 410），改用 Fill v3。
    let api = format!("https://fill.papermc.io/v3/projects/paper/versions/{mc_version}/builds");
    let builds = first_json(&[api]).await?;
    let items = builds
        .as_array()
        .ok_or_else(|| "Paper 构建列表格式异常".to_string())?;
    let build = items
        .iter()
        .find(|b| {
            b.get("channel").and_then(|c| c.as_str()) == Some("STABLE")
                && b.get("downloads")
                    .and_then(|d| d.get("server:default"))
                    .and_then(|a| a.get("url"))
                    .and_then(|u| u.as_str())
                    .is_some()
        })
        .or_else(|| {
            items.iter().find(|b| {
                b.get("downloads")
                    .and_then(|d| d.get("server:default"))
                    .and_then(|a| a.get("url"))
                    .and_then(|u| u.as_str())
                    .is_some()
            })
        })
        .ok_or_else(|| format!("Paper 没有 Minecraft {mc_version} 的构建"))?;
    let number = build
        .get("id")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "Paper 构建缺少编号".to_string())?;
    let url = build
        .get("downloads")
        .and_then(|d| d.get("server:default"))
        .and_then(|a| a.get("url"))
        .and_then(|u| u.as_str())
        .ok_or_else(|| "Paper 构建缺少下载地址".to_string())?;
    emit_progress(app, "正在下载 Paper 服务端", &format!("build {number}"), 20);
    let client = http_client();
    download::fetch_to_file(&client, url, dest, "", 0, config::load().file_threads())
        .await
        .map_err(|e| format!("下载 Paper 服务端失败：{e}"))?;
    Ok(number.to_string())
}

async fn download_fabric_server(
    mc_version: &str,
    requested_loader: &str,
    dest: &Path,
    app: &tauri::AppHandle,
) -> Result<String, String> {
    let loaders_url = format!("https://meta.fabricmc.net/v2/versions/loader/{mc_version}");
    let loaders = first_json(&[loaders_url]).await?;
    let loader = if requested_loader.trim().is_empty() {
        loaders
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|l| l.get("stable").and_then(|v| v.as_bool()) == Some(true))
                    .or_else(|| items.first())
            })
            .and_then(|l| l.get("loader"))
            .and_then(|l| l.get("version"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("Fabric 没有 Minecraft {mc_version} 的加载器"))?
            .to_string()
    } else {
        requested_loader.trim().to_string()
    };
    let installers =
        first_json(&["https://meta.fabricmc.net/v2/versions/installer".to_string()]).await?;
    let installer = installers
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|i| i.get("stable").and_then(|v| v.as_bool()) == Some(true))
                .or_else(|| items.first())
        })
        .and_then(|i| i.get("version"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Fabric 安装器列表为空".to_string())?;
    let url = format!(
        "https://meta.fabricmc.net/v2/versions/loader/{mc_version}/{loader}/{installer}/server/jar"
    );
    emit_progress(
        app,
        "正在下载 Fabric 服务端",
        &format!("loader {loader}"),
        20,
    );
    let client = http_client();
    download::fetch_to_file(&client, &url, dest, "", 0, config::load().file_threads())
        .await
        .map_err(|e| format!("下载 Fabric 服务端失败：{e}"))?;
    Ok(loader)
}

/* ---------------- Forge / NeoForge / Quilt 服务端安装 ---------------- */

async fn install_forge_server(
    mc_version: &str,
    requested: &str,
    dir: &Path,
    app: &tauri::AppHandle,
) -> Result<String, String> {
    let version = if requested.trim().is_empty() {
        resolve_forge_version(mc_version).await?
    } else {
        requested.trim().to_string()
    };
    emit_progress(
        app,
        "正在下载 Forge 安装器",
        &format!("{mc_version}-{version}"),
        12,
    );
    let installer = dir.join(".forge-installer.jar");
    let url = format!(
        "https://bmclapi2.bangbang93.com/forge/download?mcversion={mc_version}&version={version}&category=installer&format=jar"
    );
    let client = http_client();
    fetch_bytes_to_file(&client, &url, &installer).await?;
    emit_progress(app, "正在准备 Forge 依赖", "BMCL 镜像", 16);
    seed_installer_libraries(&installer, dir, app).await;
    emit_progress(
        app,
        "正在安装 Forge 服务端",
        "安装器运行中，可能需要几分钟",
        22,
    );
    let java = pick_java_for(mc_version, "").await?;
    run_installer(&java, &installer, dir, &["--installServer", "."]).await?;
    let _ = fs::remove_file(&installer);
    find_loader_args(dir, "forge").map_err(|e| format!("Forge 安装后缺少启动参数：{e}"))?;
    emit_progress(
        app,
        "Forge 服务端安装完成",
        &format!("{mc_version}-{version}"),
        45,
    );
    Ok(version)
}

async fn resolve_forge_version(mc_version: &str) -> Result<String, String> {
    let promos = first_json(&[
        "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json"
            .to_string(),
    ])
    .await;
    if let Ok(value) = promos {
        for key in [
            format!("{mc_version}-recommended"),
            format!("{mc_version}-latest"),
        ] {
            if let Some(version) = value
                .get("promos")
                .and_then(|p| p.get(&key))
                .and_then(|v| v.as_str())
                .filter(|v| !v.trim().is_empty())
            {
                return Ok(version.to_string());
            }
        }
    }
    let url = format!("https://bmclapi2.bangbang93.com/forge/minecraft/{mc_version}");
    let list = first_json(&[url]).await?;
    list.as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|v| v.get("type").and_then(|t| t.as_str()) == Some("recommended"))
                .or_else(|| items.first())
        })
        .and_then(|v| v.get("version").and_then(|v| v.as_str()))
        .map(str::to_string)
        .ok_or_else(|| format!("没有找到 Forge {mc_version} 的可用版本"))
}

async fn install_neoforge_server(
    mc_version: &str,
    requested: &str,
    dir: &Path,
    app: &tauri::AppHandle,
) -> Result<String, String> {
    let version = if requested.trim().is_empty() {
        resolve_neoforge_version(mc_version).await?
    } else {
        requested.trim().to_string()
    };
    emit_progress(app, "正在下载 NeoForge 安装器", &version, 12);
    let installer = dir.join(".neoforge-installer.jar");
    let url = format!(
        "https://bmclapi2.bangbang93.com/maven/net/neoforged/neoforge/{version}/neoforge-{version}-installer.jar"
    );
    let client = http_client();
    fetch_bytes_to_file(&client, &url, &installer).await?;
    emit_progress(app, "正在准备 NeoForge 依赖", "BMCL 镜像", 16);
    seed_installer_libraries(&installer, dir, app).await;
    emit_progress(
        app,
        "正在安装 NeoForge 服务端",
        "安装器运行中，可能需要几分钟",
        22,
    );
    let java = pick_java_for(mc_version, "").await?;
    run_installer(&java, &installer, dir, &["--installServer", "."]).await?;
    let _ = fs::remove_file(&installer);
    find_loader_args(dir, "neoforge").map_err(|e| format!("NeoForge 安装后缺少启动参数：{e}"))?;
    emit_progress(app, "NeoForge 服务端安装完成", &version, 45);
    Ok(version)
}

fn neoforge_prefix(mc_version: &str) -> Option<String> {
    if mc_version == "1.20.1" {
        return Some("47.1.".to_string());
    }
    let parts: Vec<&str> = mc_version.split('.').collect();
    if parts.first() != Some(&"1") {
        return None;
    }
    let minor = parts.get(1)?;
    let patch = parts.get(2).copied().unwrap_or("0");
    Some(format!("{minor}.{patch}."))
}

async fn resolve_neoforge_version(mc_version: &str) -> Result<String, String> {
    let prefix = neoforge_prefix(mc_version)
        .ok_or_else(|| format!("NeoForge 不支持 Minecraft {mc_version}"))?;
    let url = "https://bmclapi2.bangbang93.com/maven/net/neoforged/neoforge/maven-metadata.xml";
    let xml = http_client()
        .get(url)
        .send()
        .await
        .map_err(|e| format!("查询 NeoForge 版本失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("查询 NeoForge 版本失败：{e}"))?
        .text()
        .await
        .map_err(|e| format!("解析 NeoForge 版本失败：{e}"))?;
    let versions: Vec<&str> = xml
        .split("<version>")
        .skip(1)
        .filter_map(|part| part.split("</version>").next())
        .map(str::trim)
        .filter(|v| v.starts_with(&prefix) && !v.contains('-'))
        .collect();
    versions
        .last()
        .map(|v| v.to_string())
        .ok_or_else(|| format!("没有找到 NeoForge {mc_version}（{prefix}x）的版本"))
}

async fn install_quilt_server(
    mc_version: &str,
    requested: &str,
    dir: &Path,
    app: &tauri::AppHandle,
) -> Result<String, String> {
    let loader = if requested.trim().is_empty() {
        let url = format!("https://meta.quiltmc.org/v3/versions/loader/{mc_version}");
        let list = first_json(&[url]).await?;
        list.as_array()
            .and_then(|items| items.first())
            .and_then(|v| v.pointer("/loader/version"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| format!("Quilt 没有 Minecraft {mc_version} 的加载器"))?
    } else {
        requested.trim().to_string()
    };
    let installers =
        first_json(&["https://meta.quiltmc.org/v3/versions/installer".to_string()]).await?;
    let installer_version = installers
        .as_array()
        .and_then(|items| items.first())
        .and_then(|v| v.get("version"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Quilt 安装器列表为空".to_string())?;
    emit_progress(
        app,
        "正在下载 Quilt 安装器",
        &format!("loader {loader}"),
        12,
    );
    let installer = dir.join(".quilt-installer.jar");
    let url = format!(
        "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-installer/{installer_version}/quilt-installer-{installer_version}.jar"
    );
    let client = http_client();
    fetch_bytes_to_file(&client, &url, &installer).await?;
    emit_progress(
        app,
        "正在安装 Quilt 服务端",
        "安装器运行中，可能需要几分钟",
        20,
    );
    let java = pick_java_for(mc_version, "").await?;
    let install_dir = format!("--install-dir={}", dir.to_string_lossy());
    run_installer(
        &java,
        &installer,
        dir,
        &[
            "install",
            "server",
            mc_version,
            &loader,
            &install_dir,
            "--create-scripts",
            "--download-server",
        ],
    )
    .await?;
    let _ = fs::remove_file(&installer);
    if !dir.join("quilt-server-launch.jar").is_file() {
        return Err("Quilt 安装后没有生成 quilt-server-launch.jar".into());
    }
    emit_progress(app, "Quilt 服务端安装完成", &format!("loader {loader}"), 45);
    Ok(loader)
}

async fn fetch_bytes_to_file(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
) -> Result<(), String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("下载失败 {url}：{e}"))?
        .error_for_status()
        .map_err(|e| format!("下载失败 {url}：{e}"))?;
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("下载失败 {url}：{e}"))?;
    if bytes.len() < 1024 || &bytes[..2] != b"PK" {
        return Err(format!("下载到的不是有效 jar 安装器：{url}"));
    }
    fs::write(dest, &bytes).map_err(|e| format!("写入安装器失败：{e}"))
}

async fn run_installer(
    java: &str,
    installer: &Path,
    dir: &Path,
    args: &[&str],
) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new(java);
    cmd.arg("-jar")
        .arg(installer)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = tokio::time::timeout(Duration::from_secs(600), cmd.output())
        .await
        .map_err(|_| "加载器安装超时（10 分钟），请检查网络后重试".to_string())?
        .map_err(|e| format!("启动加载器安装器失败：{e}"))?;
    if !output.status.success() {
        let tail = tail_text(&output.stdout, &output.stderr, 16);
        return Err(format!("加载器安装器退出失败（{}）：{tail}", output.status));
    }
    Ok(())
}

fn tail_text(stdout: &[u8], stderr: &[u8], lines: usize) -> String {
    let mut text = String::from_utf8_lossy(stdout).into_owned();
    if !stderr.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&String::from_utf8_lossy(stderr));
    }
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join(" | ")
}

/// 安装器运行前，用 BMCL 镜像把 install_profile 里的库预置到 libraries/。
/// NeoForge 官方 maven 在国内经常不可达；预置后安装器会直接复用本地文件。
async fn seed_installer_libraries(installer: &Path, dir: &Path, app: &tauri::AppHandle) {
    let Ok(file) = fs::File::open(installer) else {
        return;
    };
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return;
    };
    let Ok(mut entry) = zip.by_name("install_profile.json") else {
        return;
    };
    let mut text = String::new();
    if entry.read_to_string(&mut text).is_err() {
        return;
    }
    let Ok(profile) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let mut items: BTreeMap<String, (Option<String>, Option<String>)> = BTreeMap::new();
    if let Some(libs) = profile.get("libraries").and_then(|v| v.as_array()) {
        for lib in libs {
            let Some(art) = lib.pointer("/downloads/artifact") else {
                continue;
            };
            let Some(path) = art.get("path").and_then(|v| v.as_str()) else {
                continue;
            };
            let sha = art.get("sha1").and_then(|v| v.as_str()).map(str::to_string);
            let url = art.get("url").and_then(|v| v.as_str()).map(str::to_string);
            items.insert(path.to_string(), (sha, url));
        }
    }
    if let Some(processors) = profile.get("processors").and_then(|v| v.as_array()) {
        for proc in processors {
            let mut coords: Vec<&str> = Vec::new();
            if let Some(jar) = proc.get("jar").and_then(|v| v.as_str()) {
                coords.push(jar);
            }
            if let Some(cp) = proc.get("classpath").and_then(|v| v.as_array()) {
                coords.extend(cp.iter().filter_map(|v| v.as_str()));
            }
            for coord in coords {
                if let Some(path) = maven_path(coord) {
                    items.entry(path).or_insert((None, None));
                }
            }
        }
    }
    let total = items.len().max(1);
    let client = http_client();
    for (i, (path, (sha, official))) in items.iter().enumerate() {
        let Some(rel) = safe_relative(path) else {
            continue;
        };
        let dest = dir.join("libraries").join(rel);
        if dest.metadata().map(|m| m.len() > 0).unwrap_or(false) {
            continue;
        }
        if let Some(parent) = dest.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mirror = format!("https://bmclapi2.bangbang93.com/maven/{path}");
        let mut bytes = None;
        for url in std::iter::once(&mirror).chain(official.iter()) {
            let resp = client
                .get(url)
                .timeout(Duration::from_secs(30))
                .send()
                .await;
            let Ok(resp) = resp else { continue };
            let Ok(resp) = resp.error_for_status() else {
                continue;
            };
            match resp.bytes().await {
                Ok(data) if data.len() > 256 => {
                    bytes = Some(data);
                    break;
                }
                _ => {}
            }
        }
        let Some(bytes) = bytes else {
            continue;
        };
        if let Some(expected) = sha {
            use sha1::Digest;
            let mut hasher = sha1::Sha1::new();
            hasher.update(&bytes);
            let got = hex::encode(hasher.finalize());
            if !got.eq_ignore_ascii_case(expected) {
                continue;
            }
        }
        let _ = fs::write(&dest, &bytes);
        if i % 12 == 0 {
            let pct = 16 + ((i as u32 * 8) / total as u32);
            emit_progress(
                app,
                "正在准备加载器依赖",
                &format!("{}/{}", i + 1, total),
                pct as u8,
            );
        }
    }
}

fn maven_path(coord: &str) -> Option<String> {
    let parts: Vec<&str> = coord.split(':').collect();
    if parts.len() < 3 {
        return None;
    }
    let group = parts[0];
    let artifact = parts[1];
    let version = parts[2];
    let classifier = parts.get(3).copied().unwrap_or("");
    let name = if classifier.is_empty() {
        format!("{artifact}-{version}.jar")
    } else {
        format!("{artifact}-{version}-{classifier}.jar")
    };
    Some(format!(
        "{}/{artifact}/{version}/{name}",
        group.replace('.', "/")
    ))
}

fn safe_relative(path: &str) -> Option<&Path> {
    let path = Path::new(path);
    if path.is_absolute()
        || path.components().any(|c| {
            !matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
    {
        return None;
    }
    Some(path)
}

fn find_loader_args(dir: &Path, loader: &str) -> Result<PathBuf, String> {
    let file_name = if cfg!(windows) {
        "win_args.txt"
    } else {
        "unix_args.txt"
    };
    let root = dir.join("libraries");
    let mut found = Vec::new();
    collect_args_files(&root, file_name, 0, &mut found);
    let marker = if loader == "forge" {
        "minecraftforge"
    } else {
        "neoforged"
    };
    found
        .iter()
        .find(|p| p.to_string_lossy().contains(marker))
        .or_else(|| found.first())
        .cloned()
        .ok_or_else(|| format!("没有找到 {file_name}，加载器可能没有安装完整"))
}

fn collect_args_files(dir: &Path, file_name: &str, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_args_files(&path, file_name, depth + 1, out);
        } else if path.file_name().and_then(|n| n.to_str()) == Some(file_name) {
            out.push(path);
        }
    }
}

fn write_user_jvm_args(
    dir: &Path,
    min_memory: u32,
    max_memory: u32,
    jvm_args: &str,
) -> Result<(), String> {
    let mut text = format!("-Xms{min_memory}M\n-Xmx{max_memory}M\n");
    for arg in jvm_args.split_whitespace() {
        text.push_str(arg);
        text.push('\n');
    }
    fs::write(dir.join("user_jvm_args.txt"), text)
        .map_err(|e| format!("写入 user_jvm_args.txt 失败：{e}"))
}

async fn pick_java_for(mc_version: &str, custom_java: &str) -> Result<String, String> {
    let cfg = config::load();
    for custom in [custom_java, &cfg.custom_java_path] {
        if custom.trim().is_empty() {
            continue;
        }
        let path = PathBuf::from(custom);
        if java::probe_path(&path).is_some() {
            return Ok(path.to_string_lossy().into_owned());
        }
        return Err(format!("指定的 Java 不可用：{custom}"));
    }
    let required = java::required_major(mc_version).unwrap_or(21);
    let entries = java::detect_java();
    if let Some(found) = entries.iter().find(|e| e.major == required) {
        return Ok(found.path.clone());
    }
    if let Some(found) = entries.iter().find(|e| e.major >= required) {
        return Ok(found.path.clone());
    }
    java::download_jre_inner(required).await
}

async fn pick_server_java(server: &ServerInstance) -> Result<String, String> {
    pick_java_for(&server.mc_version, &server.java).await
}

fn append_log_header(path: &Path, server: &ServerInstance) -> Result<fs::File, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    rotate_log_if_needed(path);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("打开服务器日志失败：{e}"))?;
    let _ = writeln!(
        file,
        "\n===== {} {} · {} {} · {} =====",
        server.name,
        server.mc_version,
        server.loader,
        server.loader_version,
        now_secs()
    );
    let _ = file.flush();
    Ok(file)
}

/// latest.log 超过 8MB 时归档，最多保留 5 份，避免长期开服把磁盘写满。
fn rotate_log_if_needed(path: &Path) {
    const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;
    const KEEP_ARCHIVES: usize = 5;
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.len() < MAX_LOG_BYTES {
        return;
    }
    let Some(dir) = path.parent() else {
        return;
    };
    let archive = dir.join(format!("archive-{}.log", now_millis()));
    let _ = fs::rename(path, &archive);
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut archives = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("archive-") && name.ends_with(".log") {
                let modified = entry.metadata().ok()?.modified().ok()?;
                Some((modified, entry.path()))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    archives.sort_by_key(|(time, _)| *time);
    while archives.len() > KEEP_ARCHIVES {
        if let Some((_, old)) = archives.first() {
            let _ = fs::remove_file(old);
        }
        archives.remove(0);
    }
}

fn player_event(line: &str) -> Option<(bool, String)> {
    let text = line.split_once("]: ").map(|(_, rest)| rest).unwrap_or(line);
    if let Some(name) = text.strip_suffix(" joined the game") {
        return Some((true, name.trim().to_string()));
    }
    if let Some(name) = text.strip_suffix(" left the game") {
        return Some((false, name.trim().to_string()));
    }
    None
}

/// 判断一行日志是否表示服务端已经完成启动。
///
/// 不同加载器和模组会改写日志格式：原版/Fabric/Paper 常见
/// `Done (12.345s)! For help, type "help"`，部分服务端只打印
/// `Done!`，还有的把 `For help, type "help"` 单独输出。这里按
/// 内容而不是固定前缀判断，避免模组改了日志格式后一直显示“启动中”。
fn is_ready_line(line: &str) -> bool {
    let text = line.trim();
    text.contains("Done (")
        || text.contains("Done!")
        || text.contains("For help, type \"help\"")
        || text.contains("RCON running on")
}

/// 服务端是否已经在监听端口。作为日志就绪判断的兜底：
/// 某些模组会把控制台日志重定向/降级，但端口监听仍然正常。
fn server_port_open(port: u16) -> bool {
    let v4 = SocketAddr::from(([127, 0, 0, 1], port));
    if TcpStream::connect_timeout(&v4, Duration::from_millis(250)).is_ok() {
        return true;
    }
    let v6 = SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], port));
    TcpStream::connect_timeout(&v6, Duration::from_millis(250)).is_ok()
}

/// 标记服务端就绪并立即推送一次状态；多个探测源同时命中时只生效一次。
fn mark_ready(proc: &Arc<ServerProcess>, app: &tauri::AppHandle, id: &str, via: &str) {
    if !proc.alive.load(Ordering::SeqCst) || proc.ready.swap(true, Ordering::SeqCst) {
        return;
    }
    let status = status_for(Some(proc));
    let _ = app.emit(
        "server-status",
        serde_json::json!({"id": id, "status": status, "readyVia": via}),
    );
}

/// 端口探测兜底：连续 2 秒能连上服务端端口才认为就绪，避免端口刚打开
/// 就崩溃或短暂占用造成误判。
fn spawn_ready_probe(
    proc: Arc<ServerProcess>,
    app: tauri::AppHandle,
    id: String,
    port: u16,
) {
    std::thread::spawn(move || {
        let mut open_since: Option<std::time::Instant> = None;
        loop {
            if !proc.alive.load(Ordering::SeqCst) || proc.ready.load(Ordering::SeqCst) {
                break;
            }
            if server_port_open(port) {
                let since = *open_since.get_or_insert_with(std::time::Instant::now);
                if since.elapsed() >= Duration::from_secs(2) {
                    mark_ready(&proc, &app, &id, "port");
                    break;
                }
            } else {
                open_since = None;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

/// 直接跟随 `logs/latest.log` 的增量内容。stdout 被模组重定向到文件时，
/// 仍能通过日志文件里的 Done 行把状态切到“已就绪”。
fn spawn_log_watcher(
    path: PathBuf,
    start: u64,
    proc: Arc<ServerProcess>,
    app: tauri::AppHandle,
    id: String,
) {
    std::thread::spawn(move || {
        let mut offset = start;
        loop {
            if !proc.alive.load(Ordering::SeqCst) || proc.ready.load(Ordering::SeqCst) {
                break;
            }
            if let Ok(meta) = fs::metadata(&path) {
                if meta.len() < offset {
                    offset = 0;
                }
                if meta.len() > offset {
                    if let Ok(mut file) = fs::File::open(&path)
                        && file.seek(SeekFrom::Start(offset)).is_ok()
                    {
                        let mut text = String::new();
                        if file.read_to_string(&mut text).is_ok()
                            && text.lines().any(is_ready_line)
                        {
                            mark_ready(&proc, &app, &id, "log-file");
                            break;
                        }
                    }
                    offset = meta.len();
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

fn spawn_reader<R: Read + Send + 'static>(
    reader: R,
    stream: &'static str,
    id: String,
    app: tauri::AppHandle,
    log: Arc<Mutex<fs::File>>,
    ready: Arc<AtomicBool>,
    players: Arc<Mutex<BTreeSet<String>>>,
) {
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines() {
            let Ok(line) = line else { break };
            if is_ready_line(&line) {
                ready.store(true, Ordering::SeqCst);
            }
            if let Some((joined, name)) = player_event(&line)
                && !name.is_empty()
                && let Ok(mut set) = players.lock()
            {
                if joined {
                    set.insert(name);
                } else {
                    set.remove(&name);
                }
            }
            if let Ok(mut file) = log.lock() {
                let _ = writeln!(file, "{line}");
                let _ = file.flush();
            }
            let _ = app.emit(
                "server-log",
                serde_json::json!({"id": id, "stream": stream, "line": line}),
            );
        }
    });
}

fn spawn_monitor(
    manager: Arc<Mutex<HashMap<String, Arc<ServerProcess>>>>,
    id: String,
    proc: Arc<ServerProcess>,
    app: tauri::AppHandle,
) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let exited: Option<Option<i32>> = {
                let mut child = match proc.child.lock() {
                    Ok(child) => child,
                    Err(_) => break,
                };
                match child.try_wait() {
                    Ok(Some(status)) => Some(status.code()),
                    Ok(None) => None,
                    Err(_) => Some(None),
                }
            };
            let Some(code) = exited else { continue };
            let intentional = proc.stopping.load(Ordering::SeqCst);
            let was_ready = proc.ready.load(Ordering::SeqCst);
            proc.alive.store(false, Ordering::SeqCst);
            crate::server_music::on_server_stopped(&id);
            if let Ok(mut stdin) = proc.stdin.lock() {
                stdin.take();
            }
            if let Ok(mut map) = manager.lock()
                && map.get(&id).map(|p| Arc::ptr_eq(p, &proc)).unwrap_or(false)
            {
                map.remove(&id);
            }
            if let Ok(mut set) = proc.players.lock() {
                set.clear();
            }
            let status = ServerStatus {
                running: false,
                ready: false,
                pid: None,
                started_at: proc.started_at.clone(),
                players: Vec::new(),
                player_count: 0,
                log_path: proc.log_path.to_string_lossy().into_owned(),
            };
            let auto_restart = load_server(&id).map(|s| s.auto_restart).unwrap_or(false);
            if !intentional && auto_restart && code != Some(0) {
                let next_attempt = if was_ready {
                    1
                } else {
                    proc.restart_attempt.saturating_add(1)
                };
                if next_attempt <= 3 {
                    let _ = app.emit(
                        "server-status",
                        serde_json::json!({
                            "id": id,
                            "status": status.clone(),
                            "exitCode": code,
                            "restarting": true,
                            "attempt": next_attempt,
                        }),
                    );
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    let result =
                        start_server_inner(app.clone(), id.clone(), manager.clone(), next_attempt)
                            .await;
                    if let Err(err) = result {
                        let _ = app.emit(
                            "server-status",
                            serde_json::json!({
                                "id": id,
                                "status": status.clone(),
                                "exitCode": code,
                                "autoRestartFailed": true,
                                "message": format!("自动重启失败：{err}"),
                            }),
                        );
                    }
                    break;
                }
                let _ = app.emit(
                    "server-status",
                    serde_json::json!({
                        "id": id,
                        "status": status,
                        "exitCode": code,
                        "autoRestartFailed": true,
                        "message": "服务器连续崩溃 3 次，已停止自动重启。请查看日志排查。",
                    }),
                );
                break;
            }
            let _ = app.emit(
                "server-status",
                serde_json::json!({"id": id, "status": status, "exitCode": code}),
            );
            break;
        }
    });
}

/// 启动服务器。
#[tauri::command]
pub async fn start_server(
    app: tauri::AppHandle,
    id: String,
    manager: State<'_, ServerManager>,
) -> Result<ServerStatus, String> {
    start_server_inner(app, id, manager.inner.clone(), 0).await
}

async fn start_server_inner(
    app: tauri::AppHandle,
    id: String,
    manager: Arc<Mutex<HashMap<String, Arc<ServerProcess>>>>,
    restart_attempt: u32,
) -> Result<ServerStatus, String> {
    let server = load_server(&id)?;
    let dir = server_dir(&id)?;
    if !dir.is_dir() {
        return Err(format!("服务器目录不存在：{}", dir.display()));
    }
    if managed_map(&manager, &id)?.is_some_and(|p| p.alive.load(Ordering::SeqCst)) {
        return Ok(status_for(managed_map(&manager, &id)?.as_ref()));
    }
    // 全服音乐：在服务端进程读取 server.properties 之前，准备好资源包并写入资源包地址。
    crate::server_music::prepare_for_start(&id, &dir)?;
    if !server.eula || !eula_accepted(&dir) {
        return Err("请先在服务器设置里同意 Minecraft EULA".into());
    }
    let port = effective_port(&server);
    if TcpListener::bind(("0.0.0.0", port)).is_err() {
        return Err(format!(
            "端口 {port} 已被占用，请先在“服务器设置”里换一个端口，或关掉占用它的程序"
        ));
    }
    let args_file = if matches!(server.loader.as_str(), "forge" | "neoforge") {
        find_loader_args(&dir, &server.loader).ok()
    } else {
        None
    };
    // Forge / NeoForge 优先使用 libraries 参数文件；老版本或外部整合目录没有参数文件时退回直接启动 jar。
    let jar = if args_file.is_some() {
        None
    } else {
        let jar = dir.join(if server.jar.is_empty() {
            "server.jar"
        } else {
            &server.jar
        });
        validate_jar(&jar)?;
        Some(jar)
    };

    let cfg = config::load();
    let min = server.min_memory_mb.unwrap_or(cfg.min_memory_mb).max(512);
    let max = server.max_memory_mb.unwrap_or(cfg.max_memory_mb).max(min);
    let java_path = pick_server_java(&server).await?;

    let log_path = dir.join("logs").join("latest.log");
    let log_file = append_log_header(&log_path, &server)?;
    let log_start = fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
    let log = Arc::new(Mutex::new(log_file));

    let mut cmd = Command::new(&java_path);
    if let Some(args_file) = args_file {
        write_user_jvm_args(&dir, min, max, &server.jvm_args)?;
        let rel = args_file.strip_prefix(&dir).unwrap_or(&args_file);
        cmd.arg("@user_jvm_args.txt")
            .arg(format!("@{}", rel.to_string_lossy()))
            .arg("nogui");
    } else {
        cmd.arg(format!("-Xms{min}M")).arg(format!("-Xmx{max}M"));
        for arg in server.jvm_args.split_whitespace() {
            cmd.arg(arg);
        }
        cmd.arg("-jar")
            .arg(jar.as_ref().ok_or("服务端 jar 路径缺失")?)
            .arg("nogui");
    }
    cmd.current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动服务器进程失败：{e}"))?;
    let pid = child.id();
    let stdout = child.stdout.take().ok_or("无法获取服务器标准输出")?;
    let stderr = child.stderr.take().ok_or("无法获取服务器错误输出")?;
    let stdin = child.stdin.take();

    let started_at = now_secs();
    let ready = Arc::new(AtomicBool::new(false));
    let players = Arc::new(Mutex::new(BTreeSet::new()));
    let alive = Arc::new(AtomicBool::new(true));
    let stopping = Arc::new(AtomicBool::new(false));
    let proc = Arc::new(ServerProcess {
        child: Arc::new(Mutex::new(child)),
        stdin: Arc::new(Mutex::new(stdin)),
        pid,
        started_at: started_at.clone(),
        ready: ready.clone(),
        players: players.clone(),
        alive: alive.clone(),
        stopping,
        restart_attempt,
        log_path: log_path.clone(),
    });
    manager
        .lock()
        .map_err(|_| "服务器状态锁损坏".to_string())?
        .insert(id.clone(), proc.clone());

    spawn_reader(
        stdout,
        "stdout",
        id.clone(),
        app.clone(),
        log.clone(),
        ready.clone(),
        players.clone(),
    );
    spawn_reader(
        stderr,
        "stderr",
        id.clone(),
        app.clone(),
        log,
        ready,
        players,
    );
    spawn_monitor(manager.clone(), id.clone(), proc.clone(), app.clone());
    spawn_ready_probe(proc.clone(), app.clone(), id.clone(), port);
    spawn_log_watcher(
        log_path.clone(),
        log_start,
        proc.clone(),
        app.clone(),
        id.clone(),
    );

    let status = status_for(Some(&proc));
    let _ = app.emit(
        "server-status",
        serde_json::json!({"id": id, "status": status}),
    );
    Ok(status)
}

/// 停止服务器：先发 stop，10 秒未退出则强制结束。
#[tauri::command]
pub async fn stop_server(id: String, manager: State<'_, ServerManager>) -> Result<(), String> {
    let Some(proc) = managed(&manager, &id)? else {
        return Ok(());
    };
    if !proc.alive.load(Ordering::SeqCst) {
        return Ok(());
    }
    crate::server_music::on_server_stopped(&id);
    proc.stopping.store(true, Ordering::SeqCst);
    if let Ok(mut stdin) = proc.stdin.lock()
        && let Some(stdin) = stdin.as_mut()
    {
        let _ = stdin.write_all(b"stop\n");
        let _ = stdin.flush();
    }
    let deadline = std::time::Instant::now() + STOP_WAIT;
    while std::time::Instant::now() < deadline {
        if !proc.alive.load(Ordering::SeqCst) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    if proc.alive.load(Ordering::SeqCst) {
        if let Ok(mut child) = proc.child.lock() {
            let _ = child.kill();
        }
        proc.alive.store(false, Ordering::SeqCst);
    }
    Ok(())
}

/// 强制结束服务器。
#[tauri::command]
pub async fn kill_server(id: String, manager: State<'_, ServerManager>) -> Result<(), String> {
    let Some(proc) = managed(&manager, &id)? else {
        return Ok(());
    };
    crate::server_music::on_server_stopped(&id);
    proc.stopping.store(true, Ordering::SeqCst);
    if let Ok(mut child) = proc.child.lock() {
        let _ = child.kill();
    }
    proc.alive.store(false, Ordering::SeqCst);
    Ok(())
}

/// 向服务器控制台发送一条命令（不带换行）。
#[tauri::command]
pub fn send_server_command(
    id: String,
    command: String,
    manager: State<'_, ServerManager>,
) -> Result<(), String> {
    let Some(proc) = managed(&manager, &id)? else {
        return Err("服务器没有在运行".into());
    };
    if !proc.alive.load(Ordering::SeqCst) {
        return Err("服务器没有在运行".into());
    }
    let command = command.trim();
    if command.is_empty() {
        return Ok(());
    }
    write_server_command(&proc, command)
}

/// 供其他模块（服务器全服音乐）向运行中的服务器发送控制台命令。
pub(crate) fn send_command_for(
    manager: &ServerManager,
    id: &str,
    command: &str,
) -> Result<(), String> {
    let Some(proc) = managed(manager, id)? else {
        return Err("服务器没有在运行".into());
    };
    if !proc.alive.load(Ordering::SeqCst) {
        return Err("服务器没有在运行".into());
    }
    write_server_command(&proc, command)
}

/// 读取控制台日志尾部。只读取文件末尾，避免大日志整文件进内存。
#[tauri::command]
pub fn get_server_log(id: String, limit: Option<usize>) -> Result<Vec<String>, String> {
    let dir = server_dir(&id)?;
    let path = dir.join("logs").join("latest.log");
    let limit = limit.unwrap_or(300).clamp(1, 5000);
    let mut file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(_) => return Ok(Vec::new()),
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    // 每行按 2KB 预留，最多回读 2MB，足够覆盖 5000 行控制台输出。
    let max_bytes = (limit as u64)
        .saturating_mul(2048)
        .clamp(64 * 1024, 2 * 1024 * 1024);
    let start = len.saturating_sub(max_bytes);
    if start > 0 {
        file.seek(SeekFrom::Start(start))
            .map_err(|e| format!("读取日志失败：{e}"))?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("读取日志失败：{e}"))?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0
        && let Some(pos) = text.find('\n')
    {
        text = text[pos + 1..].to_string();
    }
    let mut lines = text
        .lines()
        .rev()
        .take(limit)
        .map(String::from)
        .collect::<Vec<_>>();
    lines.reverse();
    Ok(lines)
}

/// 清空控制台日志。
#[tauri::command]
pub fn clear_server_log(id: String) -> Result<(), String> {
    let dir = server_dir(&id)?;
    let path = dir.join("logs").join("latest.log");
    fs::write(path, "").map_err(|e| format!("清空日志失败：{e}"))
}

fn backup_dir(id: &str) -> Result<PathBuf, String> {
    // 备份保存在启动器数据目录，外部服务器被导入后不会在原目录里多出 backups/。
    let dir = server_meta_dir(id)?.join("backups");
    fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
    Ok(dir)
}

fn validate_backup_name(name: &str) -> Result<(), String> {
    if !name.starts_with("backup-")
        || !name.ends_with(".zip")
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
    {
        return Err("备份文件名不合法".into());
    }
    Ok(())
}

fn backup_excluded(name: &str) -> bool {
    matches!(
        name,
        "backups"
            | "logs"
            | "libraries"
            | "versions"
            | "cache"
            | "crash-reports"
            | "server.jar"
            | "server.json"
    )
}

fn zip_server_dir(
    zip: &mut zip::ZipWriter<fs::File>,
    root: &Path,
    dir: &Path,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取备份目录失败：{e}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if dir == root
            && (backup_excluded(&name) || name.to_ascii_lowercase().ends_with(".jar"))
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|_| "备份路径异常".to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        if meta.is_dir() {
            zip.add_directory(format!("{rel}/"), opts)
                .map_err(|e| format!("写入备份目录失败：{e}"))?;
            zip_server_dir(zip, root, &path)?;
        } else if meta.is_file() {
            zip.start_file(rel, opts)
                .map_err(|e| format!("写入备份失败：{e}"))?;
            let mut file = fs::File::open(&path).map_err(|e| format!("读取备份文件失败：{e}"))?;
            std::io::copy(&mut file, zip).map_err(|e| format!("写入备份失败：{e}"))?;
        }
    }
    Ok(())
}

fn create_server_backup_inner(id: &str) -> Result<ServerBackup, String> {
    let dir = server_dir(id)?;
    let backups = backup_dir(id)?;
    let name = format!("backup-{}.zip", now_millis());
    let path = backups.join(&name);
    let file = fs::File::create(&path).map_err(|e| format!("创建备份失败：{e}"))?;
    let mut zip = zip::ZipWriter::new(file);
    if let Err(err) = zip_server_dir(&mut zip, &dir, &dir) {
        drop(zip);
        let _ = fs::remove_file(&path);
        return Err(err);
    }
    zip.finish().map_err(|e| format!("完成备份失败：{e}"))?;
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    Ok(ServerBackup {
        name,
        size,
        created_at: now_millis() as u64,
    })
}

/// 列出服务器备份。
#[tauri::command]
pub fn list_server_backups(id: String) -> Result<Vec<ServerBackup>, String> {
    let dir = backup_dir(&id)?;
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)
        .map_err(|e| format!("读取备份目录失败：{e}"))?
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if validate_backup_name(&name).is_err() {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let created_at = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        out.push(ServerBackup {
            name,
            size: meta.len(),
            created_at,
        });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
    Ok(out)
}

/// 立即备份一次服务器（世界、模组、插件、配置；不含服务端 jar 和日志）。
#[tauri::command]
pub fn create_server_backup(id: String) -> Result<ServerBackup, String> {
    create_server_backup_inner(&id)
}

/// 删除一个服务器备份。
#[tauri::command]
pub fn delete_server_backup(id: String, name: String) -> Result<(), String> {
    validate_backup_name(&name)?;
    let path = backup_dir(&id)?.join(name);
    if !path.exists() {
        return Ok(());
    }
    fs::remove_file(path).map_err(|e| format!("删除备份失败：{e}"))
}

fn restore_skip_name(name: &str) -> bool {
    backup_excluded(name)
}

/// 从备份恢复。恢复前会自动再备份一次当前状态；运行中的服务器必须先停止。
#[tauri::command]
pub async fn restore_server_backup(
    id: String,
    name: String,
    manager: State<'_, ServerManager>,
) -> Result<ServerView, String> {
    validate_backup_name(&name)?;
    let dir = server_dir(&id)?;
    if let Some(proc) = managed(&manager, &id)?
        && proc.alive.load(Ordering::SeqCst)
    {
        return Err("请先停止服务器，再恢复备份".into());
    }
    let path = backup_dir(&id)?.join(&name);
    if !path.exists() {
        return Err("备份文件不存在".into());
    }
    // 恢复前先保存当前状态，避免误操作丢世界。
    create_server_backup_inner(&id)?;
    let file = fs::File::open(&path).map_err(|e| format!("打开备份失败：{e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("解析备份失败：{e}"))?;
    let mut names = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i)
            && let Ok(name) = entry.name()
        {
            names.push(name.to_string());
        }
    }
    // 备份里包含的顶层目录先清空，避免旧世界/旧模组残留。
    for top in [
        "world",
        "world_nether",
        "world_the_end",
        "mods",
        "plugins",
        "config",
        "defaultconfigs",
    ] {
        let prefix = format!("{top}/");
        if names.iter().any(|n| n == top || n.starts_with(&prefix)) {
            let target = dir.join(top);
            if target.exists() {
                fs::remove_dir_all(&target).map_err(|e| format!("清理旧目录 {top} 失败：{e}"))?;
            }
        }
    }
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取备份条目失败：{e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let Some(first) = rel.components().next() else {
            continue;
        };
        let first = first.as_os_str().to_string_lossy();
        if restore_skip_name(&first) {
            continue;
        }
        let target = dir.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| format!("创建目录失败：{e}"))?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
            }
            let mut out =
                fs::File::create(&target).map_err(|e| format!("写入恢复文件失败：{e}"))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("写入恢复文件失败：{e}"))?;
        }
    }
    view_for(&manager, load_server(&id)?)
}

fn validate_player_name(name: &str) -> Result<(), String> {
    let count = name.chars().count();
    if !(1..=16).contains(&count) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("玩家名只能包含字母、数字和下划线，长度 1–16".into());
    }
    Ok(())
}

fn read_json_names(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(list) = value.as_array() else {
        return Vec::new();
    };
    let mut out = list
        .iter()
        .filter_map(|item| item.get("name").and_then(|v| v.as_str()))
        .map(str::to_string)
        .collect::<Vec<_>>();
    out.sort_by_key(|name| name.to_ascii_lowercase());
    out.dedup();
    out
}

fn read_property_bool(dir: &Path, key: &str) -> bool {
    let Ok(text) = fs::read_to_string(dir.join("server.properties")) else {
        return false;
    };
    text.lines().any(|line| {
        let line = line.trim();
        line.split_once('=')
            .is_some_and(|(k, v)| k.trim() == key && v.trim().eq_ignore_ascii_case("true"))
    })
}

fn read_server_players_inner(id: &str, manager: &ServerManager) -> Result<ServerPlayers, String> {
    let dir = server_dir(id)?;
    let online = managed(manager, id)?
        .map(|p| {
            p.players
                .lock()
                .map(|set| set.iter().cloned().collect::<Vec<_>>())
                .unwrap_or_default()
        })
        .unwrap_or_default();
    Ok(ServerPlayers {
        whitelist: read_json_names(&dir.join("whitelist.json")),
        ops: read_json_names(&dir.join("ops.json")),
        banned: read_json_names(&dir.join("banned-players.json")),
        online,
        whitelist_enabled: read_property_bool(&dir, "white-list"),
    })
}

/// 读取白名单、OP、封禁与在线玩家。
#[tauri::command]
pub fn get_server_players(
    id: String,
    manager: State<'_, ServerManager>,
) -> Result<ServerPlayers, String> {
    read_server_players_inner(&id, &manager)
}

fn write_player_entries(path: &Path, list: Vec<serde_json::Value>) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&serde_json::Value::Array(list))
        .map_err(|e| format!("生成玩家配置失败：{e}"))?;
    fs::write(path, text + "\n").map_err(|e| format!("保存玩家配置失败：{e}"))
}

fn read_player_entries(path: &Path) -> Result<Vec<serde_json::Value>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path).map_err(|e| format!("读取玩家配置失败：{e}"))?;
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("玩家配置损坏：{e}"))?;
    Ok(value.as_array().cloned().unwrap_or_default())
}

fn upsert_player_entry(
    path: &Path,
    name: &str,
    uuid: &str,
    extra: serde_json::Value,
) -> Result<(), String> {
    let mut list = read_player_entries(path)?;
    list.retain(|item| {
        item.get("name")
            .and_then(|v| v.as_str())
            .map(|n| !n.eq_ignore_ascii_case(name))
            .unwrap_or(true)
    });
    let mut entry = serde_json::json!({"uuid": uuid, "name": name});
    if let (Some(obj), Some(extra)) = (entry.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            obj.insert(key.clone(), value.clone());
        }
    }
    list.push(entry);
    write_player_entries(path, list)
}

fn remove_player_entry(path: &Path, name: &str) -> Result<(), String> {
    let mut list = read_player_entries(path)?;
    list.retain(|item| {
        item.get("name")
            .and_then(|v| v.as_str())
            .map(|n| !n.eq_ignore_ascii_case(name))
            .unwrap_or(true)
    });
    write_player_entries(path, list)
}

fn offline_uuid(name: &str) -> String {
    let digest = md5::compute(format!("OfflinePlayer:{name}"));
    let mut bytes = digest.0;
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn dashed_uuid(raw: &str) -> Option<String> {
    let hex = raw.replace('-', "");
    if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

async fn mojang_uuid(name: &str) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("MCWeatherLauncher/player-manager")
        .build()
        .map_err(|e| format!("创建请求失败：{e}"))?;
    let url = format!("https://api.mojang.com/users/profiles/minecraft/{name}");
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("查询正版 UUID 失败：{e}"))?;
    if !resp.status().is_success() {
        return Err("找不到这个正版玩家名，请检查拼写；也可以启动服务器后用控制台添加".into());
    }
    let value: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("解析正版 UUID 失败：{e}"))?;
    value
        .get("id")
        .and_then(|v| v.as_str())
        .and_then(dashed_uuid)
        .ok_or_else(|| "正版 UUID 格式异常".to_string())
}

fn write_server_command(proc: &ServerProcess, command: &str) -> Result<(), String> {
    let command = command.trim();
    if command.is_empty() {
        return Ok(());
    }
    if command.contains(['\r', '\n']) {
        return Err("命令不能包含换行".into());
    }
    let mut stdin = proc.stdin.lock().map_err(|_| "控制台锁损坏".to_string())?;
    let stdin = stdin.as_mut().ok_or("服务器标准输入不可用")?;
    writeln!(stdin, "{command}").map_err(|e| format!("发送命令失败：{e}"))?;
    stdin.flush().map_err(|e| format!("发送命令失败：{e}"))
}

/// 玩家管理：白名单、OP、封禁。运行中走服务器命令，停止时直接改 JSON。
#[tauri::command]
pub async fn server_player_action(
    id: String,
    action: String,
    name: String,
    reason: Option<String>,
    manager: State<'_, ServerManager>,
) -> Result<ServerPlayers, String> {
    let name = name.trim();
    validate_player_name(name)?;
    let server = load_server(&id)?;
    let dir = server_dir(&id)?;
    if let Some(proc) = managed(&manager, &id)?
        && proc.alive.load(Ordering::SeqCst)
    {
        let command = match action.as_str() {
            "whitelist_add" => format!("whitelist add {name}"),
            "whitelist_remove" => format!("whitelist remove {name}"),
            "op" => format!("op {name}"),
            "deop" => format!("deop {name}"),
            "ban" => {
                let reason = reason.unwrap_or_default().replace(['\r', '\n'], " ");
                if reason.trim().is_empty() {
                    format!("ban {name}")
                } else {
                    format!("ban {name} {}", reason.trim())
                }
            }
            "unban" => format!("pardon {name}"),
            other => return Err(format!("不支持的玩家操作：{other}")),
        };
        write_server_command(&proc, &command)?;
        tokio::time::sleep(Duration::from_millis(250)).await;
        return read_server_players_inner(&id, &manager);
    }
    match action.as_str() {
        "whitelist_remove" => remove_player_entry(&dir.join("whitelist.json"), name)?,
        "deop" => remove_player_entry(&dir.join("ops.json"), name)?,
        "unban" => remove_player_entry(&dir.join("banned-players.json"), name)?,
        "whitelist_add" | "op" | "ban" => {
            let uuid = if server.online_mode {
                mojang_uuid(name).await?
            } else {
                offline_uuid(name)
            };
            match action.as_str() {
                "whitelist_add" => upsert_player_entry(
                    &dir.join("whitelist.json"),
                    name,
                    &uuid,
                    serde_json::json!({}),
                )?,
                "op" => upsert_player_entry(
                    &dir.join("ops.json"),
                    name,
                    &uuid,
                    serde_json::json!({"level": 4, "bypassesPlayerLimit": false}),
                )?,
                "ban" => {
                    let reason = reason.unwrap_or_default().replace(['\r', '\n'], " ");
                    let reason = if reason.trim().is_empty() {
                        "Banned by an operator".to_string()
                    } else {
                        reason.trim().to_string()
                    };
                    upsert_player_entry(
                        &dir.join("banned-players.json"),
                        name,
                        &uuid,
                        serde_json::json!({
                            "created": chrono::Local::now().format("%Y-%m-%d %H:%M:%S %z").to_string(),
                            "source": "Server",
                            "expires": "forever",
                            "reason": reason,
                        }),
                    )?;
                }
                _ => {}
            }
        }
        other => return Err(format!("不支持的玩家操作：{other}")),
    }
    read_server_players_inner(&id, &manager)
}

/// 开启/关闭白名单；会同步 server.properties，运行中同时发给服务器。
#[tauri::command]
pub fn set_server_whitelist(
    id: String,
    enabled: bool,
    manager: State<'_, ServerManager>,
) -> Result<ServerPlayers, String> {
    let dir = server_dir(&id)?;
    let mut props = BTreeMap::new();
    props.insert("white-list".to_string(), enabled.to_string());
    merge_properties(&dir, &props)?;
    if let Some(proc) = managed(&manager, &id)?
        && proc.alive.load(Ordering::SeqCst)
    {
        write_server_command(
            &proc,
            if enabled {
                "whitelist on"
            } else {
                "whitelist off"
            },
        )?;
    }
    read_server_players_inner(&id, &manager)
}

/// 读取 server.properties，按文件顺序返回键值。
#[tauri::command]
pub fn get_server_properties(id: String) -> Result<Vec<ServerProperty>, String> {
    let dir = server_dir(&id)?;
    let path = dir.join("server.properties");
    if !path.exists() {
        let server = load_server(&id)?;
        write_properties(&dir, &default_properties(&server))?;
    }
    let text = fs::read_to_string(path).map_err(|e| format!("读取 server.properties 失败：{e}"))?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            Some(ServerProperty {
                key: key.trim().to_string(),
                value: value.trim().to_string(),
            })
        })
        .collect())
}

/// 更新 server.properties：保留注释和原有顺序，替换传入键，删除 remove_keys 中的键。
pub(crate) fn patch_properties(
    dir: &Path,
    values: &BTreeMap<String, String>,
    remove_keys: &[String],
) -> Result<(), String> {
    let path = dir.join("server.properties");
    let text = fs::read_to_string(&path).unwrap_or_default();
    let mut remaining = values.clone();
    let mut lines = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
            lines.push(line.to_string());
            continue;
        }
        if let Some((key, _)) = trimmed.split_once('=') {
            let key = key.trim();
            if remove_keys.iter().any(|k| k == key) {
                continue;
            }
            if let Some(value) = remaining.remove(key) {
                lines.push(format!("{key}={value}"));
                continue;
            }
        }
        lines.push(line.to_string());
    }
    for (key, value) in remaining {
        lines.push(format!("{key}={value}"));
    }
    fs::write(&path, lines.join("\n") + "\n")
        .map_err(|e| format!("保存 server.properties 失败：{e}"))
}

fn merge_properties(dir: &Path, values: &BTreeMap<String, String>) -> Result<(), String> {
    patch_properties(dir, values, &[])
}

/// 保存 server.properties：保留注释和原有顺序，只替换传入的键，缺失的追加到末尾。
#[tauri::command]
pub fn save_server_properties(
    id: String,
    values: BTreeMap<String, String>,
    manager: State<'_, ServerManager>,
) -> Result<ServerView, String> {
    let mut server = load_server(&id)?;
    let dir = server_dir(&id)?;
    for (key, value) in &values {
        if key.trim().is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        {
            return Err(format!("server.properties 键名不合法：{key}"));
        }
        if value.contains(['\r', '\n']) {
            return Err(format!("{key} 的值不能包含换行"));
        }
    }
    merge_properties(&dir, &values)?;

    if let Some(port) = values
        .get("server-port")
        .and_then(|p| p.trim().parse::<u16>().ok())
        && port > 0
    {
        server.port = port;
    }
    if let Some(max) = values
        .get("max-players")
        .and_then(|p| p.trim().parse::<u32>().ok())
    {
        server.max_players = max.clamp(1, 1000);
    }
    if let Some(online) = values.get("online-mode") {
        server.online_mode = online.trim().eq_ignore_ascii_case("true");
    }
    save_server(&server)?;
    view_for(&manager, server)
}

/// 更新服务器基础设置（名称、端口、内存、JVM 参数、实例 Java）。
#[tauri::command]
pub fn update_server(
    id: String,
    settings: ServerSettings,
    manager: State<'_, ServerManager>,
) -> Result<ServerView, String> {
    let mut server = load_server(&id)?;
    let dir = server_dir(&id)?;
    let mut props = BTreeMap::new();
    if let Some(name) = settings.name {
        let name = name.trim();
        if name.is_empty() {
            return Err("服务器名称不能为空".into());
        }
        if name.chars().count() > 48 {
            return Err("服务器名称不能超过 48 个字符".into());
        }
        server.name = name.to_string();
    }
    if let Some(port) = settings.port {
        if port == 0 {
            return Err("端口必须在 1–65535 之间".into());
        }
        server.port = port;
        props.insert("server-port".into(), port.to_string());
    }
    if let Some(min) = settings.min_memory_mb {
        server.min_memory_mb = Some(min.max(512));
    }
    if let Some(max) = settings.max_memory_mb {
        server.max_memory_mb = Some(max.max(512));
    }
    if let (Some(min), Some(max)) = (server.min_memory_mb, server.max_memory_mb)
        && min > max
    {
        return Err("最小内存不能大于最大内存".into());
    }
    if let Some(args) = settings.jvm_args {
        server.jvm_args = args.trim().to_string();
    }
    if let Some(java) = settings.java {
        server.java = java.trim().to_string();
    }
    if let Some(auto_restart) = settings.auto_restart {
        server.auto_restart = auto_restart;
    }
    if !props.is_empty() {
        merge_properties(&dir, &props)?;
    }
    save_server(&server)?;
    view_for(&manager, server)
}

/// 同意 / 撤销 EULA（会同步写入 eula.txt）。
#[tauri::command]
pub fn set_server_eula(
    id: String,
    accepted: bool,
    manager: State<'_, ServerManager>,
) -> Result<ServerView, String> {
    let mut server = load_server(&id)?;
    let dir = server_dir(&id)?;
    write_eula(&dir, accepted)?;
    server.eula = accepted;
    save_server(&server)?;
    view_for(&manager, server)
}

/// 删除服务器目录（运行中会先停服）。
#[tauri::command]
pub async fn delete_server(id: String, manager: State<'_, ServerManager>) -> Result<(), String> {
    if let Some(proc) = managed(&manager, &id)?
        && proc.alive.load(Ordering::SeqCst)
    {
        proc.stopping.store(true, Ordering::SeqCst);
        let _ = proc.stdin.lock().map(|mut stdin| {
            if let Some(stdin) = stdin.as_mut() {
                let _ = stdin.write_all(b"stop\n");
                let _ = stdin.flush();
            }
        });
        let deadline = std::time::Instant::now() + STOP_WAIT;
        while std::time::Instant::now() < deadline && proc.alive.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if proc.alive.load(Ordering::SeqCst)
            && let Ok(mut child) = proc.child.lock()
        {
            let _ = child.kill();
        }
        proc.alive.store(false, Ordering::SeqCst);
    }
    let meta_dir = server_meta_dir(&id)?;
    let server = load_server(&id).ok();
    let is_external = server
        .as_ref()
        .is_some_and(|s| !s.external_dir.trim().is_empty());
    if is_external {
        // 外部登记目录：只移除启动器里的登记与备份元数据，绝不删除用户原服务器目录。
        if meta_dir.exists() {
            fs::remove_dir_all(&meta_dir).map_err(|e| format!("移除外部服务器登记失败：{e}"))?;
        }
    } else {
        let dir = server_dir(&id)?;
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| format!("删除服务器目录失败：{e}"))?;
        }
        if meta_dir != dir && meta_dir.exists() {
            let _ = fs::remove_dir_all(&meta_dir);
        }
    }
    if let Ok(mut map) = manager.inner.lock() {
        map.remove(&id);
    }
    Ok(())
}

fn server_files_dir(id: &str, folder: &str) -> Result<PathBuf, String> {
    if folder != "mods" && folder != "plugins" {
        return Err("只支持 mods / plugins 目录".into());
    }
    let dir = server_dir(id)?.join(folder);
    fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败：{e}"))?;
    Ok(dir)
}

fn validate_file_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return Err("文件名不合法".into());
    }
    if !name.ends_with(".jar") {
        return Err("只支持 .jar 文件".into());
    }
    Ok(())
}

/// 列出服务器 mods 或 plugins。
#[tauri::command]
pub fn list_server_files(id: String, folder: String) -> Result<Vec<ServerFile>, String> {
    let dir = server_files_dir(&id, &folder)?;
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Ok(out);
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let stored = entry.file_name().to_string_lossy().into_owned();
        let (name, enabled) = if let Some(name) = stored.strip_suffix(".jar.disabled") {
            (format!("{name}.jar"), false)
        } else if stored.ends_with(".jar") {
            (stored.clone(), true)
        } else {
            continue;
        };
        out.push(ServerFile {
            name,
            size: meta.len(),
            enabled,
            folder: folder.clone(),
        });
    }
    out.sort_by(|a, b| b.enabled.cmp(&a.enabled).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

/// 启用 / 禁用服务器模组或插件（`.jar` ↔ `.jar.disabled`）。
#[tauri::command]
pub fn set_server_file_enabled(
    id: String,
    folder: String,
    name: String,
    enabled: bool,
) -> Result<(), String> {
    validate_file_name(&name)?;
    let dir = server_files_dir(&id, &folder)?;
    let from = if enabled {
        dir.join(format!("{name}.disabled"))
    } else {
        dir.join(&name)
    };
    let to = if enabled {
        dir.join(&name)
    } else {
        dir.join(format!("{name}.disabled"))
    };
    if !from.exists() {
        if to.exists() {
            return Ok(());
        }
        return Err(format!("文件不存在：{}", from.to_string_lossy()));
    }
    if to.exists() {
        return Err("目标文件已存在".into());
    }
    fs::rename(&from, &to).map_err(|e| format!("切换文件状态失败：{e}"))
}

/// 删除服务器模组或插件。
#[tauri::command]
pub fn delete_server_file(id: String, folder: String, name: String) -> Result<(), String> {
    validate_file_name(&name)?;
    let dir = server_files_dir(&id, &folder)?;
    for path in [dir.join(&name), dir.join(format!("{name}.disabled"))] {
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("删除文件失败：{e}"))?;
        }
    }
    Ok(())
}

fn unique_dest(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = file_name.trim_end_matches(".jar");
    for i in 1..1000 {
        let candidate = dir.join(format!("{stem}-{i}.jar"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-copy.jar"))
}

/// 从本地导入一个或多个 jar 到服务器 mods / plugins。
#[tauri::command]
pub fn import_server_files(
    id: String,
    folder: String,
    paths: Vec<String>,
) -> Result<Vec<String>, String> {
    let dir = server_files_dir(&id, &folder)?;
    let mut imported = Vec::new();
    for source in paths {
        let source_path = Path::new(&source);
        if !source_path.is_file() {
            return Err(format!("文件不存在：{source}"));
        }
        let name = source_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("文件名不合法：{source}"))?
            .to_string();
        validate_file_name(&name)?;
        let dest = unique_dest(&dir, &name);
        fs::copy(source_path, &dest).map_err(|e| format!("复制 {name} 失败：{e}"))?;
        imported.push(
            dest.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(name),
        );
    }
    Ok(imported)
}

/// 在系统文件管理器中打开服务器目录。
#[tauri::command]
pub fn open_server_folder(id: String) -> Result<(), String> {
    let dir = server_dir(&id)?;
    if !dir.exists() {
        return Err("服务器目录不存在".into());
    }
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut cmd = Command::new("explorer");
        cmd.arg(&dir);
        cmd
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut cmd = Command::new("open");
        cmd.arg(&dir);
        cmd
    };
    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut cmd = Command::new("xdg-open");
        cmd.arg(&dir);
        cmd
    };
    cmd.spawn().map_err(|e| format!("打开文件夹失败：{e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_is_safe() {
        assert_eq!(slug("My Server 1"), "my-server-1");
        assert_eq!(slug("中文"), "server");
        assert_eq!(slug(""), "server");
    }

    #[test]
    fn player_events_parse() {
        assert_eq!(
            player_event("[12:00:00] [Server thread/INFO]: Steve joined the game"),
            Some((true, "Steve".to_string()))
        );
        assert_eq!(
            player_event("[12:00:00] [Server thread/INFO]: Steve left the game"),
            Some((false, "Steve".to_string()))
        );
        assert_eq!(player_event("Done (1.234s)! For help, type \"help\""), None);
    }

    #[test]
    fn ready_lines_cover_loader_and_modded_formats() {
        assert!(is_ready_line(
            "[16:23:15] [Server thread/INFO] [minecraft/DedicatedServer]: Done (16.678s)! For help, type \"help\""
        ));
        assert!(is_ready_line(
            "[16:25:06] [Server thread/INFO]: Done (24.982s)! For help, type \"help\""
        ));
        assert!(is_ready_line(
            "[12:00:00] [Server thread/INFO]: Done! For help, type \"help\""
        ));
        assert!(is_ready_line(
            "[12:00:00] [Server thread/INFO]: RCON running on 0.0.0.0:25575"
        ));
        assert!(!is_ready_line(
            "[16:25:05] [Worker-Main-1/INFO]: Preparing spawn area: 51%"
        ));
        assert!(!is_ready_line(
            "[12:00:00] [Server thread/ERROR]: Done loading 0 mods, but startup failed"
        ));
    }

    #[test]
    fn port_probe_detects_listening_socket() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(server_port_open(port));
        drop(listener);
    }

    #[test]
    fn merge_properties_preserves_comments_and_updates() {
        let dir = std::env::temp_dir().join(format!("mcw-server-test-{}", now_millis()));
        fs::create_dir_all(&dir).unwrap();
        write_properties(
            &dir,
            "# a comment\nserver-port=25565\nmotd=Hello\nmax-players=20\n",
        )
        .unwrap();
        let values = BTreeMap::from([
            ("server-port".to_string(), "25566".to_string()),
            ("motd".to_string(), "New".to_string()),
            ("pvp".to_string(), "false".to_string()),
        ]);
        merge_properties(&dir, &values).unwrap();
        let text = fs::read_to_string(dir.join("server.properties")).unwrap();
        assert!(text.contains("# a comment"));
        assert!(text.contains("server-port=25566"));
        assert!(text.contains("motd=New"));
        assert!(text.contains("pvp=false"));
        assert!(text.contains("max-players=20"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_names_reject_traversal() {
        assert!(validate_file_name("../x.jar").is_err());
        assert!(validate_file_name("a/b.jar").is_err());
        assert!(validate_file_name("a.jar").is_ok());
    }

    #[test]
    fn neoforge_version_prefix_matches_minecraft() {
        assert_eq!(neoforge_prefix("1.20.1"), Some("47.1.".to_string()));
        assert_eq!(neoforge_prefix("1.20.4"), Some("20.4.".to_string()));
        assert_eq!(neoforge_prefix("1.21.1"), Some("21.1.".to_string()));
        assert_eq!(neoforge_prefix("1.21"), Some("21.0.".to_string()));
        assert_eq!(neoforge_prefix("b1.7.3"), None);
    }

    #[test]
    fn maven_coordinates_become_paths() {
        assert_eq!(
            maven_path("net.neoforged:neoforge:21.1.268:universal").as_deref(),
            Some("net/neoforged/neoforge/21.1.268/neoforge-21.1.268-universal.jar")
        );
        assert_eq!(
            maven_path("com.google.guava:guava:20.0").as_deref(),
            Some("com/google/guava/guava/20.0/guava-20.0.jar")
        );
    }

    #[test]
    fn seed_paths_reject_traversal() {
        assert!(safe_relative("net/neoforged/x.jar").is_some());
        assert!(safe_relative("../x.jar").is_none());
        assert!(safe_relative("/etc/passwd").is_none());
    }

    #[test]
    fn loader_args_are_found_recursively() {
        let dir = std::env::temp_dir().join(format!("mcw-loader-args-{}", now_millis()));
        let args = dir.join("libraries/net/neoforged/neoforge/21.1.268");
        fs::create_dir_all(&args).unwrap();
        let name = if cfg!(windows) {
            "win_args.txt"
        } else {
            "unix_args.txt"
        };
        fs::write(args.join(name), "-cp a.jar").unwrap();
        let found = find_loader_args(&dir, "neoforge").unwrap();
        assert_eq!(found.file_name().and_then(|n| n.to_str()), Some(name));
        let _ = fs::remove_dir_all(&dir);
    }

    fn write_minimal_jar(path: &Path) {
        let file = fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("META-INF/MANIFEST.MF", zip::write::SimpleFileOptions::default())
            .unwrap();
        // 写入足够的 padding 确保文件大小超过 256 字节的 jar 校验阈值。
        let mut manifest = String::from("Manifest-Version: 1.0\r\nMain-Class: io.papermc.paperclip.Main\r\n");
        while manifest.len() < 512 {
            manifest.push_str("X-Pad: mcweather\r\n");
        }
        zip.write_all(manifest.as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn extract_mc_versions_from_names() {
        assert_eq!(extract_mc_versions("paper-1.20.1-196.jar").first().map(String::as_str), Some("1.20.1"));
        assert_eq!(extract_mc_versions("fabric-server-mc.1.21.4-loader.0.16.9.jar").first().map(String::as_str), Some("1.21.4"));
        assert_eq!(extract_mc_versions("forge-1.12.2-14.23.5.2860.jar").first().map(String::as_str), Some("1.12.2"));
        assert!(extract_mc_versions("server.jar").is_empty());
    }

    #[test]
    fn inspect_external_paper_folder() {
        let root = std::env::temp_dir().join(format!("mcw-ext-paper-{}", now_millis()));
        fs::create_dir_all(root.join("logs")).unwrap();
        write_minimal_jar(&root.join("paper-1.20.1-196.jar"));
        fs::write(
            root.join("server.properties"),
            "server-port=25570\nmax-players=30\nonline-mode=true\n",
        )
        .unwrap();
        fs::write(root.join("eula.txt"), "eula=true\n").unwrap();
        let (_, preview) = inspect_external_server_dir(root.to_str().unwrap()).unwrap();
        assert_eq!(preview.loader, "paper");
        assert_eq!(preview.jar, "paper-1.20.1-196.jar");
        assert_eq!(preview.mc_version, "1.20.1");
        assert_eq!(preview.port, 25570);
        assert_eq!(preview.max_players, 30);
        assert!(preview.online_mode);
        assert!(preview.eula);
        assert!(!preview.uses_args);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn inspect_external_forge_args_folder() {
        let root = std::env::temp_dir().join(format!("mcw-ext-forge-{}", now_millis()));
        let args_dir = root.join("libraries/net/minecraftforge/forge/1.20.1-47.4.0");
        fs::create_dir_all(&args_dir).unwrap();
        let name = if cfg!(windows) { "win_args.txt" } else { "unix_args.txt" };
        fs::write(args_dir.join(name), "-cp a.jar").unwrap();
        fs::write(root.join("server.properties"), "server-port=25577\n").unwrap();
        let (_, preview) = inspect_external_server_dir(root.to_str().unwrap()).unwrap();
        assert_eq!(preview.loader, "forge");
        assert_eq!(preview.mc_version, "1.20.1");
        assert_eq!(preview.loader_version, "47.4.0");
        assert!(preview.uses_args);
        assert!(preview.jar.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn inspect_external_prefers_script_jar() {
        let root = std::env::temp_dir().join(format!("mcw-ext-script-{}", now_millis()));
        fs::create_dir_all(&root).unwrap();
        write_minimal_jar(&root.join("old-server-1.19.4-100.jar"));
        fs::write(root.join("paper-1.20.1-196.jar"), {
            let path = root.join("tmp-paper.jar");
            write_minimal_jar(&path);
            fs::read(&path).unwrap()
        })
        .unwrap();
        let _ = fs::remove_file(root.join("tmp-paper.jar"));
        fs::write(root.join("start.sh"), "java -Xmx4G -jar paper-1.20.1-196.jar nogui\n").unwrap();
        let (_, preview) = inspect_external_server_dir(root.to_str().unwrap()).unwrap();
        assert_eq!(preview.jar, "paper-1.20.1-196.jar");
        assert_eq!(preview.mc_version, "1.20.1");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn status_default_is_stopped() {
        let status = ServerStatus::default();
        assert!(!status.running);
        assert_eq!(status.player_count, 0);
    }
    #[test]
    fn offline_uuid_matches_minecraft_algorithm() {
        assert_eq!(
            offline_uuid("Notch"),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
        assert_eq!(
            offline_uuid("TaijiSectLeader"),
            "d1a13ee6-b857-3857-9123-cfeeed9aa3a8"
        );
    }

    #[test]
    fn dashed_uuid_formats_and_rejects_bad_input() {
        assert_eq!(
            dashed_uuid("b50ad385829d3141a2167e7d7539ba7f").as_deref(),
            Some("b50ad385-829d-3141-a216-7e7d7539ba7f")
        );
        assert!(dashed_uuid("not-a-uuid").is_none());
    }

    #[test]
    fn player_json_upsert_and_remove() {
        let dir = std::env::temp_dir().join(format!("mcw-player-test-{}", now_millis()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("whitelist.json");
        upsert_player_entry(
            &path,
            "Steve",
            "5627dd98-e6be-3c21-b8a8-e92344183641",
            serde_json::json!({}),
        )
        .unwrap();
        upsert_player_entry(
            &path,
            "Steve",
            "5627dd98-e6be-3c21-b8a8-e92344183641",
            serde_json::json!({}),
        )
        .unwrap();
        assert_eq!(read_json_names(&path), vec!["Steve".to_string()]);
        remove_player_entry(&path, "steve").unwrap();
        assert!(read_json_names(&path).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_zip_skips_logs_and_server_jar() {
        let root = std::env::temp_dir().join(format!("mcw-backup-test-{}", now_millis()));
        fs::create_dir_all(root.join("world")).unwrap();
        fs::create_dir_all(root.join("mods")).unwrap();
        fs::create_dir_all(root.join("logs")).unwrap();
        fs::create_dir_all(root.join("backups")).unwrap();
        fs::write(root.join("world/level.dat"), b"level").unwrap();
        fs::write(root.join("mods/a.jar"), b"jar").unwrap();
        fs::write(root.join("logs/latest.log"), b"log").unwrap();
        fs::write(root.join("server.jar"), b"server").unwrap();
        fs::write(root.join("backups/old.zip"), b"old").unwrap();
        let zip_path = root.join("test.zip");
        let file = fs::File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip_server_dir(&mut zip, &root, &root).unwrap();
        zip.finish().unwrap();
        let file = fs::File::open(&zip_path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut names = Vec::new();
        for i in 0..archive.len() {
            names.push(archive.by_index(i).unwrap().name().unwrap().to_string());
        }
        assert!(names.iter().any(|n| n == "world/level.dat"));
        assert!(names.iter().any(|n| n == "mods/a.jar"));
        assert!(!names.iter().any(|n| n.starts_with("logs/")));
        assert!(!names.iter().any(|n| n == "server.jar"));
        assert!(!names.iter().any(|n| n.starts_with("backups/")));
        let _ = fs::remove_dir_all(&root);
    }
}
