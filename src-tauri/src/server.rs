//! 独立 Minecraft 服务器：创建、启停、控制台、server.properties 与模组/插件管理。
//!
//! 服务器实例放在数据目录的 `servers/<id>/` 下，每个实例一个独立目录：
//! `server.jar`、`server.properties`、`eula.txt`、`mods/`、`plugins/`、`logs/`。
//! 运行中的进程由 `ServerManager` 持有，控制台输出同时写入 `logs/latest.log`
//! 并通过 `server-log` 事件推给前端。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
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
    /// vanilla / paper / fabric / custom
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
}

struct ServerProcess {
    child: Arc<Mutex<Child>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    pid: u32,
    started_at: String,
    ready: Arc<AtomicBool>,
    players: Arc<Mutex<BTreeSet<String>>>,
    alive: Arc<AtomicBool>,
    log_path: PathBuf,
}

/// Tauri 管理的运行中服务器表。
#[derive(Default)]
pub struct ServerManager {
    inner: Arc<Mutex<HashMap<String, Arc<ServerProcess>>>>,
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

fn validate_id(id: &str) -> Result<(), String> {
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

fn server_dir(id: &str) -> Result<PathBuf, String> {
    validate_id(id)?;
    Ok(paths::servers_dir().join(id))
}

fn load_server(id: &str) -> Result<ServerInstance, String> {
    let path = server_dir(id)?.join("server.json");
    let text = fs::read_to_string(&path).map_err(|_| "服务器实例不存在".to_string())?;
    serde_json::from_str(&text).map_err(|e| format!("服务器配置损坏：{e}"))
}

fn save_server(server: &ServerInstance) -> Result<(), String> {
    let dir = server_dir(&server.id)?;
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
    Ok(manager
        .inner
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
            download_paper_server(mc_version, &jar_path, &app).await.map(|v| {
                loader_version = v;
            })
        }
        "fabric" => {
            emit_progress(&app, "正在查询 Fabric 服务端", mc_version, 8);
            download_fabric_server(mc_version, &loader_version, &jar_path, &app).await.map(|v| {
                loader_version = v;
            })
        }
        "custom" => custom_server_jar(&options.jar_path, &jar_path).map(|_| ()),
        _ => unreachable!(),
    };
    if let Err(err) = loaded {
        let _ = fs::remove_dir_all(&dir);
        return Err(err);
    }
    if let Err(err) = validate_jar(&jar_path) {
        let _ = fs::remove_dir_all(&dir);
        return Err(format!("服务端 jar 不可用：{err}"));
    }

    let server = ServerInstance {
        id: id.clone(),
        name: name.to_string(),
        mc_version: mc_version.to_string(),
        loader,
        loader_version,
        jar: "server.jar".into(),
        port,
        max_players,
        online_mode,
        java: String::new(),
        min_memory_mb: Some(min_memory),
        max_memory_mb: Some(max_memory),
        jvm_args: options.jvm_args.trim().to_string(),
        created_at: now_secs(),
        eula: options.eula,
    };
    write_eula(&dir, server.eula)?;
    write_properties(
        &dir,
        &default_properties(&server),
    )?;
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
                line.eq_ignore_ascii_case("eula=true")
                    || line.eq_ignore_ascii_case("eula = true")
            })
        })
        .unwrap_or(false)
}

fn validate_jar(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("找不到服务端 jar：{e}"))?;
    if !meta.is_file() || meta.len() < 1024 {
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
    resp.json().await.map_err(|e| format!("响应解析失败 {url}：{e}"))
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
        .and_then(|versions| versions.iter().find(|v| v.get("id").and_then(|i| i.as_str()) == Some(mc_version)))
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
    download::fetch_to_file(
        &client,
        url,
        dest,
        "",
        0,
        config::load().file_threads(),
    )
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
    let installers = first_json(&["https://meta.fabricmc.net/v2/versions/installer".to_string()]).await?;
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
    emit_progress(app, "正在下载 Fabric 服务端", &format!("loader {loader}"), 20);
    let client = http_client();
    download::fetch_to_file(
        &client,
        &url,
        dest,
        "",
        0,
        config::load().file_threads(),
    )
    .await
    .map_err(|e| format!("下载 Fabric 服务端失败：{e}"))?;
    Ok(loader)
}

async fn pick_server_java(server: &ServerInstance) -> Result<String, String> {
    let cfg = config::load();
    for custom in [&server.java, &cfg.custom_java_path] {
        if custom.trim().is_empty() {
            continue;
        }
        let path = PathBuf::from(custom);
        if java::probe_path(&path).is_some() {
            return Ok(path.to_string_lossy().into_owned());
        }
        return Err(format!("指定的 Java 不可用：{custom}"));
    }
    let required = java::required_major(&server.mc_version).unwrap_or(21);
    let entries = java::detect_java();
    if let Some(found) = entries.iter().find(|e| e.major == required) {
        return Ok(found.path.clone());
    }
    if let Some(found) = entries.iter().find(|e| e.major >= required) {
        return Ok(found.path.clone());
    }
    java::download_jre_inner(required).await
}

