//! 联机：内置 P2P 联机工具的内核管理与本地 HTTP API 封装。
//!
//! 联机内核使用开源项目 Terracotta | 陶瓦联机（基于 EasyTier），以**未修改的
//! 独立进程**方式运行，不静态/动态链接到本启动器。启动器只通过它公开的
//! 回环 HTTP API 创建房间、加入房间和读取状态；游戏流量走 P2P，不经过中转
//! 服务器。内核默认在首次使用时从固定版本下载，并做 SHA-256 校验。
//!
//! 协议文档：<https://github.com/BurningTNT/Terracotta/blob/master/sites/docs/http-api.md>

use std::{
    fs,
    io::{Cursor, Read, Write},
    net::{TcpStream, UdpSocket},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, State};

use crate::paths;

/// 固定联机内核版本。升级时同步修改下面的下载地址、哈希与文件名。
const CORE_VERSION: &str = "0.4.2";
/// 内核启动后等待端口文件出现的上限。
const PORT_WAIT: Duration = Duration::from_secs(15);

/// 当前平台对应的官方发行包。
struct CoreAsset {
    asset: &'static str,
    sha256: &'static str,
    binary: &'static str,
}

/// 返回当前平台的发行包信息；暂不支持的平台返回 `None`。
fn core_asset() -> Option<CoreAsset> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        return Some(CoreAsset {
            asset: "terracotta-0.4.2-linux-x86_64-pkg.tar.gz",
            sha256: "675c4fd6c74d49ed8165151ba2be5b6582e0af20fb6d912074543c2484b1e10a",
            binary: "terracotta-0.4.2-linux-x86_64",
        });
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        return Some(CoreAsset {
            asset: "terracotta-0.4.2-linux-arm64-pkg.tar.gz",
            sha256: "845285ff264ac5fbc16db1a1605ad190e7fa64196516068cc309de5a1d2bf66d",
            binary: "terracotta-0.4.2-linux-arm64",
        });
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        return Some(CoreAsset {
            asset: "terracotta-0.4.2-windows-x86_64-pkg.tar.gz",
            sha256: "07ebe139e3ca5f74576e58b1a96efe59abdfbe148d3f1a49bfdca8b6f70745f0",
            binary: "terracotta-0.4.2-windows-x86_64.exe",
        });
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        return Some(CoreAsset {
            asset: "terracotta-0.4.2-windows-arm64-pkg.tar.gz",
            sha256: "acfab0a87a02dedc6dab7c05303186c8907f56f815548b693fb3324358da7d14",
            binary: "terracotta-0.4.2-windows-arm64.exe",
        });
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        return Some(CoreAsset {
            asset: "terracotta-0.4.2-macos-x86_64-pkg.tar.gz",
            sha256: "16306157d89423ce79fa901cdb75a6386ec1a9b1bd43a5d47c2c47cf01a16b86",
            binary: "terracotta-0.4.2-macos-x86_64",
        });
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        return Some(CoreAsset {
            asset: "terracotta-0.4.2-macos-arm64-pkg.tar.gz",
            sha256: "13de7f9ce8733971b23493fabbe7e16d480f1e0d16a6265b4861f5a01bbecb60",
            binary: "terracotta-0.4.2-macos-arm64",
        });
    }
    #[allow(unreachable_code)]
    None
}

/// 后端持有的联机内核进程信息。
#[derive(Default)]
pub struct LanState {
    inner: Mutex<LanInner>,
    /// 串行化“下载 + 启动”，避免重复点按钮时拉起多个内核。
    start_lock: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct LanInner {
    child: Option<Child>,
    port: Option<u16>,
    core: Option<PathBuf>,
    /// 是否由本启动器拉起；退出时只停止自己拉起的实例。
    owned: bool,
}

/// 前端展示的内核信息。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanRuntime {
    pub running: bool,
    pub version: String,
    pub easytier_version: String,
    pub port: Option<u16>,
    pub core_path: String,
}

#[derive(Debug, Deserialize)]
struct PortFile {
    port: u16,
}

fn http_client() -> Result<reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .no_proxy()
                .user_agent("MCWeatherLauncher/0.2.0")
                .timeout(Duration::from_secs(8))
                .build()
                .map_err(|e| format!("初始化联机内核 HTTP 客户端失败：{e}"))
        })
        .clone()
}

