//! 服务器全服音乐广播。
//!
//! Minecraft 原版协议不能直接给客户端发送任意音频，这里采用标准做法：
//! 1. 把本地 / 在线歌曲用 ffmpeg 转成 Ogg Vorbis，加入该服务器的音乐资源包；
//! 2. 启动器内置局域网 HTTP 服务提供资源包，并在开服前把 `resource-pack`、
//!    `resource-pack-sha1`、`require-resource-pack` 写入 `server.properties`；
//! 3. 播放时向服务器控制台发送 `execute as @a at @s run playsound mcweather:track_xxx ...`，
//!    所有加载了服务器资源包的玩家都会同步听到同一首音乐；
//! 4. 歌曲时长结束后后台自动播放下一首（可在界面关闭自动连播）。
//!
//! 歌单、音频缓存、资源包都保存在服务器目录的 `server-music/` 下。

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use tauri::{AppHandle, Emitter, Manager, State};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::server;

const PACK_KEYS: [&str; 4] = [
    "resource-pack",
    "resource-pack-sha1",
    "resource-pack-prompt",
    "require-resource-pack",
];

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMusicConfig {
    /// 启动器内置资源包 HTTP 服务端口；0 表示尚未分配。
    #[serde(default)]
    pub port: u16,
    /// 可选的对外访问地址，例如 `http://1.2.3.4:25600`；空表示自动使用本机局域网 IP。
    #[serde(default)]
    pub public_base: String,
    /// 是否开启 `require-resource-pack`，确保所有玩家下载音乐资源包。
    #[serde(default = "default_true")]
    pub require_pack: bool,
    /// 一首歌播完后是否自动播放下一首。
    #[serde(default = "default_true")]
    pub auto_next: bool,
}