fn append_log_header(path: &Path, server: &ServerInstance) -> Result<fs::File, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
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
            if line.contains("Done (") {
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
            proc.alive.store(false, Ordering::SeqCst);
            if let Ok(mut stdin) = proc.stdin.lock() {
                stdin.take();
            }
            if let Ok(mut map) = manager.lock()
                && map
                    .get(&id)
                    .map(|p| Arc::ptr_eq(p, &proc))
                    .unwrap_or(false)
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
    let server = load_server(&id)?;
    let dir = server_dir(&id)?;
    if managed(&manager, &id)?.is_some_and(|p| p.alive.load(Ordering::SeqCst)) {
        return Ok(status_for(managed(&manager, &id)?.as_ref()));
    }
    if !server.eula || !eula_accepted(&dir) {
        return Err("请先在服务器设置里同意 Minecraft EULA".into());
    }
    let port = effective_port(&server);
    if TcpListener::bind(("0.0.0.0", port)).is_err() {
        return Err(format!(
            "端口 {port} 已被占用，请先在“服务器设置”里换一个端口，或关掉占用它的程序"
        ));
    }
    let jar = dir.join(if server.jar.is_empty() {
        "server.jar"
    } else {
        &server.jar
    });
    validate_jar(&jar)?;

    let cfg = config::load();
    let min = server
        .min_memory_mb
        .unwrap_or(cfg.min_memory_mb)
        .max(512);
    let max = server
        .max_memory_mb
        .unwrap_or(cfg.max_memory_mb)
        .max(min);
    let java_path = pick_server_java(&server).await?;

    let log_path = dir.join("logs").join("latest.log");
    let log_file = append_log_header(&log_path, &server)?;
    let log = Arc::new(Mutex::new(log_file));

    let mut cmd = Command::new(&java_path);
    cmd.arg(format!("-Xms{min}M"))
        .arg(format!("-Xmx{max}M"));
    for arg in server.jvm_args.split_whitespace() {
        cmd.arg(arg);
    }
    cmd.arg("-jar").arg(&jar).arg("nogui");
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
    let proc = Arc::new(ServerProcess {
        child: Arc::new(Mutex::new(child)),
        stdin: Arc::new(Mutex::new(stdin)),
        pid,
        started_at: started_at.clone(),
        ready: ready.clone(),
        players: players.clone(),
        alive: alive.clone(),
        log_path: log_path.clone(),
    });
    manager
        .inner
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
    spawn_monitor(manager.inner.clone(), id.clone(), proc.clone(), app.clone());

    let status = status_for(Some(&proc));
    let _ = app.emit("server-status", serde_json::json!({"id": id, "status": status}));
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
    if command.contains(['\r', '\n']) {
        return Err("命令不能包含换行".into());
    }
    let mut stdin = proc.stdin.lock().map_err(|_| "控制台锁损坏".to_string())?;
    let stdin = stdin.as_mut().ok_or("服务器标准输入不可用")?;
    writeln!(stdin, "{command}").map_err(|e| format!("发送命令失败：{e}"))?;
    stdin.flush().map_err(|e| format!("发送命令失败：{e}"))
}

/// 读取控制台日志尾部。
#[tauri::command]
pub fn get_server_log(id: String, limit: Option<usize>) -> Result<Vec<String>, String> {
    let dir = server_dir(&id)?;
    let path = dir.join("logs").join("latest.log");
    let text = fs::read_to_string(path).unwrap_or_default();
    let limit = limit.unwrap_or(300).clamp(1, 5000);
    let mut lines = text.lines().rev().take(limit).map(String::from).collect::<Vec<_>>();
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

fn merge_properties(dir: &Path, values: &BTreeMap<String, String>) -> Result<(), String> {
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
        if let Some((key, _)) = trimmed.split_once('=')
            && let Some(value) = remaining.remove(key.trim())
        {
            lines.push(format!("{}={}", key.trim(), value));
            continue;
        }
        lines.push(line.to_string());
    }
    for (key, value) in remaining {
        lines.push(format!("{key}={value}"));
    }
    fs::write(&path, lines.join("\n") + "\n")
        .map_err(|e| format!("保存 server.properties 失败：{e}"))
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
    let dir = server_dir(&id)?;
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| format!("删除服务器目录失败：{e}"))?;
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
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name == "."
        || name == ".."
    {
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
    fn status_default_is_stopped() {
        let status = ServerStatus::default();
        assert!(!status.running);
        assert_eq!(status.player_count, 0);
    }
}