fn download_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .user_agent("MCWeatherLauncher/0.2.0")
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| format!("初始化下载客户端失败：{e}"))
}

fn base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// 访问内核 HTTP API。所有请求都限定在 127.0.0.1，不能由前端传入任意地址。
async fn api_get(port: u16, path: &str, query: &[(&str, String)]) -> Result<Value, String> {
    let client = http_client()?;
    let mut req = client.get(format!("{}{}", base_url(port), path));
    if !query.is_empty() {
        req = req.query(query);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("连接联机内核失败：{e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取联机内核响应失败：{e}"))?;
    if !status.is_success() {
        let detail = text.trim();
        let detail = if detail.is_empty() {
            String::new()
        } else {
            format!("：{}", detail.chars().take(240).collect::<String>())
        };
        return Err(format!("联机内核返回 HTTP {status}{detail}"));
    }
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&text).map_err(|e| format!("解析联机状态失败：{e}"))
}

async fn read_meta(port: u16) -> Result<Value, String> {
    api_get(port, "/meta", &[]).await
}

async fn runtime_for(port: u16, core: Option<&Path>) -> Result<LanRuntime, String> {
    let meta = read_meta(port).await?;
    Ok(LanRuntime {
        running: true,
        version: meta
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        easytier_version: meta
            .get("easytier_version")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        port: Some(port),
        core_path: core
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
    })
}

/// 本启动器专用的 Terracotta 临时目录。
///
/// 不能和 HMCL 共用系统临时目录：否则 HMCL 的 terracotta.lock 会被我们当成
/// “可复用的内核”，导致把它的房间显示成自己的房间，甚至结束它的会话。
fn lan_tmp_dir() -> PathBuf {
    paths::lan_dir().join("tmp")
}

/// 读取本启动器专用临时目录里的锁文件端口。
///
/// 只认自己的 TMPDIR，不再读取系统 `/tmp/terracotta/terracotta.lock`，
/// 从根源上避免接管 HMCL 等外部启动器的内核。
fn lock_port() -> Option<u16> {
    let file = lan_tmp_dir().join("terracotta").join("terracotta.lock");
    let bytes = fs::read(file).ok()?;
    if bytes.len() < 2 {
        return None;
    }
    let port = u16::from_be_bytes([bytes[0], bytes[1]]);
    (port > 0).then_some(port)
}

/// 读取本次启动器上次运行时留下的端口文件。
///
/// 该文件只由本启动器拉起的内核写入，HMCL 使用自己的临时路径。启动器异常
/// 退出后可以用它重新接管遗留内核，而不是把它误判成“外部内核”。
fn port_file_port() -> Option<u16> {
    let file = paths::lan_dir().join("port.json");
    let text = fs::read_to_string(file).ok()?;
    let parsed: PortFile = serde_json::from_str(&text).ok()?;
    (parsed.port > 0).then_some(parsed.port)
}