impl Default for ServerMusicConfig {
    fn default() -> Self {
        Self {
            port: 0,
            public_base: String::new(),
            require_pack: true,
            auto_next: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMusicTrack {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    /// local / online
    pub source: String,
    #[serde(default)]
    pub platform: String,
    /// 本地文件路径或 `platform:song_id`。
    #[serde(default)]
    pub origin: String,
    pub duration_ms: u64,
    #[serde(default)]
    pub added_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredPlaylist {
    #[serde(default)]
    tracks: Vec<ServerMusicTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoadedSpec {
    sha1: String,
    url: String,
    require_pack: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMusicPlaybackView {
    pub track_id: String,
    pub playing: bool,
    pub elapsed_ms: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMusicState {
    pub tracks: Vec<ServerMusicTrack>,
    pub config: ServerMusicConfig,
    pub pack_url: String,
    pub pack_sha1: String,
    pub pack_bytes: u64,
    pub host_port: u16,
    pub lan_ip: String,
    pub ffmpeg: bool,
    pub server_running: bool,
    pub server_ready: bool,
    pub restart_required: bool,
    pub playback: Option<ServerMusicPlaybackView>,
    pub dir: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMusicAddResult {
    pub state: ServerMusicState,
    pub added: usize,
    pub failed: Vec<String>,
}

#[derive(Debug, Clone)]
struct Playback {
    token: u64,
    track_id: Option<String>,
    playing: bool,
    started_at_ms: u64,
    duration_ms: u64,
}

static PLAYBACKS: OnceLock<Mutex<HashMap<String, Playback>>> = OnceLock::new();
static HOSTS: OnceLock<Mutex<HashMap<u16, Arc<AtomicBool>>>> = OnceLock::new();
static PLAY_TOKEN: AtomicU64 = AtomicU64::new(1);
static TRACK_SEQ: AtomicU64 = AtomicU64::new(1);
static FFMPEG_OK: OnceLock<bool> = OnceLock::new();

fn playback_map() -> &'static Mutex<HashMap<String, Playback>> {
    PLAYBACKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn host_map() -> &'static Mutex<HashMap<u16, Arc<AtomicBool>>> {
    HOSTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn music_root(id: &str) -> Result<PathBuf, String> {
    Ok(server::server_dir(id)?.join("server-music"))
}

fn ensure_layout(root: &Path) -> Result<(), String> {
    fs::create_dir_all(root.join("tracks")).map_err(|e| format!("创建服务器音乐目录失败：{e}"))?;
    fs::create_dir_all(root.join("temp")).map_err(|e| format!("创建服务器音乐临时目录失败：{e}"))
}

fn playlist_path(root: &Path) -> PathBuf {
    root.join("playlist.json")
}

fn config_path(root: &Path) -> PathBuf {
    root.join("config.json")
}

fn loaded_spec_path(root: &Path) -> PathBuf {
    root.join("loaded.json")
}

fn original_pack_path(root: &Path) -> PathBuf {
    root.join("original-pack.json")
}

fn load_playlist(root: &Path) -> Result<Vec<ServerMusicTrack>, String> {
    let path = playlist_path(root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("读取全服歌单失败：{e}"))?;
    let stored: StoredPlaylist =
        serde_json::from_str(&text).map_err(|e| format!("全服歌单文件损坏：{e}"))?;
    Ok(stored.tracks)
}

fn save_playlist(root: &Path, tracks: &[ServerMusicTrack]) -> Result<(), String> {
    ensure_layout(root)?;
    let text = serde_json::to_string_pretty(&StoredPlaylist {
        tracks: tracks.to_vec(),
    })
    .map_err(|e| e.to_string())?;
    fs::write(playlist_path(root), text).map_err(|e| format!("保存全服歌单失败：{e}"))
}

fn load_config(root: &Path) -> Result<ServerMusicConfig, String> {
    let path = config_path(root);
    if !path.exists() {
        return Ok(ServerMusicConfig::default());
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("读取全服音乐设置失败：{e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("全服音乐设置文件损坏：{e}"))
}

fn save_config(root: &Path, config: &ServerMusicConfig) -> Result<(), String> {
    ensure_layout(root)?;
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    fs::write(config_path(root), text).map_err(|e| format!("保存全服音乐设置失败：{e}"))
}

fn load_loaded_spec(root: &Path) -> Option<LoadedSpec> {
    let text = fs::read_to_string(loaded_spec_path(root)).ok()?;
    serde_json::from_str(&text).ok()
}

fn next_track_id() -> String {
    let seq = TRACK_SEQ.fetch_add(1, Ordering::SeqCst);
    format!("t{}{}", now_millis(), seq)
}

fn hidden_command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn ffmpeg_available() -> bool {
    *FFMPEG_OK.get_or_init(|| {
        hidden_command("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

fn ffmpeg_missing_message() -> String {
    "未检测到 ffmpeg，无法添加服务器音乐。请先安装 ffmpeg（Linux：sudo apt install ffmpeg；Windows：winget install Gyan.FFmpeg；macOS：brew install ffmpeg）后重试。".into()
}

fn tail_text(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= max_chars {
        trimmed.to_string()
    } else {
        chars[chars.len() - max_chars..].iter().collect()
    }
}

fn transcode_audio(src: &Path, dest: &Path) -> Result<(), String> {
    if !src.is_file() {
        return Err("音频文件不存在".into());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建音频目录失败：{e}"))?;
    }
    let _ = fs::remove_file(dest);
    let output = hidden_command("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
        ])
        .arg(src)
        .args([
            "-vn",
            "-map_metadata",
            "-1",
            "-ac",
            "2",
            "-ar",
            "44100",
            "-c:a",
            "libvorbis",
            "-q:a",
            "5",
        ])
        .arg(dest)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ffmpeg_missing_message()
            } else {
                format!("执行 ffmpeg 失败：{e}")
            }
        })?;
    if !output.status.success() {
        let _ = fs::remove_file(dest);
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "音频转换失败：{}",
            tail_text(&err, 400).replace('\n', " ")
        ));
    }
    let size = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    if size < 512 {
        let _ = fs::remove_file(dest);
        return Err("转换后的音频文件为空".into());
    }
    Ok(())
}

fn probe_duration_ms(path: &Path) -> Option<u64> {
    let output = hidden_command("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let secs: f64 = String::from_utf8_lossy(&output.stdout).trim().parse().ok()?;
    if !secs.is_finite() || secs <= 0.0 {
        return None;
    }
    Some((secs * 1000.0).round() as u64)
}

fn parse_audio_name(path: &Path) -> (String, String) {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "未知歌曲".into());
    if let Some((artist, title)) = stem.split_once(" - ")
        && !artist.trim().is_empty()
        && !title.trim().is_empty()
    {
        return (title.trim().to_string(), artist.trim().to_string());
    }
    (stem, String::new())
}

fn normalize_public_base(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("对外访问地址不能包含空格".into());
    }
    if trimmed.contains('?') || trimmed.contains('#') {
        return Err("对外访问地址只需填到端口，不要带 ? 或 #".into());
    }
    let with_scheme = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else if trimmed.contains("://") {
        return Err("对外访问地址只支持 http:// 或 https://".into());
    } else {
        format!("http://{trimmed}")
    };
    let rest = with_scheme
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or("");
    if rest.is_empty() || rest.starts_with('/') {
        return Err("对外访问地址缺少域名或 IP".into());
    }
    Ok(with_scheme.trim_end_matches('/').to_string())
}

fn local_ip_string() -> String {
    let ip = UdpSocket::bind("0.0.0.0:0").ok().and_then(|sock| {
        sock.connect("8.8.8.8:80").ok()?;
        sock.local_addr().ok().map(|addr| addr.ip())
    });
    match ip {
        Some(IpAddr::V6(v6)) => format!("[{v6}]"),
        Some(v4) => v4.to_string(),
        None => "127.0.0.1".into(),
    }
}

fn effective_base(config: &ServerMusicConfig) -> String {
    let custom = config.public_base.trim().trim_end_matches('/');
    if !custom.is_empty() {
        return custom.to_string();
    }
    if config.port == 0 {
        return String::new();
    }
    format!("http://{}:{}", local_ip_string(), config.port)
}

fn pack_url(id: &str, config: &ServerMusicConfig) -> String {
    let base = effective_base(config);
    if base.is_empty() {
        String::new()
    } else {
        format!("{base}/server-music/{id}/pack.zip")
    }
}

/* ---------------- 资源包 HTTP 服务 ---------------- */

fn parse_pack_route(path: &str) -> Option<String> {
    let path = path.split('?').next().unwrap_or(path);
    let rest = path.strip_prefix("/server-music/")?;
    let (id, tail) = rest.split_once('/')?;
    if tail != "pack.zip" || server::validate_id(id).is_err() {
        return None;
    }
    Some(id.to_string())
}

fn handle_pack_http(mut stream: TcpStream) {
    let mut buf = [0u8; 2048];
    let n = stream.read(&mut buf).unwrap_or(0);
    if n == 0 {
        return;
    }
    let request = String::from_utf8_lossy(&buf[..n]);
    let first = request.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("/");
    let (status, content_type, body) = if raw_path == "/" {
        (
            "200 OK",
            "text/plain; charset=utf-8",
            b"MC Weather Launcher server music pack host".to_vec(),
        )
    } else if let Some(id) = parse_pack_route(raw_path) {
        let pack = server::server_dir(&id)
            .map(|dir| dir.join("server-music").join("pack.zip"))
            .ok()
            .and_then(|path| fs::read(path).ok());
        match pack {
            Some(bytes) => ("200 OK", "application/zip", bytes),
            None => ("404 Not Found", "text/plain; charset=utf-8", b"pack not found".to_vec()),
        }
    } else {
        ("404 Not Found", "text/plain; charset=utf-8", b"not found".to_vec())
    };
    if method != "GET" && method != "HEAD" {
        let _ = stream.write_all(
            b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    if method == "GET" {
        let _ = stream.write_all(&body);
    }
    let _ = stream.flush();
}

fn ensure_host(port: u16) -> Result<(), String> {
    if port < 1024 {
        return Err("端口过小".into());
    }
    let mut map = host_map()
        .lock()
        .map_err(|_| "资源包服务状态锁损坏".to_string())?;
    if map.contains_key(&port) {
        return Ok(());
    }
    let listener = TcpListener::bind(("0.0.0.0", port))
        .map_err(|e| format!("绑定端口 {port} 失败：{e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("设置端口 {port} 非阻塞失败：{e}"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    thread::Builder::new()
        .name(format!("mcw-music-pack-{port}"))
        .spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // 每个客户端下载单独一个线程，避免某个玩家网络慢时堵住其他人下载资源包。
                        let _ = thread::Builder::new()
                            .name("mcw-music-pack-conn".into())
                            .spawn(move || {
                                let _ = stream.set_read_timeout(Some(Duration::from_millis(1500)));
                                let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
                                handle_pack_http(stream);
                            });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(120));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(120)),
                }
            }
        })
        .map_err(|e| format!("启动资源包 HTTP 线程失败：{e}"))?;
    map.insert(port, stop);
    Ok(())
}

fn ensure_host_port(config: &mut ServerMusicConfig) -> Result<u16, String> {
    if config.port >= 1024 && ensure_host(config.port).is_ok() {
        return Ok(config.port);
    }
    let mut last_err = String::new();
    for port in 25600u16..=25700 {
        match ensure_host(port) {
            Ok(()) => {
                config.port = port;
                return Ok(port);
            }
            Err(err) => last_err = err,
        }
    }
    Err(format!("没有可用的资源包服务端口：{last_err}"))
}

/* ---------------- 资源包与 server.properties ---------------- */

fn pack_format_for_version(mc_version: &str) -> u32 {
    let cleaned = mc_version.trim().trim_start_matches('v');
    let mut nums = Vec::new();
    for part in cleaned.split('.') {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            break;
        }
        nums.push(digits.parse::<u32>().unwrap_or(0));
        if nums.len() >= 3 {
            break;
        }
    }
    match nums.as_slice() {
        [1, 20, patch] => match patch {
            0 | 1 => 15,
            2 => 18,
            3 | 4 => 22,
            _ => 32,
        },
        [1, 20] => 15,
        [1, 21, patch] => match patch {
            0 | 1 => 34,
            2 | 3 => 42,
            4 => 46,
            5 => 55,
            6 => 63,
            7 | 8 => 64,
            _ => 64,
        },
        [1, 21] => 34,
        [1, 19, patch] => match patch {
            0..=2 => 9,
            3 => 12,
            _ => 13,
        },
        [1, 19] => 9,
        [1, 18, ..] => 8,
        [1, 17, ..] => 7,
        [1, 16, ..] => 6,
        [1, 15, ..] => 5,
        [1, 13, ..] => 4,
        [1, 12, ..] => 3,
        [1, 11, ..] => 2,
        _ => 15,
    }
}

/// 优先从服务端 jar 里的 version.json 读取该版本准确的资源包格式，读不到时按版本号回退。
fn detect_pack_format(id: &str, dir: &Path) -> u32 {
    let server_value = server::load_server(id).ok();
    if let Some(s) = server_value.as_ref() {
        let jar_name = if s.jar.is_empty() { "server.jar" } else { &s.jar };
        let jar_path = dir.join(jar_name);
        if let Ok(file) = File::open(jar_path)
            && let Ok(mut archive) = ZipArchive::new(file)
            && let Ok(mut entry) = archive.by_name("version.json")
        {
            let mut text = String::new();
            if entry.read_to_string(&mut text).is_ok()
                && let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
            {
                let pack = &value["pack_version"];
                let fmt = pack
                    .get("resource")
                    .and_then(|v| v.as_u64())
                    .or_else(|| pack.as_u64());
                if let Some(fmt) = fmt
                    && fmt > 0
                {
                    return fmt as u32;
                }
            }
        }
    }
    pack_format_for_version(
        server_value
            .map(|s| s.mc_version)
            .unwrap_or_else(|| "1.20.1".into())
            .as_str(),
    )
}

fn build_pack_zip(out: &Path, root: &Path, tracks: &[ServerMusicTrack], pack_format: u32) -> Result<(), String> {
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建资源包目录失败：{e}"))?;
    }
    let file = File::create(out).map_err(|e| format!("创建音乐资源包失败：{e}"))?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut sounds = serde_json::Map::new();
    for track in tracks {
        let ogg = root.join("tracks").join(format!("{}.ogg", track.id));
        if !ogg.is_file() {
            return Err(format!(
                "歌曲《{}》的音频文件缺失，请删除后重新添加",
                track.title
            ));
        }
        let entry_name = format!("assets/mcweather/sounds/track_{}.ogg", track.id);
        zip.start_file(entry_name, opts)
            .map_err(|e| format!("写入音乐资源包失败：{e}"))?;
        let mut src = File::open(&ogg).map_err(|e| format!("读取音频文件失败：{e}"))?;
        std::io::copy(&mut src, &mut zip).map_err(|e| format!("写入音乐资源包失败：{e}"))?;
        sounds.insert(
            format!("track_{}", track.id),
            serde_json::json!({
                "category": "master",
                "sounds": [{
                    "name": format!("track_{}", track.id),
                    "stream": true,
                    "volume": 1.0,
                    "pitch": 1.0,
                }]
            }),
        );
    }
    let meta = serde_json::json!({
        "pack": {
            "pack_format": pack_format,
            "supported_formats": {
                "min_inclusive": pack_format,
                "max_inclusive": pack_format,
            },
            "min_format": pack_format,
            "max_format": pack_format,
            "description": "MC Weather Launcher 全服音乐"
        }
    });
    let meta_text = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    zip.start_file("pack.mcmeta", opts)
        .map_err(|e| format!("写入音乐资源包失败：{e}"))?;
    zip.write_all(meta_text.as_bytes())
        .map_err(|e| format!("写入音乐资源包失败：{e}"))?;
    let sounds_text = serde_json::to_string_pretty(&serde_json::Value::Object(sounds))
        .map_err(|e| e.to_string())?;
    zip.start_file("assets/mcweather/sounds.json", opts)
        .map_err(|e| format!("写入音乐资源包失败：{e}"))?;
    zip.write_all(sounds_text.as_bytes())
        .map_err(|e| format!("写入音乐资源包失败：{e}"))?;
    zip.finish().map_err(|e| format!("完成音乐资源包失败：{e}"))?;
    Ok(())
}

fn sha1_file(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取音乐资源包失败：{e}"))?;
    let digest = Sha1::digest(&bytes);
    Ok(hex::encode(digest))
}

fn rebuild_pack(id: &str, dir: &Path, root: &Path, tracks: &[ServerMusicTrack]) -> Result<String, String> {
    let pack_path = root.join("pack.zip");
    if tracks.is_empty() {
        let _ = fs::remove_file(&pack_path);
        return Ok(String::new());
    }
    ensure_layout(root)?;
    let fmt = detect_pack_format(id, dir);
    let tmp = root.join("pack.zip.tmp");
    rebuild_pack_zip_wrapper(&tmp, root, tracks, fmt)?;
    fs::rename(&tmp, &pack_path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存音乐资源包失败：{e}")
    })?;
    sha1_file(&pack_path)
}

fn rebuild_pack_zip_wrapper(
    out: &Path,
    root: &Path,
    tracks: &[ServerMusicTrack],
    pack_format: u32,
) -> Result<(), String> {
    build_pack_zip(out, root, tracks, pack_format).inspect_err(|_| {
        let _ = fs::remove_file(out);
    })
}

fn read_property_map(dir: &Path) -> BTreeMap<String, String> {
    let text = fs::read_to_string(dir.join("server.properties")).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            Some((key.trim().to_string(), value.trim().to_string()))
        })
        .collect()
}