/// 等待内核端口真正关闭，避免“停止/重启”刚发完 /panic 就复用旧端口。
async fn wait_port_closed(port: u16, timeout: Duration) {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if read_meta(port).await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// 内核二进制可能的存放位置：环境变量 → 打包资源 → 用户数据目录。
fn core_candidates(app: &AppHandle) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(path) = std::env::var("TAIWA_LAN_CORE") {
        let path = PathBuf::from(path);
        if path.is_file() {
            out.push(path);
        }
    }

    let binary = core_asset().map(|a| a.binary).unwrap_or(if cfg!(windows) {
        "terracotta.exe"
    } else {
        "terracotta"
    });
    let resource = app.path().resource_dir().ok();
    if let Some(resource) = &resource {
        for dir in [
            resource.join("resources").join("terracotta"),
            resource.join("terracotta"),
        ] {
            out.push(dir.join(binary));
            out.push(dir.join(if cfg!(windows) {
                "terracotta.exe"
            } else {
                "terracotta"
            }));
        }
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join("terracotta");
    out.push(dev.join(binary));
    out.push(dev.join(if cfg!(windows) {
        "terracotta.exe"
    } else {
        "terracotta"
    }));
    out.push(paths::lan_dir().join("core").join(binary));
    out
}

fn first_existing(paths: &[PathBuf]) -> Option<PathBuf> {
    paths.iter().find(|p| p.is_file()).cloned()
}

/// 下载并解压官方发行包，返回可执行文件路径。
async fn download_core(asset: &CoreAsset) -> Result<PathBuf, String> {
    let dir = paths::lan_dir().join("core");
    fs::create_dir_all(&dir).map_err(|e| format!("创建联机内核目录失败：{e}"))?;

    let urls = [
        format!(
            "https://gitee.com/burningtnt/Terracotta/releases/download/v{CORE_VERSION}/{}",
            asset.asset
        ),
        format!(
            "https://github.com/BurningTNT/Terracotta/releases/download/v{CORE_VERSION}/{}",
            asset.asset
        ),
    ];
    let client = download_client()?;
    let mut errors = Vec::new();

    for url in urls {
        let result = async {
            let resp = client
                .get(&url)
                .send()
                .await
                .map_err(|e| format!("下载请求失败：{e}"))?;
            if !resp.status().is_success() {
                return Err(format!("下载地址返回 HTTP {}", resp.status()));
            }
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| format!("读取安装包失败：{e}"))?;
            let digest = hex::encode(Sha256::digest(&bytes));
            if digest != asset.sha256 {
                return Err(format!(
                    "安装包校验失败（期望 {}，实际 {}）",
                    asset.sha256, digest
                ));
            }
            extract_core(&bytes, &dir, asset.binary)
        }
        .await;
        match result {
            Ok(path) => return Ok(path),
            Err(e) => errors.push(format!("{url}：{e}")),
        }
    }

    Err(format!(
        "联机内核下载失败。可以手动下载 Terracotta v{CORE_VERSION}，把可执行文件放到 {} 后重试。\n{}",
        dir.to_string_lossy(),
        errors.join("\n")
    ))
}

fn extract_core(bytes: &[u8], dir: &Path, binary: &str) -> Result<PathBuf, String> {
    let decoder = flate2::read::GzDecoder::new(Cursor::new(bytes));
    let mut archive = tar::Archive::new(decoder);
    archive
        .unpack(dir)
        .map_err(|e| format!("解压联机内核失败：{e}"))?;

    // macOS 包里还带有 .pkg 安装器，桌面端只需要可执行文件，顺手删掉省空间。
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "pkg") {
                let _ = fs::remove_file(path);
            }
        }
    }

    let path = find_file(dir, binary, 3).ok_or_else(|| format!("安装包里没有找到 {binary}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&path)
            .map_err(|e| format!("读取内核权限失败：{e}"))?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).map_err(|e| format!("设置内核执行权限失败：{e}"))?;
    }
    let _ = fs::write(dir.join("version.txt"), CORE_VERSION);
    Ok(path)
}

fn find_file(dir: &Path, name: &str, depth: u8) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
        if path.is_dir() {
            subdirs.push(path);
        }
    }
    subdirs
        .into_iter()
        .find_map(|sub| find_file(&sub, name, depth - 1))
}

/// 找到或准备内核。
async fn resolve_core(app: &AppHandle) -> Result<PathBuf, String> {
    if let Some(path) = first_existing(&core_candidates(app)) {
        return Ok(path);
    }
    let asset = core_asset().ok_or_else(|| {
        format!(
            "当前平台暂不支持自动下载联机内核。请手动下载 Terracotta v{CORE_VERSION}，把可执行文件放到 {}。",
            paths::lan_dir().join("core").to_string_lossy()
        )
    })?;
    download_core(&asset).await
}

fn wait_for_port(child: &mut Child, port_file: &Path) -> Result<u16, String> {
    let start = Instant::now();
    loop {
        if let Ok(text) = fs::read_to_string(port_file)
            && let Ok(parsed) = serde_json::from_str::<PortFile>(&text)
            && parsed.port > 0
        {
            return Ok(parsed.port);
        }

        if let Ok(Some(status)) = child.try_wait() {
            // Windows 引导进程可能在子进程写好端口后先退出，再给文件一次机会。
            if let Ok(text) = fs::read_to_string(port_file)
                && let Ok(parsed) = serde_json::from_str::<PortFile>(&text)
                && parsed.port > 0
            {
                return Ok(parsed.port);
            }
            return Err(format!("联机内核提前退出（{status}）。{}", log_tail()));
        }

        if start.elapsed() > PORT_WAIT {
            return Err(format!(
                "联机内核启动超时，没有拿到本地端口。{}",
                log_tail()
            ));
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

fn log_tail() -> String {
    let path = paths::lan_dir().join("core.log");
    let Ok(text) = fs::read_to_string(path) else {
        return String::new();
    };
    let text = text.trim();
    if text.is_empty() {
        return String::new();
    }
    let tail: String = text
        .chars()
        .rev()
        .take(1600)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    format!("\n内核日志：\n{tail}")
}

fn spawn_core(core: &Path, port_file: &Path) -> Result<Child, String> {
    let log_path = paths::lan_dir().join("core.log");
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| format!("打开联机内核日志失败：{e}"))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("复制日志句柄失败：{e}"))?;

    // 给内核一个本启动器专用的 TMPDIR，避免和 HMCL 共用 terracotta.lock。
    let tmp = lan_tmp_dir();
    let _ = fs::create_dir_all(&tmp);

    let mut cmd = Command::new(core);
    cmd.arg("--hmcl")
        .arg(port_file)
        .env("TMPDIR", &tmp)
        .env("TMP", &tmp)
        .env("TEMP", &tmp)
        .current_dir(core.parent().unwrap_or_else(|| Path::new(".")))
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 不弹黑框，避免启动器联机时闪一个控制台窗口。
        cmd.creation_flags(0x0800_0000);
    }

    cmd.spawn().map_err(|e| {
        format!(
            "启动联机内核失败：{e}\n内核路径：{}",
            core.to_string_lossy()
        )
    })
}

/// 确保内核已运行，并返回版本 / 端口信息。
#[tauri::command]
pub async fn lan_ensure_started(
    app: AppHandle,
    state: State<'_, LanState>,
) -> Result<LanRuntime, String> {
    let _guard = state.start_lock.lock().await;

    // 1. 先用本进程记录的端口；内核可能还在，但 UI 重新进入页面。
    let existing = {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        (inner.port, inner.core.clone())
    };
    if let Some(port) = existing.0
        && let Ok(runtime) = runtime_for(port, existing.1.as_deref()).await
    {
        return Ok(runtime);
    }

    // 2. 复用本启动器上次异常退出时留下的内核。
    //    port.json 只由我们拉起的内核写入；HMCL 使用自己的临时路径，不会命中。
    if let Some(port) = port_file_port()
        && let Ok(runtime) = runtime_for(port, None).await
    {
        if let Ok(mut inner) = state.inner.lock() {
            inner.port = Some(port);
            inner.owned = true;
        }
        return Ok(runtime);
    }

    // 3. 再检查本启动器专用 TMPDIR 里的锁文件（port.json 可能尚未落盘）。
    if let Some(port) = lock_port()
        && let Ok(runtime) = runtime_for(port, None).await
    {
        if let Ok(mut inner) = state.inner.lock() {
            inner.port = Some(port);
            inner.owned = true;
        }
        return Ok(runtime);
    }

    // 4. 准备内核并拉起。
    let core = resolve_core(&app).await?;
    let port_file = paths::lan_dir().join("port.json");
    let _ = fs::remove_file(&port_file);

    let mut child = spawn_core(&core, &port_file)?;
    let port = match wait_for_port(&mut child, &port_file) {
        Ok(port) => port,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };

    {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.child = Some(child);
        inner.port = Some(port);
        inner.core = Some(core.clone());
        inner.owned = true;
    }

    match runtime_for(port, Some(&core)).await {
        Ok(runtime) => Ok(runtime),
        Err(e) => {
            let mut child = {
                let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
                inner.port = None;
                inner.core = None;
                inner.owned = false;
                inner.child.take()
            };
            if let Some(child) = child.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
            Err(e)
        }
    }
}

/// 只读内核信息，不启动新进程。
#[tauri::command]
pub async fn lan_runtime(state: State<'_, LanState>) -> Result<Option<LanRuntime>, String> {
    let (port, core) = {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        (inner.port, inner.core.clone())
    };
    let Some(port) = port else {
        return Ok(None);
    };
    match runtime_for(port, core.as_deref()).await {
        Ok(runtime) => Ok(Some(runtime)),
        Err(_) => Ok(None),
    }
}

/// 读取当前房间状态（HTTP `/state`）。
#[tauri::command]
pub async fn lan_state(state: State<'_, LanState>) -> Result<Value, String> {
    let port = {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.port
    }
    .ok_or_else(|| "联机内核还没启动".to_string())?;
    api_get(port, "/state", &[]).await
}