fn backup_original_props(dir: &Path, root: &Path) -> Result<(), String> {
    let path = original_pack_path(root);
    if path.exists() {
        return Ok(());
    }
    ensure_layout(root)?;
    let props = read_property_map(dir);
    let mut original: BTreeMap<String, Option<String>> = BTreeMap::new();
    for key in PACK_KEYS {
        original.insert(key.to_string(), props.get(key).cloned());
    }
    let text = serde_json::to_string_pretty(&original).map_err(|e| e.to_string())?;
    fs::write(path, text).map_err(|e| format!("备份服务器资源包设置失败：{e}"))
}

fn apply_music_properties(
    dir: &Path,
    root: &Path,
    url: &str,
    sha1: &str,
    require_pack: bool,
) -> Result<(), String> {
    backup_original_props(dir, root)?;
    let prompt = serde_json::to_string("本服已启用全服音乐，请允许下载音乐资源包。")
        .unwrap_or_else(|_| "\"全服音乐资源包\"".into());
    let values = BTreeMap::from([
        ("resource-pack".to_string(), url.to_string()),
        ("resource-pack-sha1".to_string(), sha1.to_string()),
        ("resource-pack-prompt".to_string(), prompt),
        (
            "require-resource-pack".to_string(),
            if require_pack { "true" } else { "false" }.to_string(),
        ),
    ]);
    server::patch_properties(dir, &values, &[])
}