/// 清理玩家名：去掉控制字符，限制 32 个字符。
fn clean_player(player: Option<String>) -> Option<String> {
    let player = player?;
    let cleaned: String = player
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.chars().take(32).collect())
    }
}

/// 校验并规范化邀请码，只接受 `U/XXXX-XXXX-XXXX-XXXX` 形式。
fn normalize_room_code(raw: &str) -> Result<String, String> {
    let code: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    let bytes = code.as_bytes();
    if bytes.len() != 21
        || !code.starts_with("U/")
        || bytes[6] != b'-'
        || bytes[11] != b'-'
        || bytes[16] != b'-'
    {
        return Err("邀请码格式不对，应为 U/XXXX-XXXX-XXXX-XXXX".into());
    }
    if !bytes[2..]
        .iter()
        .enumerate()
        .all(|(i, b)| matches!(i, 4 | 9 | 14) || b.is_ascii_alphanumeric())
    {
        return Err("邀请码里含有非法字符".into());
    }
    Ok(code)
}

/// 房主创建房间。调用前需要先在游戏里“对局域网开放”。
#[tauri::command]
pub async fn lan_create_room(
    state: State<'_, LanState>,
    player: Option<String>,
) -> Result<Value, String> {
    let port = {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.port
    }
    .ok_or_else(|| "联机内核还没启动".to_string())?;

    let current = api_get(port, "/state", &[]).await?;
    if current.get("state").and_then(Value::as_str) != Some("waiting") {
        return Err("当前已有联机房间或正在连接，请先结束当前房间".into());
    }

    let mut query = Vec::new();
    if let Some(player) = clean_player(player) {
        query.push(("player", player));
    }
    api_get(port, "/state/scanning", &query).await?;
    api_get(port, "/state", &[]).await
}

/// 独立服务器的联机房间记录。Terracotta 同一时间只维护一个房间，
/// 这里记录房间属于哪个服务端，重新打开服务器页时还能看到邀请码。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerRoomInfo {
    pub server_id: String,
    pub room: String,
    pub port: u16,
    pub created_at: u64,
}

fn server_room_file() -> PathBuf {
    paths::lan_dir().join("server-room.json")
}

fn save_server_room(info: &ServerRoomInfo) -> Result<(), String> {
    let dir = paths::lan_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建联机目录失败：{e}"))?;
    let text = serde_json::to_string_pretty(info).map_err(|e| e.to_string())?;
    fs::write(server_room_file(), text).map_err(|e| format!("保存服务器房间失败：{e}"))
}

fn clear_server_room() {
    let _ = fs::remove_file(server_room_file());
}

/// 给独立服务器创建联机房间。
///
/// Terracotta 的 `/state/scanning` 只监听 Minecraft 的局域网 UDP 广播，
/// 独立服务端不会自己广播。这里在开房期间持续发送一条指向服务端端口的
/// 标准 LAN 公告，让内核把该端口纳入 P2P 隧道；拿到邀请码后立即停止广播。
#[tauri::command]
pub async fn lan_create_server_room(
    state: State<'_, LanState>,
    manager: State<'_, crate::server::ServerManager>,
    server_id: String,
    player: Option<String>,
) -> Result<Value, String> {
    let (server, status) = crate::server::runtime_for_lan(&server_id, &manager)?;
    if !status.running {
        return Err("服务器还没有启动，请先启动服务器并等待就绪".into());
    }
    if !status.ready {
        return Err("服务器正在启动，请等控制台出现 Done 后再创建联机房间".into());
    }
    let game_port = server.port;
    if game_port == 0 {
        return Err("服务器端口无效，请到服务器设置里检查端口".into());
    }
    let port = {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.port
    }
    .ok_or_else(|| "联机内核还没启动，请先在联机页准备内核".to_string())?;

    let current = api_get(port, "/state", &[]).await?;
    if current.get("state").and_then(Value::as_str) != Some("waiting") {
        return Err("当前已有联机房间或正在连接，请先结束当前房间".into());
    }

    let mut query = Vec::new();
    if let Some(player) = clean_player(player) {
        query.push(("player", player));
    }
    api_get(port, "/state/scanning", &query).await?;

    let motd: String = server
        .name
        .chars()
        .map(|c| if c == '[' || c == ']' { ' ' } else { c })
        .collect();
    let payload = format!("[MOTD]{}[/MOTD][AD]{}[/AD]", motd.trim(), game_port);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let broadcaster = std::thread::spawn(move || {
        let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
            return;
        };
        let _ = socket.set_broadcast(true);
        let targets = [
            ("224.0.2.60", 4445u16),
            ("255.255.255.255", 4445u16),
            ("127.0.0.1", 4445u16),
        ];
        while !stop_thread.load(Ordering::Relaxed) {
            for (host, p) in targets {
                let _ = socket.send_to(payload.as_bytes(), (host, p));
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    });

    let deadline = Instant::now() + Duration::from_secs(30);
    let outcome = loop {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let snap = match api_get(port, "/state", &[]).await {
            Ok(v) => v,
            Err(e) => break Err(e),
        };
        match snap.get("state").and_then(Value::as_str).unwrap_or("") {
            "host-ok" => break Ok(snap),
            "exception" => {
                let detail = snap
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("内核返回异常状态");
                break Err(format!("建立服务器联机房间失败：{detail}"));
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            break Err("等待联机内核扫描服务器端口超时，请重试".into());
        }
    };

    stop.store(true, Ordering::Relaxed);
    let _ = broadcaster.join();

    match outcome {
        Ok(snap) => {
            let room = snap
                .get("room")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if room.is_empty() {
                let _ = api_get(port, "/state/ide", &[]).await;
                return Err("联机内核返回了空邀请码，请重试".into());
            }
            let info = ServerRoomInfo {
                server_id: server.id.clone(),
                room,
                port: game_port,
                created_at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            };
            save_server_room(&info)?;
            Ok(json!({
                "state": snap.get("state").cloned().unwrap_or(Value::Null),
                "room": info.room,
                "port": game_port,
                "url": if game_port == 25565 { "127.0.0.1".to_string() } else { format!("127.0.0.1:{game_port}") },
                "profiles": snap.get("profiles").cloned().unwrap_or(Value::Null),
            }))
        }
        Err(e) => {
            let _ = api_get(port, "/state/ide", &[]).await;
            Err(e)
        }
    }
}

/// 读取某个服务端当前的联机房间；内核已经回到大厅时自动清理记录。
#[tauri::command]
pub async fn lan_server_room_info(
    state: State<'_, LanState>,
    server_id: String,
) -> Result<Option<ServerRoomInfo>, String> {
    let text = match fs::read_to_string(server_room_file()) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let info: ServerRoomInfo = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => {
            clear_server_room();
            return Ok(None);
        }
    };
    if info.server_id != server_id {
        return Ok(None);
    }
    let port = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        // 启动器重启后内存里还没有端口，但内核可能仍在运行；从 port.json 找回。
        if inner.port.is_none()
            && let Some(port) = port_file_port()
        {
            inner.port = Some(port);
            inner.owned = true;
        }
        inner.port
    };
    let Some(port) = port else {
        return Ok(None);
    };
    let snap = match api_get(port, "/state", &[]).await {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let same = snap.get("state").and_then(Value::as_str) == Some("host-ok")
        && snap.get("room").and_then(Value::as_str) == Some(info.room.as_str());
    if !same {
        clear_server_room();
        return Ok(None);
    }
    Ok(Some(info))
}

/// 房客输入邀请码加入房间。
#[tauri::command]
pub async fn lan_join_room(
    state: State<'_, LanState>,
    room: String,
    player: Option<String>,
) -> Result<Value, String> {
    let port = {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        inner.port
    }
    .ok_or_else(|| "联机内核还没启动".to_string())?;

    let room = normalize_room_code(&room)?;
    let current = api_get(port, "/state", &[]).await?;
    if current.get("state").and_then(Value::as_str) != Some("waiting") {
        return Err("当前已有联机房间或正在连接，请先结束当前房间".into());
    }

    let mut query = vec![("room", room)];
    if let Some(player) = clean_player(player) {
        query.push(("player", player));
    }
    api_get(port, "/state/guesting", &query).await?;
    api_get(port, "/state", &[]).await
}

/// 返回大厅（待机），不退出内核。
#[tauri::command]
pub async fn lan_reset(state: State<'_, LanState>) -> Result<(), String> {
    let (port, owned) = {
        let inner = state.inner.lock().map_err(|e| e.to_string())?;
        (inner.port, inner.owned)
    };
    let port = port.ok_or_else(|| "联机内核还没启动".to_string())?;
    if !owned {
        return Err("当前联机内核不是本启动器拉起的，不能结束外部房间".into());
    }
    api_get(port, "/state/ide", &[]).await?;
    clear_server_room();
    Ok(())
}

/// 停止内核。仅在本启动器拉起内核时发送退出请求并清理进程。
#[tauri::command]
pub async fn lan_stop(state: State<'_, LanState>) -> Result<(), String> {
    let (port, mut child, owned) = {
        let mut inner = state.inner.lock().map_err(|e| e.to_string())?;
        let port = inner.port.take();
        let child = inner.child.take();
        let owned = inner.owned;
        inner.core = None;
        inner.owned = false;
        (port, child, owned)
    };

    if owned && let Some(port) = port {
        let _ = api_get(port, "/panic?peaceful=true", &[]).await;
        // 等端口真正关闭。否则紧接着的“重启内核”可能又复用旧内核。
        wait_port_closed(port, Duration::from_secs(3)).await;
    }
    if let Some(child) = child.as_mut() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = fs::remove_file(paths::lan_dir().join("port.json"));
    clear_server_room();
    Ok(())
}

/// 打开内核所在目录，方便下载失败时手动放置。
#[tauri::command]
pub fn lan_open_core_dir() -> Result<(), String> {
    let dir = paths::lan_dir().join("core");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(target_os = "windows")]
    let status = Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(&dir)
        .status();
    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(&dir).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = Command::new("xdg-open").arg(&dir).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err("打开目录失败".into()),
        Err(e) => Err(format!("打开目录失败：{e}")),
    }
}