fn restore_music_properties(dir: &Path, root: &Path) -> Result<(), String> {
    let backup = original_pack_path(root);
    if !backup.exists() {
        return Ok(());
    }
    let text = fs::read_to_string(&backup).map_err(|e| format!("读取资源包备份失败：{e}"))?;
    let original: BTreeMap<String, Option<String>> =
        serde_json::from_str(&text).map_err(|e| format!("资源包备份文件损坏：{e}"))?;
    let mut values = BTreeMap::new();
    let mut remove = Vec::new();
    for (key, value) in original {
        match value {
            Some(v) => {
                values.insert(key, v);
            }
            None => remove.push(key),
        }
    }
    server::patch_properties(dir, &values, &remove)?;
    let _ = fs::remove_file(backup);
    Ok(())
}

/// 根据当前歌单重建资源包、更新 server.properties，并返回 (配置, 资源包地址, SHA1)。
fn sync_pack_and_properties(
    id: &str,
    dir: &Path,
    root: &Path,
    force_rebuild: bool,
) -> Result<(ServerMusicConfig, String, String), String> {
    let tracks = load_playlist(root)?;
    let mut config = load_config(root)?;
    if tracks.is_empty() {
        restore_music_properties(dir, root)?;
        let _ = fs::remove_file(root.join("pack.zip"));
        save_config(root, &config)?;
        return Ok((config, String::new(), String::new()));
    }
    ensure_layout(root)?;
    let pack_path = root.join("pack.zip");
    let sha1 = if !force_rebuild && pack_path.is_file() {
        sha1_file(&pack_path)?
    } else {
        rebuild_pack(id, dir, root, &tracks)?
    };
    ensure_host_port(&mut config)?;
    save_config(root, &config)?;
    let url = pack_url(id, &config);
    apply_music_properties(dir, root, &url, &sha1, config.require_pack)?;
    Ok((config, url, sha1))
}

/* ---------------- 与 server.rs 的衔接 ---------------- */

/// 服务器启动前调用：把当前歌单打成资源包并写入 server.properties，
/// 同时记录本次服务端实际加载的资源包规格，用于判断运行中是否需要重启生效。
pub(crate) fn prepare_for_start(id: &str, dir: &Path) -> Result<(), String> {
    let root = dir.join("server-music");
    if !root.exists() {
        return Ok(());
    }
    let tracks = load_playlist(&root)?;
    if tracks.is_empty() {
        restore_music_properties(dir, &root)?;
        let _ = fs::remove_file(loaded_spec_path(&root));
        let _ = fs::remove_file(root.join("pack.zip"));
        return Ok(());
    }
    let (config, url, sha1) = sync_pack_and_properties(id, dir, &root, true)?;
    let spec = LoadedSpec {
        sha1,
        url,
        require_pack: config.require_pack,
    };
    let text = serde_json::to_string_pretty(&spec).map_err(|e| e.to_string())?;
    fs::write(loaded_spec_path(&root), text)
        .map_err(|e| format!("保存全服音乐运行状态失败：{e}"))
}

/// 服务器停止 / 异常退出时取消后台播放计时，避免自动连播继续往新进程发命令。
pub(crate) fn on_server_stopped(id: &str) {
    if let Ok(mut map) = playback_map().lock() {
        map.remove(id);
    }
}

fn restart_required(
    id: &str,
    root: &Path,
    config: &ServerMusicConfig,
    tracks: &[ServerMusicTrack],
    running: bool,
    sha1: &str,
) -> bool {
    if !running {
        return false;
    }
    let Some(loaded) = load_loaded_spec(root) else {
        // 没记录过启动规格：有歌单时说明资源包还没被当前服务器加载过；空歌单则无需重启。
        return !tracks.is_empty();
    };
    if tracks.is_empty() {
        // 当前服务器启动时加载过音乐资源包，但歌单已被清空：需要重启还原 server.properties。
        return true;
    }
    let current = LoadedSpec {
        sha1: sha1.to_string(),
        url: pack_url(id, config),
        require_pack: config.require_pack,
    };
    loaded != current
}

fn build_state(id: &str, manager: &server::ServerManager) -> Result<ServerMusicState, String> {
    let dir = server::server_dir(id)?;
    let root = dir.join("server-music");
    let tracks = load_playlist(&root)?;
    let config = load_config(&root)?;
    let pack_path = root.join("pack.zip");
    let pack_bytes = fs::metadata(&pack_path).map(|m| m.len()).unwrap_or(0);
    let pack_sha1 = if pack_path.is_file() {
        sha1_file(&pack_path).unwrap_or_default()
    } else {
        String::new()
    };
    let pack_url = if tracks.is_empty() {
        String::new()
    } else {
        pack_url(id, &config)
    };
    let status = server::ai_status_for(id, manager);
    let needs_restart = restart_required(
        id,
        &root,
        &config,
        &tracks,
        status.running,
        &pack_sha1,
    );
    let playback = playback_map()
        .lock()
        .ok()
        .and_then(|map| map.get(id).cloned())
        .filter(|pb| pb.playing && status.running)
        .and_then(|pb| {
            let track_id = pb.track_id.clone()?;
            let elapsed = now_millis()
                .saturating_sub(pb.started_at_ms as u128)
                .min(pb.duration_ms as u128) as u64;
            Some(ServerMusicPlaybackView {
                track_id,
                playing: true,
                elapsed_ms: elapsed,
                duration_ms: pb.duration_ms,
            })
        });
    Ok(ServerMusicState {
        tracks,
        config: config.clone(),
        host_port: config.port,
        pack_url,
        pack_sha1,
        pack_bytes,
        lan_ip: local_ip_string(),
        ffmpeg: ffmpeg_available(),
        server_running: status.running,
        server_ready: status.ready,
        restart_required: needs_restart,
        playback,
        dir: root.to_string_lossy().into_owned(),
    })
}

fn emit_state(app: &AppHandle, manager: &server::ServerManager, id: &str) {
    if let Ok(state) = build_state(id, manager) {
        let _ = app.emit(
            "server-music-state",
            serde_json::json!({"id": id, "state": state}),
        );
    }
}

/* ---------------- 播放控制 ---------------- */

fn sound_event(track_id: &str) -> String {
    format!("mcweather:track_{track_id}")
}

fn playsound_command(track_id: &str) -> String {
    format!(
        "execute as @a at @s run playsound {} master @s ~ ~ ~ 1 1 1",
        sound_event(track_id)
    )
}

/// 1.13 之前没有 `execute as ... at ... run` 语法，需要改用旧版 execute 形式。
fn uses_legacy_execute(mc_version: &str) -> bool {
    let cleaned = mc_version.trim().trim_start_matches('v');
    let mut nums = Vec::new();
    for part in cleaned.split('.') {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            break;
        }
        nums.push(digits.parse::<u32>().unwrap_or(0));
        if nums.len() >= 2 {
            break;
        }
    }
    match nums.as_slice() {
        [major, minor, ..] => *major == 1 && *minor <= 12,
        _ => false,
    }
}

fn playsound_command_for(track_id: &str, mc_version: &str) -> String {
    if uses_legacy_execute(mc_version) {
        format!(
            "execute @a ~ ~ ~ playsound {} master @a ~ ~ ~ 1 1 1",
            sound_event(track_id)
        )
    } else {
        playsound_command(track_id)
    }
}

fn stopsound_command(track_id: &str) -> String {
    format!("stopsound @a master {}", sound_event(track_id))
}

fn remove_playback_if_token(id: &str, token: u64) -> bool {
    let Ok(mut map) = playback_map().lock() else {
        return false;
    };
    if map.get(id).map(|pb| pb.token == token).unwrap_or(false) {
        map.remove(id);
        return true;
    }
    false
}

/// 发送播放命令并记录播放状态，不启动后台计时器（由调用方决定是否 spawn_monitor）。
fn start_track(
    app: &AppHandle,
    manager: &server::ServerManager,
    id: &str,
    index: usize,
) -> Result<u64, String> {
    let dir = server::server_dir(id)?;
    let root = dir.join("server-music");
    let tracks = load_playlist(&root)?;
    let track = tracks
        .get(index)
        .ok_or_else(|| "歌曲不存在".to_string())?
        .clone();
    let status = server::ai_status_for(id, manager);
    if !status.running {
        return Err("服务器没有在运行，请先启动服务器".into());
    }
    if !status.ready {
        return Err("服务器还在启动中，请等待就绪后再播放".into());
    }
    let config = load_config(&root)?;
    let pack_path = root.join("pack.zip");
    let sha1 = if pack_path.is_file() {
        sha1_file(&pack_path).unwrap_or_default()
    } else {
        String::new()
    };
    if sha1.is_empty()
        || restart_required(id, &root, &config, &tracks, true, &sha1)
    {
        return Err("歌单或音乐资源包已更新，请先重启服务器后再播放".into());
    }
    let previous = playback_map()
        .lock()
        .ok()
        .and_then(|map| map.get(id).cloned())
        .and_then(|pb| pb.track_id);
    if let Some(prev_id) = previous {
        let _ = server::send_command_for(manager, id, &stopsound_command(&prev_id));
    }
    let mc_version = server::load_server(id)
        .map(|s| s.mc_version)
        .unwrap_or_default();
    server::send_command_for(manager, id, &playsound_command_for(&track.id, &mc_version))?;
    let token = PLAY_TOKEN.fetch_add(1, Ordering::SeqCst);
    let playback = Playback {
        token,
        track_id: Some(track.id.clone()),
        playing: true,
        started_at_ms: now_millis() as u64,
        duration_ms: track.duration_ms.max(1000),
    };
    playback_map()
        .lock()
        .map_err(|_| "播放状态锁损坏".to_string())?
        .insert(id.to_string(), playback);
    emit_state(app, manager, id);
    Ok(token)
}