/// 打开联机内核项目主页（固定地址，不接受前端传入 URL）。
#[tauri::command]
pub fn lan_open_project_page() -> Result<(), String> {
    let url = "https://github.com/BurningTNT/Terracotta";
    #[cfg(target_os = "windows")]
    let status = Command::new("cmd").args(["/C", "start", "", url]).status();
    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(url).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = Command::new("xdg-open").arg(url).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err("打开项目主页失败".into()),
        Err(e) => Err(format!("打开项目主页失败：{e}")),
    }
}

/// 应用退出时尽力停掉自己拉起的内核。
///
/// 这里用同步 TCP 写一个极简 HTTP 请求，避免在退出事件里启动异步运行时。
pub fn shutdown(state: &LanState) {
    let (port, mut child, owned) = {
        let Ok(mut inner) = state.inner.lock() else {
            return;
        };
        let port = inner.port.take();
        let child = inner.child.take();
        let owned = inner.owned;
        inner.core = None;
        inner.owned = false;
        (port, child, owned)
    };

    if owned && let Some(port) = port {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) {
            let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
            let _ = stream.write_all(
                b"GET /panic?peaceful=true HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            );
            let mut buf = [0u8; 64];
            let _ = stream.read(&mut buf);
        }
    }
    if let Some(child) = child.as_mut() {
        let _ = child.kill();
        let _ = child.wait();
    }
    // 清理端口文件，避免下次启动把已经退出的内核当成可接管实例。
    let _ = fs::remove_file(paths::lan_dir().join("port.json"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_code_is_normalized_and_validated() {
        assert_eq!(
            normalize_room_code(" u/ynze-u61d-2206-hxrg ").unwrap(),
            "U/YNZE-U61D-2206-HXRG"
        );
        assert!(normalize_room_code("U/YNZE-U61D-2206").is_err());
        assert!(normalize_room_code("X/YNZE-U61D-2206-HXRG").is_err());
        assert!(normalize_room_code("U/YNZE-U61D-2206-HXR!").is_err());
    }

    #[test]
    fn player_name_is_trimmed_and_bounded() {
        assert_eq!(
            clean_player(Some("  Steve\n".into())).as_deref(),
            Some("Steve")
        );
        assert!(clean_player(Some("  \n".into())).is_none());
        assert_eq!(
            clean_player(Some("a".repeat(50)))
                .expect("player")
                .chars()
                .count(),
            32
        );
    }

    #[test]
    fn current_platform_has_a_pinned_asset() {
        let asset = core_asset().expect("当前平台应有官方联机内核");
        assert_eq!(asset.sha256.len(), 64);
        assert!(asset.asset.contains("0.4.2"));
    }
}