fn spawn_monitor(app: AppHandle, id: String, token: u64) {
    tauri::async_runtime::spawn(async move {
        let mut token = token;
        loop {
            let duration_ms = {
                let Ok(map) = playback_map().lock() else {
                    return;
                };
                match map.get(&id) {
                    Some(pb) if pb.playing && pb.token == token => pb.duration_ms,
                    _ => return,
                }
            };
            tokio::time::sleep(Duration::from_millis(duration_ms.saturating_add(300))).await;
            let current_id = {
                let Ok(map) = playback_map().lock() else {
                    return;
                };
                match map.get(&id) {
                    Some(pb) if pb.playing && pb.token == token => match pb.track_id.clone() {
                        Some(track_id) => track_id,
                        None => return,
                    },
                    _ => return,
                }
            };
            let Ok(dir) = server::server_dir(&id) else {
                return;
            };
            let root = dir.join("server-music");
            let config = load_config(&root).unwrap_or_default();
            let tracks = load_playlist(&root).unwrap_or_default();
            let current_idx = tracks.iter().position(|t| t.id == current_id);
            let next_idx = if config.auto_next {
                current_idx.and_then(|idx| {
                    if idx + 1 < tracks.len() {
                        Some(idx + 1)
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            let Some(next_idx) = next_idx else {
                if remove_playback_if_token(&id, token) {
                    let manager = app.state::<server::ServerManager>();
                    emit_state(&app, &manager, &id);
                }
                return;
            };
            let manager = app.state::<server::ServerManager>();
            match start_track(&app, &manager, &id, next_idx) {
                Ok(next_token) => {
                    token = next_token;
                    continue;
                }
                Err(_) => {
                    if remove_playback_if_token(&id, token) {
                        emit_state(&app, &manager, &id);
                    }
                    return;
                }
            }
        }
    });
}

/* ---------------- Tauri 命令 ---------------- */

#[tauri::command]
pub fn server_music_state(
    id: String,
    manager: State<'_, server::ServerManager>,
) -> Result<ServerMusicState, String> {
    build_state(&id, &manager)
}

#[tauri::command]
pub async fn server_music_add_local(
    app: AppHandle,
    id: String,
    paths: Vec<String>,
    manager: State<'_, server::ServerManager>,
) -> Result<ServerMusicAddResult, String> {
    if paths.is_empty() {
        return Err("请选择要添加的音频文件".into());
    }
    if !ffmpeg_available() {
        return Err(ffmpeg_missing_message());
    }
    let dir = server::server_dir(&id)?;
    let root = dir.join("server-music");
    ensure_layout(&root)?;
    let mut tracks = load_playlist(&root)?;
    let mut added = 0usize;
    let mut failed = Vec::new();
    for raw in paths {
        let src = PathBuf::from(&raw);
        let label = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| raw.clone());
        if !src.is_file() {
            failed.push(format!("{label}：文件不存在"));
            continue;
        }
        let (title, artist) = parse_audio_name(&src);
        let track_id = next_track_id();
        let dest = root.join("tracks").join(format!("{track_id}.ogg"));
        let src_clone = src.clone();
        let dest_clone = dest.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<u64, String> {
            transcode_audio(&src_clone, &dest_clone)?;
            probe_duration_ms(&dest_clone)
                .filter(|ms| *ms > 0)
                .ok_or_else(|| "无法读取音频时长，文件可能已损坏".to_string())
        })
        .await
        .map_err(|e| format!("音频转换任务失败：{e}"))?;
        match result {
            Ok(duration_ms) => {
                tracks.push(ServerMusicTrack {
                    id: track_id,
                    title,
                    artist,
                    source: "local".into(),
                    platform: String::new(),
                    origin: raw,
                    duration_ms,
                    added_at: now_millis() as u64,
                });
                added += 1;
            }
            Err(err) => {
                let _ = fs::remove_file(&dest);
                failed.push(format!("{label}：{err}"));
            }
        }
    }
    if added > 0 {
        save_playlist(&root, &tracks)?;
        sync_pack_and_properties(&id, &dir, &root, true)?;
        emit_state(&app, &manager, &id);
    }
    let state = build_state(&id, &manager)?;
    Ok(ServerMusicAddResult {
        state,
        added,
        failed,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn server_music_add_online(
    app: AppHandle,
    id: String,
    platform: String,
    song_id: String,
    title: String,
    artist: String,
    duration_ms: u64,
    manager: State<'_, server::ServerManager>,
) -> Result<ServerMusicState, String> {
    let title = title.trim().to_string();
    if title.is_empty() {
        return Err("歌曲名称为空".into());
    }
    if !ffmpeg_available() {
        return Err(ffmpeg_missing_message());
    }
    let dir = server::server_dir(&id)?;
    let root = dir.join("server-music");
    ensure_layout(&root)?;
    let track_id = next_track_id();
    let tmp = root.join("temp").join(format!("{track_id}.src"));
    if let Err(err) = crate::music::download_online_audio_to(&platform, &song_id, &tmp).await {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    let dest = root.join("tracks").join(format!("{track_id}.ogg"));
    let tmp_clone = tmp.clone();
    let dest_clone = dest.clone();
    let fallback_duration = duration_ms;
    let result = tokio::task::spawn_blocking(move || -> Result<u64, String> {
        let transcode_result = transcode_audio(&tmp_clone, &dest_clone);
        let _ = fs::remove_file(&tmp_clone);
        transcode_result?;
        Ok(probe_duration_ms(&dest_clone)
            .filter(|ms| *ms > 0)
            .unwrap_or(fallback_duration.max(1000)))
    })
    .await;
    let duration = match result {
        Ok(Ok(ms)) => ms,
        Ok(Err(err)) => {
            let _ = fs::remove_file(&dest);
            return Err(err);
        }
        Err(err) => {
            let _ = fs::remove_file(&dest);
            return Err(format!("音频转换任务失败：{err}"));
        }
    };
    let mut tracks = load_playlist(&root)?;
    tracks.push(ServerMusicTrack {
        id: track_id,
        title,
        artist: artist.trim().to_string(),
        source: "online".into(),
        platform: platform.trim().to_string(),
        origin: format!("{platform}:{song_id}"),
        duration_ms: duration,
        added_at: now_millis() as u64,
    });
    save_playlist(&root, &tracks)?;
    sync_pack_and_properties(&id, &dir, &root, true)?;
    emit_state(&app, &manager, &id);
    build_state(&id, &manager)
}

#[tauri::command]
pub fn server_music_remove(
    app: AppHandle,
    id: String,
    track_id: String,
    manager: State<'_, server::ServerManager>,
) -> Result<ServerMusicState, String> {
    let dir = server::server_dir(&id)?;
    let root = dir.join("server-music");
    let mut tracks = load_playlist(&root)?;
    let before = tracks.len();
    tracks.retain(|track| track.id != track_id);
    if tracks.len() == before {
        return Err("歌单里没有这首歌".into());
    }
    let _ = fs::remove_file(root.join("tracks").join(format!("{track_id}.ogg")));
    save_playlist(&root, &tracks)?;
    let prev = playback_map()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&id));
    if let Some(pb) = prev
        && pb.track_id.as_deref() == Some(track_id.as_str())
    {
        let status = server::ai_status_for(&id, &manager);
        if status.running {
            let _ = server::send_command_for(&manager, &id, &stopsound_command(&track_id));
        }
    }
    sync_pack_and_properties(&id, &dir, &root, true)?;
    emit_state(&app, &manager, &id);
    build_state(&id, &manager)
}

#[tauri::command]
pub fn server_music_update_config(
    app: AppHandle,
    id: String,
    public_base: Option<String>,
    require_pack: Option<bool>,
    auto_next: Option<bool>,
    manager: State<'_, server::ServerManager>,
) -> Result<ServerMusicState, String> {
    let dir = server::server_dir(&id)?;
    let root = dir.join("server-music");
    ensure_layout(&root)?;
    let mut config = load_config(&root)?;
    if let Some(raw) = public_base {
        config.public_base = normalize_public_base(&raw)?;
    }
    if let Some(value) = require_pack {
        config.require_pack = value;
    }
    if let Some(value) = auto_next {
        config.auto_next = value;
    }
    save_config(&root, &config)?;
    let tracks = load_playlist(&root)?;
    if !tracks.is_empty() {
        sync_pack_and_properties(&id, &dir, &root, false)?;
    }
    emit_state(&app, &manager, &id);
    build_state(&id, &manager)
}

#[tauri::command]
pub fn server_music_play(
    app: AppHandle,
    id: String,
    track_id: Option<String>,
    manager: State<'_, server::ServerManager>,
) -> Result<ServerMusicState, String> {
    let dir = server::server_dir(&id)?;
    let root = dir.join("server-music");
    let tracks = load_playlist(&root)?;
    if tracks.is_empty() {
        return Err("歌单里还没有歌曲，请先添加音乐".into());
    }
    let index = if let Some(tid) = track_id {
        tracks
            .iter()
            .position(|track| track.id == tid)
            .ok_or_else(|| "歌曲不存在，可能已被删除".to_string())?
    } else {
        playback_map()
            .lock()
            .ok()
            .and_then(|map| map.get(&id).cloned())
            .and_then(|pb| pb.track_id)
            .and_then(|tid| tracks.iter().position(|track| track.id == tid))
            .unwrap_or(0)
    };
    let token = start_track(&app, &manager, &id, index)?;
    spawn_monitor(app.clone(), id.clone(), token);
    build_state(&id, &manager)
}

#[tauri::command]
pub fn server_music_stop(
    app: AppHandle,
    id: String,
    manager: State<'_, server::ServerManager>,
) -> Result<ServerMusicState, String> {
    let prev = playback_map()
        .lock()
        .map_err(|_| "播放状态锁损坏".to_string())?
        .remove(&id);
    if let Some(pb) = prev
        && let Some(tid) = pb.track_id
    {
        let status = server::ai_status_for(&id, &manager);
        if status.running {
            let _ = server::send_command_for(&manager, &id, &stopsound_command(&tid));
        }
    }
    emit_state(&app, &manager, &id);
    build_state(&id, &manager)
}

#[tauri::command]
pub fn server_music_next(
    app: AppHandle,
    id: String,
    manager: State<'_, server::ServerManager>,
) -> Result<ServerMusicState, String> {
    let root = music_root(&id)?;
    let tracks = load_playlist(&root)?;
    if tracks.is_empty() {
        return Err("歌单里还没有歌曲，请先添加音乐".into());
    }
    let current_id = playback_map()
        .lock()
        .ok()
        .and_then(|map| map.get(&id).cloned())
        .and_then(|pb| pb.track_id);
    let index = current_id
        .and_then(|cid| tracks.iter().position(|track| track.id == cid))
        .map(|idx| (idx + 1) % tracks.len())
        .unwrap_or(0);
    let token = start_track(&app, &manager, &id, index)?;
    spawn_monitor(app.clone(), id.clone(), token);
    build_state(&id, &manager)
}

#[tauri::command]
pub fn server_music_prev(
    app: AppHandle,
    id: String,
    manager: State<'_, server::ServerManager>,
) -> Result<ServerMusicState, String> {
    let root = music_root(&id)?;
    let tracks = load_playlist(&root)?;
    if tracks.is_empty() {
        return Err("歌单里还没有歌曲，请先添加音乐".into());
    }
    let current_id = playback_map()
        .lock()
        .ok()
        .and_then(|map| map.get(&id).cloned())
        .and_then(|pb| pb.track_id);
    let index = match current_id.and_then(|cid| tracks.iter().position(|track| track.id == cid)) {
        Some(idx) => (idx + tracks.len() - 1) % tracks.len(),
        None => tracks.len() - 1,
    };
    let token = start_track(&app, &manager, &id, index)?;
    spawn_monitor(app.clone(), id.clone(), token);
    build_state(&id, &manager)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(id: &str) -> ServerMusicTrack {
        ServerMusicTrack {
            id: id.to_string(),
            title: "测试歌曲".into(),
            artist: "测试歌手".into(),
            source: "local".into(),
            platform: String::new(),
            origin: "/tmp/test.mp3".into(),
            duration_ms: 180_000,
            added_at: 1,
        }
    }

    #[test]
    fn pack_format_maps_common_versions() {
        assert_eq!(pack_format_for_version("1.20.1"), 15);
        assert_eq!(pack_format_for_version("1.20.2"), 18);
        assert_eq!(pack_format_for_version("1.20.4"), 22);
        assert_eq!(pack_format_for_version("1.20.6"), 32);
        assert_eq!(pack_format_for_version("1.21.1"), 34);
        assert_eq!(pack_format_for_version("1.21.4"), 46);
        assert_eq!(pack_format_for_version("1.21.6"), 63);
    }

    #[test]
    fn pack_route_only_accepts_server_music_pack() {
        assert_eq!(
            parse_pack_route("/server-music/abc-1/pack.zip"),
            Some("abc-1".into())
        );
        assert_eq!(
            parse_pack_route("/server-music/abc-1/pack.zip?x=1"),
            Some("abc-1".into())
        );
        assert_eq!(parse_pack_route("/server-music/../pack.zip"), None);
        assert_eq!(parse_pack_route("/server-music/abc/pack.zipx"), None);
        assert_eq!(parse_pack_route("/other/abc/pack.zip"), None);
    }

    #[test]
    fn public_base_is_normalized() {
        assert_eq!(normalize_public_base("").unwrap(), "");
        assert_eq!(
            normalize_public_base("1.2.3.4:25600/").unwrap(),
            "http://1.2.3.4:25600"
        );
        assert_eq!(
            normalize_public_base("https://mc.example.com/music/").unwrap(),
            "https://mc.example.com/music"
        );
        assert!(normalize_public_base("ftp://x").is_err());
        assert!(normalize_public_base("has space").is_err());
    }

    #[test]
    fn sound_commands_use_custom_namespace() {
        assert_eq!(sound_event("t123"), "mcweather:track_t123");
        assert_eq!(
            playsound_command("t123"),
            "execute as @a at @s run playsound mcweather:track_t123 master @s ~ ~ ~ 1 1 1"
        );
        assert_eq!(
            stopsound_command("t123"),
            "stopsound @a master mcweather:track_t123"
        );
        assert_eq!(
            playsound_command_for("t123", "1.21.4"),
            "execute as @a at @s run playsound mcweather:track_t123 master @s ~ ~ ~ 1 1 1"
        );
        assert_eq!(
            playsound_command_for("t123", "1.12.2"),
            "execute @a ~ ~ ~ playsound mcweather:track_t123 master @a ~ ~ ~ 1 1 1"
        );
        assert!(uses_legacy_execute("1.8.9"));
        assert!(uses_legacy_execute("v1.12"));
        assert!(!uses_legacy_execute("1.13"));
        assert!(!uses_legacy_execute("1.20.1"));
        assert!(!uses_legacy_execute(""));
    }

    #[test]
    fn pack_zip_contains_meta_and_sounds() {
        let root = std::env::temp_dir().join(format!("mcw-srv-music-test-{}", now_millis()));
        ensure_layout(&root).unwrap();
        fs::write(root.join("tracks/t1.ogg"), b"OggS-test-data-0123456789").unwrap();
        let out = root.join("pack.zip");
        let tracks = vec![sample_track("t1")];
        build_pack_zip(&out, &root, &tracks, 15).unwrap();
        let mut archive = ZipArchive::new(File::open(&out).unwrap()).unwrap();
        let mut names = Vec::new();
        for i in 0..archive.len() {
            names.push(archive.by_index(i).unwrap().name().unwrap().to_string());
        }
        assert!(names.contains(&"pack.mcmeta".to_string()));
        assert!(names.contains(&"assets/mcweather/sounds.json".to_string()));
        assert!(names.contains(&"assets/mcweather/sounds/track_t1.ogg".to_string()));
        let mut sounds = String::new();
        archive
            .by_name("assets/mcweather/sounds.json")
            .unwrap()
            .read_to_string(&mut sounds)
            .unwrap();
        assert!(sounds.contains("track_t1"));
        assert!(sounds.contains("\"category\": \"master\""));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn properties_backup_and_restore_preserve_original() {
        let dir = std::env::temp_dir().join(format!("mcw-srv-props-test-{}", now_millis()));
        let root = dir.join("server-music");
        fs::create_dir_all(&dir).unwrap();
        ensure_layout(&root).unwrap();
        fs::write(
            dir.join("server.properties"),
            "# comment\nmotd=Hello\nresource-pack=https://user.example/pack.zip\nrequire-resource-pack=false\n",
        )
        .unwrap();
        apply_music_properties(
            &dir,
            &root,
            "http://127.0.0.1:25600/server-music/x/pack.zip",
            "abc123",
            true,
        )
        .unwrap();
        let text = fs::read_to_string(dir.join("server.properties")).unwrap();
        assert!(text.contains("# comment"));
        assert!(text.contains("motd=Hello"));
        assert!(text.contains("resource-pack=http://127.0.0.1:25600/server-music/x/pack.zip"));
        assert!(text.contains("resource-pack-sha1=abc123"));
        assert!(text.contains("require-resource-pack=true"));
        restore_music_properties(&dir, &root).unwrap();
        let text = fs::read_to_string(dir.join("server.properties")).unwrap();
        assert!(text.contains("resource-pack=https://user.example/pack.zip"));
        assert!(text.contains("require-resource-pack=false"));
        assert!(!text.contains("resource-pack-sha1"));
        assert!(!original_pack_path(&root).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restart_required_tracks_loaded_spec_changes() {
        let root = std::env::temp_dir().join(format!("mcw-srv-restart-test-{}", now_millis()));
        ensure_layout(&root).unwrap();
        let config = ServerMusicConfig {
            port: 25600,
            public_base: "http://127.0.0.1:25600".into(),
            require_pack: true,
            auto_next: true,
        };
        let tracks = vec![sample_track("t1")];
        // 服务端启动时没有加载过规格（没有 loaded.json）：运行中且有歌单就需要重启。
        assert!(restart_required("srv", &root, &config, &tracks, true, "sha"));
        let spec = LoadedSpec {
            sha1: "sha".into(),
            url: pack_url("srv", &config),
            require_pack: true,
        };
        fs::write(
            loaded_spec_path(&root),
            serde_json::to_string(&spec).unwrap(),
        )
        .unwrap();
        assert!(!restart_required("srv", &root, &config, &tracks, true, "sha"));
        // 运行中把歌单清空：当前服务器仍加载着旧资源包，需要重启还原 server.properties。
        assert!(restart_required("srv", &root, &config, &[], true, ""));
        // 服务器已停止时不需要重启提示。
        assert!(!restart_required("srv", &root, &config, &[], false, ""));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn playlist_roundtrip() {
        let root = std::env::temp_dir().join(format!("mcw-srv-playlist-test-{}", now_millis()));
        ensure_layout(&root).unwrap();
        let tracks = vec![sample_track("a"), sample_track("b")];
        save_playlist(&root, &tracks).unwrap();
        let loaded = load_playlist(&root).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].title, "测试歌曲");
        let _ = fs::remove_dir_all(&root);
    }
}
