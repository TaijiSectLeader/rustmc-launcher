//! 启动器音乐播放器后端：扫描系统 / 自定义音乐文件夹、读取标签封面与歌词。
//!
//! 音频解码与播放交给前端 WebView 的 `<audio>`：后端在本机 `127.0.0.1` 的随机端口上
//! 启动一个只读、带随机令牌的 HTTP 流媒体服务（支持 Range 请求），把扫描到的音乐文件
//! 提供给 `<audio>` 播放。这样不依赖各平台 WebView 对自定义协议播放媒体文件的差异
//! （Linux 的 WebKitGTK / GStreamer 无法直接播放 Tauri 的 `asset://` 地址）。
//! 后端还负责：
//! - 默认音乐目录：系统音乐文件夹（`dirs::audio_dir()`，找不到时回落到 `~/Music`）；
//! - 递归扫描音频文件并用 lofty 读取标题 / 歌手 / 专辑 / 时长 / 是否有歌词；
//! - 读取同目录同名 `.lrc`（支持 UTF-8 / UTF-16 / GBK 编码与多时间戳）或内嵌歌词；
//! - 本地没有歌词时联网向 LRCLIB 公开歌词库匹配歌词，并缓存到启动器数据目录；
//! - 懒加载歌曲封面（data URL）。

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{ItemKey, Tag};
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use sha2::{Digest as _, Sha256};

const AUDIO_EXTS: &[&str] = &["mp3", "flac", "wav", "ogg", "oga", "m4a", "aac", "opus"];
const MAX_TRACKS: usize = 3000;
const MAX_DEPTH: usize = 6;
const MAX_LRC_BYTES: u64 = 2 * 1024 * 1024;
const MAX_EMBEDDED_LYRICS_BYTES: usize = 2 * 1024 * 1024;
const MAX_COVER_BYTES: usize = 8 * 1024 * 1024;
const LRCLIB_SEARCH_URL: &str = "https://lrclib.net/api/search";
const LRCLIB_USER_AGENT: &str =
    "MCWeatherLauncher/0.15.9 (https://github.com/TaijiSectLeader/rustmc-launcher)";
const ONLINE_LYRICS_TIMEOUT: Duration = Duration::from_secs(6);

// 在线搜歌（第三方平台公开接口）。各平台返回结构不同，统一整理为 OnlineSong。
const ONLINE_MUSIC_TIMEOUT: Duration = Duration::from_secs(15);
const ONLINE_MUSIC_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const ONLINE_MUSIC_MOBILE_UA: &str =
    "Mozilla/5.0 (iPhone; CPU iPhone OS 16_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148";
const NETEASE_SEARCH_URL: &str = "https://music.163.com/api/cloudsearch/pc";
const NETEASE_SONG_URL: &str = "https://music.163.com/api/song/enhance/player/url/v1";
const KUWO_SEARCH_URL: &str = "https://search.kuwo.cn/r.s";
const KUWO_SONG_URL: &str = "https://antiserver.kuwo.cn/anti.s";
const KUGOU_SEARCH_URL: &str = "http://mobilecdn.kugou.com/api/v3/search/song";
const KUGOU_SONG_URL: &str = "https://m.kugou.com/app/i/getSongInfo.php";
const MAX_ONLINE_AUDIO_BYTES: u64 = 200 * 1024 * 1024;
/// 封面缩略图：列表封面显示尺寸约 38~108px，300px 足够高分屏使用，也能显著减小下载体积。
const COVER_THUMB_PARAM: &str = "param=300y300";
/// 在线封面磁盘缓存：按封面 URL 的 SHA-256 存文件，最多保留 512 张（FNV 不参与，稳定 key）。
const COVER_CACHE_MAX_FILES: usize = 512;
const COVER_CACHE_MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;
const COVER_FETCH_TIMEOUT: Duration = Duration::from_secs(15);
/// 搜索结果短时缓存：同一平台 + 关键词 120 秒内直接复用，避免重复点击/切平台重复请求。
const SEARCH_CACHE_TTL: Duration = Duration::from_secs(120);
const SEARCH_CACHE_MAX_ENTRIES: usize = 64;


/// 在线流媒体上游来源：只允许通过 `music_stream_url` 注册，前端拿到的是带随机 key 的本机地址。
#[derive(Debug, Clone)]
struct StreamSource {
    url: String,
    referer: String,
}

/// 本机音频 HTTP 服务：只监听 127.0.0.1 随机端口。
/// - `/audio/<token>/<hex path>`：只允许读取已扫描音乐目录内的本地音频文件；
/// - `/stream/<token>/<key>`：把已注册的在线歌曲上游音频代理给 `<audio>`，支持 Range 拖动；
/// - `/cover/<token>/<key>`：代理在线歌曲封面图，避免 WebView 跨域/防盗链导致封面裂图。
struct AudioServer {
    port: u16,
    token: String,
    roots: RwLock<Vec<PathBuf>>,
    streams: RwLock<HashMap<String, StreamSource>>,
    covers: RwLock<HashMap<String, StreamSource>>,
}

static AUDIO_SERVER: OnceLock<Option<AudioServer>> = OnceLock::new();

fn audio_server() -> Option<&'static AudioServer> {
    AUDIO_SERVER
        .get_or_init(|| {
            let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
            let port = listener.local_addr().ok()?.port();
            let mut token_bytes = [0u8; 16];
            rand::rng().fill_bytes(&mut token_bytes);
            let token = hex::encode(token_bytes);
            std::thread::Builder::new()
                .name("music-audio-http".into())
                .spawn(move || {
                    for stream in listener.incoming().flatten() {
                        std::thread::spawn(move || {
                            let _ = handle_audio_client(stream);
                        });
                    }
                })
                .ok()?;
            Some(AudioServer {
                port,
                token,
                roots: RwLock::new(Vec::new()),
                streams: RwLock::new(HashMap::new()),
                covers: RwLock::new(HashMap::new()),
            })
        })
        .as_ref()
}

impl AudioServer {
    fn track_url(&self, canonical: &Path) -> String {
        let hex_path = hex::encode(canonical.to_string_lossy().as_bytes());
        format!("http://127.0.0.1:{}/audio/{}/{}", self.port, self.token, hex_path)
    }

    /// 注册一条在线音频流，返回前端可访问的本机代理地址。
    /// 只保留最近约 128 条记录，避免长时间使用后无限增长。
    fn register_stream(&self, url: String, referer: &str) -> String {
        let mut key_bytes = [0u8; 12];
        rand::rng().fill_bytes(&mut key_bytes);
        let key = hex::encode(key_bytes);
        let mut streams = self.streams.write().unwrap_or_else(|e| e.into_inner());
        if streams.len() >= 256 {
            streams.clear();
        }
        streams.insert(
            key.clone(),
            StreamSource {
                url,
                referer: referer.to_string(),
            },
        );
        format!("http://127.0.0.1:{}/stream/{}/{}", self.port, self.token, key)
    }

    fn stream_source(&self, key: &str) -> Option<StreamSource> {
        self.streams
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    /// 注册一张在线封面图，返回本机代理地址；与音频流分开存放，避免互相挤掉。
    ///
    /// 代理地址按封面 URL 的 SHA-256 生成固定 key：同一张封面重复搜索/列表重绘时
    /// 本机地址不变，WebView 可以直接命中 HTTP 缓存，后端也能命中磁盘封面缓存。
    fn register_cover(&self, url: String, referer: &str) -> String {
        let key = cover_cache_key(&url);
        let mut covers = self.covers.write().unwrap_or_else(|e| e.into_inner());
        if !covers.contains_key(&key) && covers.len() >= 1024 {
            covers.clear();
        }
        covers.insert(
            key.clone(),
            StreamSource {
                url,
                referer: referer.to_string(),
            },
        );
        format!("http://127.0.0.1:{}/cover/{}/{}", self.port, self.token, key)
    }

    fn cover_source(&self, key: &str) -> Option<StreamSource> {
        self.covers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    fn allow_root(&self, dir: &Path) {
        let Ok(canon) = fs::canonicalize(dir) else {
            return;
        };
        let mut roots = self.roots.write().unwrap_or_else(|e| e.into_inner());
        if !roots.iter().any(|r| r == &canon) {
            roots.push(canon);
        }
    }

    fn is_allowed(&self, canonical: &Path) -> bool {
        let roots = self.roots.read().unwrap_or_else(|e| e.into_inner());
        roots.iter().any(|root| canonical.starts_with(root))
    }
}

fn audio_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .as_deref()
    {
        Some("mp3") => "audio/mpeg",
        Some("flac") => "audio/flac",
        Some("wav") => "audio/wav",
        Some("ogg") | Some("oga") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("opus") => "audio/ogg",
        _ => "application/octet-stream",
    }
}

/// 解析 `Range: bytes=...` 请求头，返回闭区间 `(start, end)`。
/// 支持 `bytes=start-`、`bytes=start-end`、`bytes=-suffix`；非法或越界返回 None。
fn parse_range(header: Option<&str>, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = header?.trim().strip_prefix("bytes=")?;
    let spec = spec.split(',').next().unwrap_or("").trim();
    let (a, b) = spec.split_once('-')?;
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() {
        let n = b.parse::<u64>().ok()?;
        if n == 0 {
            return None;
        }
        let start = total.saturating_sub(n);
        return Some((start, total - 1));
    }
    let start = a.parse::<u64>().ok()?;
    if start >= total {
        return None;
    }
    let end = if b.is_empty() {
        total - 1
    } else {
        b.parse::<u64>().ok()?.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

fn respond_text(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    let reason = match status {
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes())
}

fn header_value<'a>(headers: &'a [&str], name: &str) -> Option<&'a str> {
    let prefix = format!("{name}:");
    headers.iter().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with(&prefix) {
            line.split_once(':').map(|(_, v)| v.trim())
        } else {
            None
        }
    })
}

/// 在线封面磁盘缓存目录：缓存的是图片原始字节，按封面 URL 哈希命名。
fn cover_cache_dir() -> PathBuf {
    let dir = crate::paths::cache_dir().join("music_covers");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn cover_cache_key(url: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(url.trim().as_bytes());
    hex::encode(hasher.finalize())
}

/// 把封面地址整理成适合列表显示的缩略图地址。
/// 网易云图片 CDN 支持 `?param=WxH` 参数，只对 `music.126.net` 追加，避免影响酷我/酷狗。
fn cover_thumbnail_url(platform: &str, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    let mut out = if let Some(rest) = raw.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        raw.to_string()
    };
    if platform.eq_ignore_ascii_case("netease")
        && out.contains("music.126.net")
        && !out.contains("param=")
    {
        out.push(if out.contains('?') { '&' } else { '?' });
        out.push_str(COVER_THUMB_PARAM);
    }
    out
}

fn is_netease_risk_code(code: i64) -> bool {
    code < 0
}

fn cover_looks_like_image(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47])
        || bytes.starts_with(b"GIF8")
        || bytes.starts_with(b"BM")
        || (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

fn cover_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "image/png"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.starts_with(b"BM") {
        "image/bmp"
    } else {
        "image/jpeg"
    }
}

fn cover_cache_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.img"))
}

fn read_cover_from_dir(dir: &Path, key: &str) -> Option<Vec<u8>> {
    let path = cover_cache_path(dir, key);
    let meta = fs::metadata(&path).ok()?;
    if meta.len() == 0 || meta.len() > MAX_COVER_BYTES as u64 {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    cover_looks_like_image(&bytes).then_some(bytes)
}

fn prune_cover_cache_dir(dir: &Path) {
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = read
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("img") {
                return None;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            Some((modified, path))
        })
        .collect();
    if files.len() <= COVER_CACHE_MAX_FILES {
        return;
    }
    files.sort_by_key(|(modified, _)| *modified);
    let keep = COVER_CACHE_MAX_FILES * 3 / 4;
    let remove_count = files.len().saturating_sub(keep);
    for (_, path) in files.into_iter().take(remove_count) {
        let _ = fs::remove_file(path);
    }
}

fn write_cover_to_dir(dir: &Path, key: &str, bytes: &[u8]) {
    let _ = fs::create_dir_all(dir);
    let path = cover_cache_path(dir, key);
    let nonce: u64 = rand::random();
    let tmp = dir.join(format!("{key}.tmp-{}-{nonce:016x}", std::process::id()));
    if fs::write(&tmp, bytes).is_ok() && fs::rename(&tmp, &path).is_ok() {
        prune_cover_cache_dir(dir);
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

fn read_cached_cover(key: &str) -> Option<Vec<u8>> {
    read_cover_from_dir(&cover_cache_dir(), key)
}

fn write_cached_cover(key: &str, bytes: &[u8]) {
    write_cover_to_dir(&cover_cache_dir(), key, bytes);
}

/// 从上游拉取封面图片：不依赖 WebView 的防盗链策略，成功后落盘缓存。
fn fetch_upstream_cover(source: &StreamSource) -> Result<Vec<u8>, ()> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(ONLINE_MUSIC_USER_AGENT)
        .connect_timeout(Duration::from_secs(8))
        .timeout(COVER_FETCH_TIMEOUT)
        .build()
        .map_err(|_| ())?;
    let mut req = client
        .get(&source.url)
        .header("Referer", &source.referer)
        .header("Accept", "image/webp,image/png,image/jpeg,image/*;q=0.8,*/*;q=0.1");
    if !source.referer.is_empty() {
        req = req.header("Origin", source.referer.trim_end_matches('/'));
    }
    let resp = req.send().map_err(|_| ())?;
    if !resp.status().is_success() {
        return Err(());
    }
    if resp.content_length().is_some_and(|len| len > MAX_COVER_BYTES as u64) {
        return Err(());
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if content_type.contains("text/") || content_type.contains("json") {
        return Err(());
    }
    let bytes = resp.bytes().map_err(|_| ())?.to_vec();
    if bytes.is_empty() || bytes.len() > MAX_COVER_BYTES || !cover_looks_like_image(&bytes) {
        return Err(());
    }
    Ok(bytes)
}

fn respond_cover_bytes(
    stream: &mut TcpStream,
    method: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    let mime = cover_mime(bytes);
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nAccept-Ranges: none\r\nCache-Control: public, max-age={COVER_CACHE_MAX_AGE_SECS}, immutable\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    stream.write_all(head.as_bytes())?;
    if method != "HEAD" {
        stream.write_all(bytes)?;
    }
    Ok(())
}

#[derive(Debug)]
struct SearchCacheEntry {
    at: Instant,
    songs: Vec<OnlineSong>,
}

static SEARCH_CACHE: OnceLock<Mutex<HashMap<String, SearchCacheEntry>>> = OnceLock::new();

fn search_cache() -> &'static Mutex<HashMap<String, SearchCacheEntry>> {
    SEARCH_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn normalize_search_query(query: &str) -> String {
    query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn search_cache_get(key: &str) -> Option<Vec<OnlineSong>> {
    let mut guard = search_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = guard.get(key) {
        if entry.at.elapsed() < SEARCH_CACHE_TTL {
            return Some(entry.songs.clone());
        }
        guard.remove(key);
    }
    None
}

fn search_cache_put(key: &str, songs: &[OnlineSong]) {
    let mut guard = search_cache().lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= SEARCH_CACHE_MAX_ENTRIES {
        guard.retain(|_, entry| entry.at.elapsed() < SEARCH_CACHE_TTL);
        if guard.len() >= SEARCH_CACHE_MAX_ENTRIES {
            guard.clear();
        }
    }
    guard.insert(
        key.to_string(),
        SearchCacheEntry {
            at: Instant::now(),
            songs: songs.to_vec(),
        },
    );
}

/// 把已注册的在线音频上游代理给本机 `<audio>`。
///
/// 在线平台 CDN 往往检查 Referer / UA，且浏览器直接跨域播放容易被 WebView 拦截；
/// 这里在启动器后端带正确请求头转发，支持 Range，因此在线歌曲无需下载就能播放和拖动进度。
fn handle_stream_proxy(
    stream: &mut TcpStream,
    source: &StreamSource,
    method: &str,
    range_header: Option<&str>,
    fallback_content_type: &str,
) -> std::io::Result<()> {
    let client = match reqwest::blocking::Client::builder()
        .user_agent(ONLINE_MUSIC_USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(600))
        .build()
    {
        Ok(c) => c,
        Err(_) => return respond_text(stream, 503, "Service Unavailable"),
    };
    let is_head = method == "HEAD";
    let method = if is_head {
        reqwest::Method::HEAD
    } else {
        reqwest::Method::GET
    };
    let mut req = client
        .request(method, &source.url)
        .header("Referer", &source.referer)
        .header("Accept", "*/*")
        .header("Accept-Encoding", "identity");
    if !source.referer.is_empty() {
        req = req.header("Origin", source.referer.trim_end_matches('/'));
    }
    if let Some(range) = range_header {
        req = req.header("Range", range);
    }
    let mut resp = match req.send() {
        Ok(r) => r,
        Err(_) => return respond_text(stream, 502, "Bad Gateway"),
    };
    let status = resp.status().as_u16();
    if !(status == 200 || status == 206 || status == 416) {
        return respond_text(stream, 502, "Bad Gateway");
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or(fallback_content_type)
        .to_string();
    let content_length = resp
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let content_range = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let reason = match status {
        200 => "OK",
        206 => "Partial Content",
        416 => "Range Not Satisfiable",
        _ => "OK",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nConnection: close\r\nCache-Control: no-store\r\n"
    );
    if let Some(len) = &content_length {
        head.push_str(&format!("Content-Length: {len}\r\n"));
    }
    if let Some(cr) = &content_range {
        head.push_str(&format!("Content-Range: {cr}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if is_head || status == 416 {
        return Ok(());
    }
    let mut io_buf = vec![0u8; 64 * 1024];
    loop {
        match resp.read(&mut io_buf) {
            Ok(0) => break,
            Ok(n) => {
                stream.write_all(&io_buf[..n])?;
            }
            Err(_) => break,
        }
    }
    Ok(())
}

fn handle_audio_client(mut stream: TcpStream) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 16 * 1024 {
            break;
        }
    }
    let req = String::from_utf8_lossy(&buf);
    let mut lines = req.split("\r\n");
    let first = lines.next().unwrap_or("");
    let header_lines: Vec<&str> = lines.collect();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if method != "GET" && method != "HEAD" {
        return respond_text(&mut stream, 405, "Method Not Allowed");
    }
    let Some(server) = audio_server() else {
        return respond_text(&mut stream, 503, "Service Unavailable");
    };
    let range_header = header_value(&header_lines, "range").map(str::to_string);

    // 在线封面代理：/cover/<token>/<url hash>。优先读磁盘缓存，未命中再拉上游并落盘。
    if let Some(rest) = target.strip_prefix("/cover/") {
        let (token, key) = rest.split_once('/').unwrap_or(("", ""));
        if token.is_empty() || token != server.token {
            return respond_text(&mut stream, 403, "Forbidden");
        }
        let Some(source) = server.cover_source(key) else {
            return respond_text(&mut stream, 404, "Not Found");
        };
        let cache_key = cover_cache_key(&source.url);
        if let Some(bytes) = read_cached_cover(&cache_key) {
            return respond_cover_bytes(&mut stream, method, &bytes);
        }
        let Ok(bytes) = fetch_upstream_cover(&source) else {
            return respond_text(&mut stream, 502, "Bad Gateway");
        };
        write_cached_cover(&cache_key, &bytes);
        return respond_cover_bytes(&mut stream, method, &bytes);
    }

    // 在线音频代理：/stream/<token>/<随机 key>，只能访问后端注册过的上游地址。
    if let Some(rest) = target.strip_prefix("/stream/") {
        let (token, key) = rest.split_once('/').unwrap_or(("", ""));
        if token.is_empty() || token != server.token {
            return respond_text(&mut stream, 403, "Forbidden");
        }
        let Some(source) = server.stream_source(key) else {
            return respond_text(&mut stream, 404, "Not Found");
        };
        return handle_stream_proxy(
            &mut stream,
            &source,
            method,
            range_header.as_deref(),
            "audio/mpeg",
        );
    }

    let Some(rest) = target.strip_prefix("/audio/") else {
        return respond_text(&mut stream, 404, "Not Found");
    };
    let (token, hex_path) = rest.split_once('/').unwrap_or(("", ""));
    if token.is_empty() || token != server.token {
        return respond_text(&mut stream, 403, "Forbidden");
    }
    let Some(path) = hex::decode(hex_path)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .map(PathBuf::from)
    else {
        return respond_text(&mut stream, 400, "Bad Request");
    };
    let Ok(canon) = fs::canonicalize(&path) else {
        return respond_text(&mut stream, 404, "Not Found");
    };
    if !is_audio_path(&canon) || !server.is_allowed(&canon) {
        return respond_text(&mut stream, 403, "Forbidden");
    }
    let Ok(meta) = fs::metadata(&canon) else {
        return respond_text(&mut stream, 404, "Not Found");
    };
    let total = meta.len();
    if total == 0 {
        return respond_text(&mut stream, 404, "Not Found");
    }
    let (start, end, partial) = match parse_range(range_header.as_deref(), total) {
        Some((s, e)) => (s, e, true),
        None if range_header.is_some() => {
            let resp = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            return stream.write_all(resp.as_bytes());
        }
        None => (0, total - 1, false),
    };
    let len = end - start + 1;
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nConnection: close\r\nCache-Control: no-store\r\n",
        if partial { 206 } else { 200 },
        if partial { "Partial Content" } else { "OK" },
        audio_mime(&canon)
    );
    if partial {
        head.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if method == "HEAD" {
        return Ok(());
    }
    let mut file = fs::File::open(&canon)?;
    file.seek(SeekFrom::Start(start))?;
    let mut remaining = len;
    let mut io_buf = vec![0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(io_buf.len() as u64) as usize;
        let n = file.read(&mut io_buf[..want])?;
        if n == 0 {
            break;
        }
        stream.write_all(&io_buf[..n])?;
        remaining -= n as u64;
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicFolderInfo {
    pub dir: String,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicTrack {
    pub path: String,
    pub file_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub has_lyrics: bool,
    /// lrc / embedded / 空
    pub lyrics_source: String,
    pub ext: String,
    /// 本机音乐流媒体地址（仅 127.0.0.1，带随机令牌）
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicLibrary {
    pub dir: String,
    pub is_default: bool,
    pub exists: bool,
    pub tracks: Vec<MusicTrack>,
    pub truncated: bool,
}

/// 在线搜歌结果条目（网易云 / 酷我 / 酷狗统一结构）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineSong {
    /// netease / kuwo / kugou
    pub platform: String,
    /// 平台内歌曲 ID（酷狗为 hash）
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    /// 专辑封面地址（网易云/酷我提供；没有时为空字符串）。
    #[serde(default)]
    pub cover: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicDownloadResult {
    pub path: String,
    pub file_name: String,
    /// 是否顺便保存了同名 .lrc 歌词。
    pub lyrics_saved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    pub time_ms: Option<u64>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MusicLyrics {
    /// lrc / embedded / online / none
    pub source: String,
    pub synced: bool,
    pub lines: Vec<LyricLine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// 系统音乐文件夹（Linux 走 XDG MUSIC，macOS 为 ~/Music，Windows 为「音乐」已知文件夹）。
pub fn system_music_dir() -> PathBuf {
    dirs::audio_dir()
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| dirs::home_dir().map(|h| h.join("Music")))
        .unwrap_or_else(|| PathBuf::from("Music"))
}

fn expand_tilde(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(raw));
    }
    if let (Some(rest), Some(home)) = (
        raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")),
        dirs::home_dir(),
    ) {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

/// 解析实际使用的音乐目录：传入 dir > 配置里的 music_dir > 系统音乐文件夹。
fn resolve_music_dir(raw: Option<&str>) -> PathBuf {
    if let Some(custom) = raw.map(str::trim).filter(|s| !s.is_empty()) {
        return expand_tilde(custom);
    }
    let cfg = crate::config::load();
    let custom = cfg.music_dir.trim();
    if !custom.is_empty() {
        return expand_tilde(custom);
    }
    system_music_dir()
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    norm(a) == norm(b)
}

fn is_audio_path(path: &Path) -> bool {
    path.extension()
        .map(|e| {
            let ext = e.to_string_lossy().to_lowercase();
            AUDIO_EXTS.iter().any(|a| *a == ext)
        })
        .unwrap_or(false)
}

/// 给前端展示的默认音乐文件夹。
#[tauri::command]
pub fn music_default_dir() -> MusicFolderInfo {
    let dir = system_music_dir();
    MusicFolderInfo {
        exists: dir.is_dir(),
        dir: dir.to_string_lossy().to_string(),
    }
}

/// 扫描音乐库。`dir` 为空时读取配置里的自定义目录，再回落到系统音乐文件夹。
#[tauri::command]
pub async fn music_scan(
    app: tauri::AppHandle,
    dir: Option<String>,
) -> Result<MusicLibrary, String> {
    let _ = app;
    let resolved = resolve_music_dir(dir.as_deref());
    let is_default = same_path(&resolved, &system_music_dir());
    if let Some(server) = audio_server() {
        server.allow_root(&resolved);
    }
    let display = resolved.to_string_lossy().to_string();
    tauri::async_runtime::spawn_blocking(move || scan_dir(&resolved, &display, is_default))
        .await
        .map_err(|e| format!("音乐扫描失败：{e}"))?
}

fn scan_dir(dir: &Path, display: &str, is_default: bool) -> Result<MusicLibrary, String> {
    let mut library = MusicLibrary {
        dir: display.to_string(),
        is_default,
        exists: dir.is_dir(),
        tracks: Vec::new(),
        truncated: false,
    };
    if !dir.exists() {
        return Ok(library);
    }
    if !dir.is_dir() {
        return Err(format!("音乐目录不是文件夹：{display}"));
    }

    let mut files: Vec<PathBuf> = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    'walk: while let Some((current, depth)) = stack.pop() {
        let Ok(reader) = fs::read_dir(&current) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = reader.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if meta.is_file() && is_audio_path(&path) {
                if files.len() >= MAX_TRACKS {
                    library.truncated = true;
                    break 'walk;
                }
                files.push(path);
            }
        }
    }
    files.sort_by_key(|p| p.to_string_lossy().to_lowercase());

    for path in files {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let stem = path
            .file_stem()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| file_name.clone());
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let parent_album = path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let meta = read_track_meta(&path);
        let (fallback_title, fallback_artist) = split_stem_artist(&stem);

        let lrc = find_lrc(&path);
        let (has_lyrics, lyrics_source) = if lrc.is_some() {
            (true, "lrc".to_string())
        } else if meta.has_embedded_lyrics {
            (true, "embedded".to_string())
        } else {
            (false, String::new())
        };

        let url = audio_server()
            .map(|server| {
                let canon = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                server.track_url(&canon)
            })
            .unwrap_or_default();
        library.tracks.push(MusicTrack {
            path: path.to_string_lossy().to_string(),
            file_name,
            title: meta.title.unwrap_or(fallback_title),
            artist: meta.artist.unwrap_or(fallback_artist),
            album: meta.album.unwrap_or(parent_album),
            duration_ms: meta.duration_ms,
            has_lyrics,
            lyrics_source,
            ext,
            url,
        });
    }
    Ok(library)
}

/// 无标签文件回退：把「歌手 - 歌名」拆成歌手与标题，避免整段都显示成标题。
fn split_stem_artist(stem: &str) -> (String, String) {
    if let Some((artist, title)) = stem.split_once(" - ") {
        let artist = artist.trim();
        let title = title.trim();
        if !artist.is_empty() && !title.is_empty() {
            return (title.to_string(), artist.to_string());
        }
    }
    (stem.to_string(), String::new())
}

#[derive(Default)]
struct TrackMeta {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration_ms: u64,
    has_embedded_lyrics: bool,
}

fn read_track_meta(path: &Path) -> TrackMeta {
    let mut info = TrackMeta::default();
    let Ok(tagged) = lofty::read_from_path(path) else {
        return info;
    };
    info.duration_ms = tagged.properties().duration().as_millis() as u64;
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return info;
    };
    info.title = tag_string(tag, &[ItemKey::TrackTitle]);
    info.artist = tag_string(tag, &[ItemKey::TrackArtist, ItemKey::AlbumArtist]);
    info.album = tag_string(tag, &[ItemKey::AlbumTitle]);
    info.has_embedded_lyrics = tag_string(tag, &[ItemKey::Lyrics, ItemKey::UnsyncLyrics])
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    info
}

fn tag_string(tag: &Tag, keys: &[ItemKey]) -> Option<String> {
    for key in keys {
        if let Some(value) = tag.get_string(*key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// 找与音频同目录、同名的 `.lrc`（扩展名与文件名比较不区分大小写）。
fn find_lrc(audio: &Path) -> Option<PathBuf> {
    let parent = audio.parent()?;
    let stem = audio.file_stem()?.to_string_lossy().to_lowercase();
    let reader = fs::read_dir(parent).ok()?;
    for entry in reader.flatten() {
        let path = entry.path();
        let is_lrc = path
            .extension()
            .map(|e| e.to_string_lossy().eq_ignore_ascii_case("lrc"))
            .unwrap_or(false);
        if !is_lrc || !path.is_file() {
            continue;
        }
        let file_stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if file_stem == stem {
            return Some(path);
        }
    }
    None
}

fn read_lrc_file(lrc: &Path) -> Option<MusicLyrics> {
    let meta = fs::metadata(lrc).ok()?;
    if meta.len() > MAX_LRC_BYTES {
        return None;
    }
    let bytes = fs::read(lrc).ok()?;
    let parsed = parse_lyrics(&decode_text(&bytes), "lrc");
    (!parsed.lines.is_empty()).then_some(parsed)
}

fn read_embedded_lyrics(audio: &Path) -> Option<MusicLyrics> {
    let tagged = lofty::read_from_path(audio).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    for key in [ItemKey::Lyrics, ItemKey::UnsyncLyrics] {
        let Some(text) = tag.get_string(key) else { continue };
        if text.trim().is_empty() || text.len() > MAX_EMBEDDED_LYRICS_BYTES {
            continue;
        }
        let parsed = parse_lyrics(text, "embedded");
        if !parsed.lines.is_empty() {
            return Some(parsed);
        }
    }
    None
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibItem {
    #[allow(dead_code)]
    id: u64,
    track_name: Option<String>,
    artist_name: Option<String>,
    album_name: Option<String>,
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

/// 在线歌词缓存目录（LRCLIB 搜到的歌词按 文件路径+大小+修改时间 缓存为 JSON）。
fn online_lyrics_cache_dir() -> PathBuf {
    let dir = crate::paths::root_dir().join("music_lyrics");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn online_lyrics_cache_key(audio: &Path) -> String {
    let mut hasher = Sha1::new();
    hasher.update(audio.to_string_lossy().as_bytes());
    if let Ok(meta) = fs::metadata(audio) {
        hasher.update(meta.len().to_le_bytes());
        let since = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok());
        if let Some(since) = since {
            hasher.update(since.as_nanos().to_le_bytes());
        }
    }
    hex::encode(hasher.finalize())
}

fn normalize_match_text(value: &str) -> String {
    let mut out = String::new();
    for c in value.to_lowercase().chars() {
        if c.is_alphanumeric() || c > '\u{7f}' {
            out.push(c);
        } else if (c.is_whitespace() || c == '-' || c == '_') && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim().to_string()
}

fn artist_matches(track_artist: &str, candidate: &str) -> bool {
    let track = track_artist.to_lowercase();
    let cand = candidate.to_lowercase();
    if track.is_empty() || cand.is_empty() {
        return false;
    }
    if track.contains(&cand) || cand.contains(&track) {
        return true;
    }
    let tokens = |s: &str| -> Vec<String> {
        s.split([',', '&', ';', '/', '、', '，'])
            .flat_map(|part| part.split("feat.").map(|p| p.to_string()).collect::<Vec<_>>())
            .map(|p| p.trim().to_string())
            .filter(|p| p.len() >= 2)
            .collect()
    };
    let a = tokens(&track);
    let b = tokens(&cand);
    a.iter().any(|x| b.iter().any(|y| x == y || x.contains(y) || y.contains(x)))
}

/// 从 LRCLIB 搜索结果中挑选最匹配当前歌曲的一条，转换为统一歌词结构。
fn pick_online_lyrics(
    items: &[LrclibItem],
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> Option<MusicLyrics> {
    let title_norm = normalize_match_text(title);
    let album_norm = normalize_match_text(album);
    let mut best: Option<(i32, MusicLyrics)> = None;
    for item in items {
        if item.instrumental {
            continue;
        }
        let cand_title_raw = item.track_name.as_deref().unwrap_or("");
        let cand_title = normalize_match_text(cand_title_raw);
        let cand_artist = item.artist_name.as_deref().unwrap_or("");
        let cand_album = item.album_name.as_deref().unwrap_or("");
        let mut score = 0i32;
        let title_exact = !title_norm.is_empty() && cand_title == title_norm;
        let title_related = title_exact
            || (!title_norm.is_empty()
                && !cand_title.is_empty()
                && (cand_title.contains(&title_norm) || title_norm.contains(&cand_title)));
        if title_exact {
            score += 24;
        } else if title_related {
            score += 12;
        } else if !title_norm.is_empty() {
            continue;
        }
        if artist_matches(artist, cand_artist) {
            score += 16;
        }
        if !album_norm.is_empty() && normalize_match_text(cand_album) == album_norm {
            score += 8;
        }
        if let Some(d) = item.duration
            && duration_sec > 0.0
            && d > 0.0
        {
            let diff = (d - duration_sec).abs();
            if diff <= 2.5 {
                score += 24;
            } else if diff <= 5.0 {
                score += 14;
            } else if diff <= 10.0 {
                score += 4;
            } else if diff > 20.0 {
                score -= 16;
            }
        }
        let synced_text = item
            .synced_lyrics
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let plain_text = item
            .plain_lyrics
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if synced_text.is_some() {
            score += 10;
        } else if plain_text.is_none() {
            continue;
        }
        let Some(mut parsed) = synced_text
            .and_then(|text| {
                let p = parse_lyrics(text, "online");
                (!p.lines.is_empty()).then_some(p)
            })
            .or_else(|| {
                plain_text.and_then(|text| {
                    let p = parse_lyrics(text, "online");
                    (!p.lines.is_empty()).then_some(p)
                })
            })
        else {
            continue;
        };
        if parsed.title.is_none() {
            parsed.title = Some(cand_title_raw.trim().to_string());
        }
        if parsed.artist.is_none() {
            parsed.artist = Some(cand_artist.trim().to_string());
        }
        if parsed.album.is_none() {
            parsed.album = Some(cand_album.trim().to_string());
        }
        if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
            best = Some((score, parsed));
        }
    }
    best.map(|(_, lyrics)| lyrics)
}

/// 按歌名 / 歌手 / 专辑 / 时长联网搜索 LRCLIB 公开歌词库并挑选最匹配的一条。
async fn fetch_lyrics_from_lrclib(
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> Option<MusicLyrics> {
    if title.trim().is_empty() {
        return None;
    }
    let client = reqwest::Client::builder()
        .user_agent(LRCLIB_USER_AGENT)
        .timeout(ONLINE_LYRICS_TIMEOUT)
        .connect_timeout(Duration::from_secs(4))
        .build()
        .ok()?;
    let mut items: Vec<LrclibItem> = Vec::new();
    if !artist.trim().is_empty()
        && let Ok(resp) = client
            .get(LRCLIB_SEARCH_URL)
            .query(&[
                ("track_name", title),
                ("artist_name", artist),
            ])
            .send()
            .await
        && resp.status().is_success()
    {
        items = resp.json().await.unwrap_or_default();
    }
    if items.is_empty()
        && let Ok(resp) = client
            .get(LRCLIB_SEARCH_URL)
            .query(&[("track_name", title)])
            .send()
            .await
        && resp.status().is_success()
    {
        items = resp.json().await.unwrap_or_default();
    }
    pick_online_lyrics(&items, title, artist, album, duration_sec)
}

/// 本地没有歌词时联网搜索 LRCLIB 公开歌词库，并把结果缓存到启动器数据目录。
async fn fetch_online_lyrics(audio: &Path) -> Option<MusicLyrics> {
    let cache_file = online_lyrics_cache_dir().join(format!("{}.json", online_lyrics_cache_key(audio)));
    if let Ok(text) = fs::read_to_string(&cache_file)
        && let Ok(parsed) = serde_json::from_str::<MusicLyrics>(&text)
        && parsed.source == "online"
        && !parsed.lines.is_empty()
    {
        return Some(parsed);
    }
    let track = read_track_meta(audio);
    let stem = audio
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let (fallback_title, fallback_artist) = split_stem_artist(&stem);
    let title = track
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(fallback_title);
    if title.trim().is_empty() {
        return None;
    }
    let artist = track.artist.clone().unwrap_or(fallback_artist);
    let album = track.album.clone().unwrap_or_default();
    let duration_sec = track.duration_ms as f64 / 1000.0;
    let parsed = fetch_lyrics_from_lrclib(&title, &artist, &album, duration_sec).await?;
    if let Ok(json) = serde_json::to_string(&parsed) {
        let _ = fs::write(&cache_file, json);
    }
    Some(parsed)
}

/// 把歌词写成与音频同名的 `.lrc`（同步歌词带时间戳，纯文本歌词按行写入）。
fn write_lrc_for_audio(audio: &Path, lyrics: &MusicLyrics) -> std::io::Result<()> {
    let mut out = String::new();
    if lyrics.synced {
        for line in &lyrics.lines {
            if let Some(ms) = line.time_ms {
                let minutes = ms / 60_000;
                let seconds = (ms % 60_000) / 1000;
                let centis = (ms % 1000) / 10;
                out.push_str(&format!(
                    "[{:02}:{:02}.{:02}]{}\n",
                    minutes, seconds, centis, line.text
                ));
            }
        }
    } else {
        for line in &lyrics.lines {
            out.push_str(&line.text);
            out.push('\n');
        }
    }
    if out.trim().is_empty() {
        return Ok(());
    }
    fs::write(audio.with_extension("lrc"), out)
}

/// 读取歌曲歌词：优先同目录同名 `.lrc`，其次音频标签里的内嵌歌词，最后联网匹配在线歌词。
#[tauri::command]
pub async fn music_lyrics(path: String) -> Result<MusicLyrics, String> {
    let audio = PathBuf::from(&path);
    if !audio.is_file() {
        return Err("歌曲文件不存在".into());
    }
    let audio_local = audio.clone();
    let local = tauri::async_runtime::spawn_blocking(move || {
        if let Some(parsed) = find_lrc(&audio_local).and_then(|lrc| read_lrc_file(&lrc)) {
            return Some(parsed);
        }
        read_embedded_lyrics(&audio_local)
    })
    .await
    .ok()
    .flatten();
    if let Some(parsed) = local {
        return Ok(parsed);
    }
    if let Some(parsed) = fetch_online_lyrics(&audio).await {
        return Ok(parsed);
    }
    Ok(MusicLyrics {
        source: "none".into(),
        ..Default::default()
    })
}

/// 懒加载歌曲内嵌封面，返回 data URL；没有封面返回 None。
#[tauri::command]
pub fn music_cover(path: String) -> Result<Option<String>, String> {
    let audio = PathBuf::from(&path);
    if !audio.is_file() {
        return Err("歌曲文件不存在".into());
    }
    let Ok(tagged) = lofty::read_from_path(&audio) else {
        return Ok(None);
    };
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return Ok(None);
    };
    let Some(picture) = tag.pictures().first() else {
        return Ok(None);
    };
    let data = picture.data();
    if data.is_empty() || data.len() > MAX_COVER_BYTES {
        return Ok(None);
    }
    let mime = sniff_image_mime(data)
        .or_else(|| {
            picture
                .mime_type()
                .map(|m| m.as_str().to_string())
                .filter(|m| m.starts_with("image/"))
        })
        .unwrap_or_else(|| "image/jpeg".into());
    let encoded = base64::engine::general_purpose::STANDARD.encode(data);
    Ok(Some(format!("data:{mime};base64,{encoded}")))
}

/* ---------------- 在线搜歌与下载 ---------------- */

fn online_music_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(ONLINE_MUSIC_USER_AGENT)
        .timeout(ONLINE_MUSIC_TIMEOUT)
        .connect_timeout(Duration::from_secs(6))
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))
}

fn online_error_text(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        "请求超时".into()
    } else if err.is_connect() {
        "网络连接失败".into()
    } else {
        err.to_string()
    }
}

fn normalize_platform(platform: &str) -> Result<&'static str, String> {
    match platform.trim().to_ascii_lowercase().as_str() {
        "netease" | "163" | "wangyiyun" => Ok("netease"),
        "kuwo" => Ok("kuwo"),
        "kugou" => Ok("kugou"),
        _ => Err("不支持的平台，请选择网易云音乐、酷我音乐或酷狗音乐".into()),
    }
}

fn clean_online_text(raw: &str) -> String {
    raw.replace("\\\\u0026", "&")
        .replace("\\u0026", "&")
        .replace("&nbsp;", " ")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn value_id(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn value_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => clean_online_text(s),
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// 网易云搜索的失败类型：风控类错误（-462 / HTTP 403 / 429 等）允许上层自动回退到酷我/酷狗。
#[derive(Debug)]
enum SearchFailure {
    Risk(String),
    Other(String),
}

impl SearchFailure {
    fn into_message(self) -> String {
        match self {
            Self::Risk(msg) | Self::Other(msg) => msg,
        }
    }
}

async fn search_netease_music(
    client: &reqwest::Client,
    query: &str,
) -> Result<Vec<OnlineSong>, SearchFailure> {
    let mut request = client
        .post(NETEASE_SEARCH_URL)
        .header("Referer", "https://music.163.com/");
    if let Some(cookie) = netease_cookie_header() {
        request = request.header("Cookie", cookie);
    }
    let resp = request
        .form(&[
            ("s", query),
            ("type", "1"),
            ("limit", "20"),
            ("offset", "0"),
        ])
        .send()
        .await
        .map_err(|e| SearchFailure::Other(format!("网易云音乐搜索失败：{}", online_error_text(&e))))?;
    let status = resp.status();
    if !status.is_success() {
        let msg = format!("网易云音乐搜索失败（HTTP {}）", status.as_u16());
        return Err(if matches!(status.as_u16(), 403 | 429) {
            SearchFailure::Risk(msg)
        } else {
            SearchFailure::Other(msg)
        });
    }
    let value: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| SearchFailure::Other(format!("网易云音乐返回数据无法解析：{e}")))?;
    if let Some(code) = value
        .get("code")
        .and_then(|v| v.as_i64())
        .filter(|code| *code != 200 && *code != 0)
    {
        let api_msg = value
            .get("msg")
            .or_else(|| value.get("message"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let suffix = if api_msg.is_empty() {
            String::new()
        } else {
            format!("：{api_msg}")
        };
        let msg = format!("网易云音乐搜索返回 code {code}{suffix}");
        return Err(if is_netease_risk_code(code) {
            SearchFailure::Risk(msg)
        } else {
            SearchFailure::Other(msg)
        });
    }
    let Some(songs) = value
        .pointer("/result/songs")
        .and_then(|v| v.as_array())
    else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for song in songs {
        let Some(id) = song.get("id").and_then(value_id) else {
            continue;
        };
        let title = song
            .get("name")
            .and_then(|v| v.as_str())
            .map(clean_online_text)
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let artist = song
            .get("ar")
            .or_else(|| song.get("artists"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                    .map(clean_online_text)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .unwrap_or_default();
        let album = song
            .pointer("/al/name")
            .or_else(|| song.pointer("/album/name"))
            .and_then(|v| v.as_str())
            .map(clean_online_text)
            .unwrap_or_default();
        let duration_ms = song
            .get("dt")
            .or_else(|| song.get("duration"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let cover = song
            .pointer("/al/picUrl")
            .or_else(|| song.pointer("/album/picUrl"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .replace("http://", "https://");
        out.push(OnlineSong {
            platform: "netease".into(),
            id,
            title,
            artist,
            album,
            duration_ms,
            cover,
        });
    }
    Ok(out)
}

async fn search_kuwo_music(
    client: &reqwest::Client,
    query: &str,
) -> Result<Vec<OnlineSong>, String> {
    let resp = client
        .get(KUWO_SEARCH_URL)
        .header("Referer", "https://www.kuwo.cn/")
        .query(&[
            ("all", query),
            ("ft", "music"),
            ("itemset", "web_2013"),
            ("client", "kt"),
            ("pn", "0"),
            ("rn", "20"),
            ("rformat", "json"),
            ("encoding", "utf8"),
        ])
        .send()
        .await
        .map_err(|e| format!("酷我音乐搜索失败：{}", online_error_text(&e)))?;
    if !resp.status().is_success() {
        return Err(format!(
            "酷我音乐搜索失败（HTTP {}）",
            resp.status().as_u16()
        ));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取酷我音乐结果失败：{e}"))?;
    // 酷我旧接口返回的是单引号“类 JSON”，键和值里没有未转义的引号，替换后即可按 JSON 解析。
    let normalized = text.replace('\'', "\"");
    let value: serde_json::Value = serde_json::from_str(&normalized)
        .map_err(|_| "酷我音乐返回数据无法解析".to_string())?;
    let Some(list) = value.get("abslist").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in list {
        let id = item
            .get("MUSICRID")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().trim_start_matches("MUSIC_").to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| item.get("DC_TARGETID").and_then(value_id));
        let Some(id) = id else {
            continue;
        };
        let title = item
            .get("NAME")
            .or_else(|| item.get("SONGNAME"))
            .map(value_string)
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let artist = item
            .get("ARTIST")
            .map(value_string)
            .unwrap_or_default();
        let album = item
            .get("ALBUM")
            .map(value_string)
            .unwrap_or_default();
        let duration_sec = item
            .get("DURATION")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
            })
            .unwrap_or(0);
        let pic_path = item
            .get("web_albumpic_short")
            .map(value_string)
            .unwrap_or_default();
        let cover = if pic_path.starts_with("http") {
            pic_path
        } else if pic_path.is_empty() {
            String::new()
        } else {
            format!("https://img4.kuwo.cn/star/albumcover/{}", pic_path.trim_start_matches('/'))
        };
        out.push(OnlineSong {
            platform: "kuwo".into(),
            id,
            title,
            artist,
            album,
            duration_ms: duration_sec.saturating_mul(1000),
            cover,
        });
    }
    Ok(out)
}

async fn search_kugou_music(
    client: &reqwest::Client,
    query: &str,
) -> Result<Vec<OnlineSong>, String> {
    let resp = client
        .get(KUGOU_SEARCH_URL)
        .query(&[
            ("format", "json"),
            ("keyword", query),
            ("page", "1"),
            ("pagesize", "20"),
            ("showtype", "1"),
        ])
        .send()
        .await
        .map_err(|e| format!("酷狗音乐搜索失败：{}", online_error_text(&e)))?;
    if !resp.status().is_success() {
        return Err(format!(
            "酷狗音乐搜索失败（HTTP {}）",
            resp.status().as_u16()
        ));
    }
    let value: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("酷狗音乐返回数据无法解析：{e}"))?;
    let Some(list) = value.pointer("/data/info").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in list {
        let Some(id) = item.get("hash").and_then(value_id) else {
            continue;
        };
        let mut title = item
            .get("songname")
            .map(value_string)
            .unwrap_or_default();
        let mut artist = item
            .get("singername")
            .map(value_string)
            .unwrap_or_default();
        if title.is_empty() {
            let filename = item
                .get("filename")
                .map(value_string)
                .unwrap_or_default();
            let (t, a) = split_stem_artist(&filename);
            title = t;
            if artist.is_empty() {
                artist = a;
            }
        }
        if title.is_empty() {
            continue;
        }
        let album = item
            .get("album_name")
            .map(value_string)
            .unwrap_or_default();
        let duration_sec = item
            .get("duration")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
            })
            .unwrap_or(0);
        let cover = item
            .get("Image")
            .or_else(|| item.get("image"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .replace("http://", "https://");
        out.push(OnlineSong {
            platform: "kugou".into(),
            id,
            title,
            artist,
            album,
            duration_ms: duration_sec.saturating_mul(1000),
            cover,
        });
    }
    Ok(out)
}

/// 给搜索结果里的每首歌挂上本机封面代理地址（按歌曲实际平台决定 Referer 与缩略图参数，
/// 这样网易云风控回退到酷我/酷狗后封面也能正常加载）。
fn attach_song_covers(songs: &mut [OnlineSong]) {
    let Some(server) = audio_server() else {
        return;
    };
    for song in songs {
        let referer = match song.platform.as_str() {
            "netease" => "https://music.163.com/",
            "kuwo" => "https://www.kuwo.cn/",
            _ => "https://www.kugou.com/",
        };
        let cover = cover_thumbnail_url(&song.platform, &song.cover);
        if cover.starts_with("http://") || cover.starts_with("https://") {
            song.cover = server.register_cover(cover, referer);
        }
    }
}

/// 在线搜索歌曲。`platform` 可选 `netease`（网易云）/ `kuwo`（酷我）/ `kugou`（酷狗）。
#[tauri::command]
pub async fn music_search_online(
    platform: String,
    query: String,
) -> Result<Vec<OnlineSong>, String> {
    let platform = normalize_platform(&platform)?;
    let query = query.trim();
    if query.is_empty() {
        return Err("请先输入歌曲名、歌手或专辑".into());
    }
    let cache_key = format!("{}|{}", platform, normalize_search_query(query));
    if let Some(hit) = search_cache_get(&cache_key) {
        let mut songs = hit;
        attach_song_covers(&mut songs);
        return Ok(songs);
    }
    let client = online_music_client()?;
    let mut songs = match platform {
        "netease" => match search_netease_music(&client, query).await {
            Ok(songs) => songs,
            Err(SearchFailure::Risk(risk_msg)) => {
                // 网易云风控（如 code -462）时不做连续重试，自动回退到酷我，再试酷狗。
                let mut fallback = search_kuwo_music(&client, query)
                    .await
                    .ok()
                    .filter(|list| !list.is_empty());
                if fallback.is_none() {
                    fallback = search_kugou_music(&client, query)
                        .await
                        .ok()
                        .filter(|list| !list.is_empty());
                }
                match fallback {
                    Some(list) => list,
                    None => return Err(risk_msg),
                }
            }
            Err(err) => return Err(err.into_message()),
        },
        "kuwo" => search_kuwo_music(&client, query).await?,
        "kugou" => search_kugou_music(&client, query).await?,
        _ => return Err("不支持的平台".into()),
    };
    search_cache_put(&cache_key, &songs);
    // 封面也走本机代理：WebView 直接加载 CDN 图片可能因防盗链/TLS/跨域裂图。
    attach_song_covers(&mut songs);
    Ok(songs)
}

/* ---------------- 在线播放流、音乐账号与在线歌词 ---------------- */

const NETEASE_QR_KEY_URL: &str = "https://music.163.com/api/login/qrcode/unikey";
const NETEASE_QR_POLL_URL: &str = "https://music.163.com/api/login/qrcode/client/login";
const NETEASE_ACCOUNT_URL: &str = "https://music.163.com/api/w/nuser/account/get";
const NETEASE_LYRIC_URL: &str = "https://music.163.com/api/song/lyric";
const KUWO_LYRIC_URL: &str = "https://m.kuwo.cn/newh5/singles/songinfoandlrc";
const ACCOUNT_FILE_NAME: &str = "music_account.json";

/// 本机保存的音乐账号（目前支持网易云音乐扫码登录）。
/// Cookie 使用启动器统一的 AES-256-GCM 本机加密保存，不写明文。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredMusicAccount {
    #[serde(default)]
    platform: String,
    #[serde(default)]
    cookie_enc: String,
    #[serde(default)]
    user_id: u64,
    #[serde(default)]
    nickname: String,
    #[serde(default)]
    avatar_url: String,
    #[serde(default)]
    vip_type: u32,
}

/// 返回给前端的音乐账号状态（不含 Cookie）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicAccountStatus {
    pub logged_in: bool,
    pub platform: String,
    pub user_id: u64,
    pub nickname: String,
    pub avatar_url: String,
    pub vip_type: u32,
}

impl MusicAccountStatus {
    fn logged_out() -> Self {
        Self {
            logged_in: false,
            platform: "netease".into(),
            user_id: 0,
            nickname: String::new(),
            avatar_url: String::new(),
            vip_type: 0,
        }
    }
}

/// 发起扫码登录时返回的二维码信息。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicQrLogin {
    /// 当前二维码会话 key，轮询时需要带回。
    pub key: String,
    /// 二维码里的登录地址（排查问题用）。
    pub url: String,
    /// `data:image/svg+xml;base64,...`，可直接放进 `<img src>`。
    pub qr_data_url: String,
}

/// 扫码轮询结果：status 为 waiting / scanned / confirmed / expired / error。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicQrPoll {
    pub status: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<MusicAccountStatus>,
}

fn account_file_path() -> PathBuf {
    crate::paths::root_dir().join(ACCOUNT_FILE_NAME)
}

fn load_stored_account() -> Option<StoredMusicAccount> {
    let text = fs::read_to_string(account_file_path()).ok()?;
    let account: StoredMusicAccount = serde_json::from_str(&text).ok()?;
    if account.platform != "netease" || account.cookie_enc.trim().is_empty() {
        return None;
    }
    Some(account)
}

fn stored_account_cookie(account: &StoredMusicAccount) -> Option<String> {
    crate::secret::decrypt(&account.cookie_enc)
        .ok()
        .map(|c| c.replace(['\r', '\n'], ""))
        .filter(|c| !c.trim().is_empty())
}

fn save_stored_account(account: &StoredMusicAccount) -> Result<(), String> {
    let path = account_file_path();
    let text = serde_json::to_string_pretty(account).map_err(|e| format!("保存音乐账号失败：{e}"))?;
    fs::write(&path, text).map_err(|e| format!("保存音乐账号失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn account_status_from_stored(account: &StoredMusicAccount) -> MusicAccountStatus {
    MusicAccountStatus {
        logged_in: stored_account_cookie(account).is_some(),
        platform: "netease".into(),
        user_id: account.user_id,
        nickname: account.nickname.clone(),
        avatar_url: account.avatar_url.clone(),
        vip_type: account.vip_type,
    }
}

/// 请求网易云接口时统一附带的账号 Cookie：未登录时返回 None。
///
/// 注意：不能凭空塞 `Cookie: os=pc`，否则网易云风控会返回 code -462
/// 「检测到您的网络环境存在风险」；平台参数只通过 query 里的 `os=pc` 传递。
fn netease_cookie_header() -> Option<String> {
    load_stored_account().and_then(|a| stored_account_cookie(&a))
}

fn httpsify(url: &str) -> String {
    let url = url.trim();
    if let Some(rest) = url.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

fn json_u64(value: Option<&serde_json::Value>) -> u64 {
    value
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        })
        .unwrap_or(0)
}

fn parse_netease_profile(
    value: &serde_json::Value,
    cookie_enc: String,
    prev: &StoredMusicAccount,
) -> StoredMusicAccount {
    let account = value.get("account");
    let profile = value.get("profile");
    let user_id = json_u64(profile.and_then(|p| p.get("userId")))
        .max(json_u64(account.and_then(|a| a.get("id"))));
    let nickname = profile
        .and_then(|p| p.get("nickname"))
        .or_else(|| account.and_then(|a| a.get("userName")))
        .and_then(|v| v.as_str())
        .map(clean_online_text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "网易云用户".to_string());
    let avatar_url = profile
        .and_then(|p| p.get("avatarUrl"))
        .and_then(|v| v.as_str())
        .map(httpsify)
        .unwrap_or_default();
    let vip_type = json_u64(profile.and_then(|p| p.get("vipType")))
        .max(json_u64(account.and_then(|a| a.get("vipType")))) as u32;
    StoredMusicAccount {
        platform: "netease".into(),
        cookie_enc,
        user_id,
        nickname,
        avatar_url,
        vip_type: vip_type.max(prev.vip_type),
    }
}

/// 读取当前音乐账号登录状态。
#[tauri::command]
pub fn music_account_status() -> MusicAccountStatus {
    match load_stored_account() {
        Some(account) if stored_account_cookie(&account).is_some() => account_status_from_stored(&account),
        _ => MusicAccountStatus::logged_out(),
    }
}

/// 退出当前音乐账号（清除本机保存的 Cookie）。
#[tauri::command]
pub fn music_account_logout() -> Result<(), String> {
    let path = account_file_path();
    if path.exists() {
        fs::remove_file(path).map_err(|e| format!("退出音乐账号失败：{e}"))?;
    }
    Ok(())
}

/// 生成网易云音乐扫码登录二维码。
#[tauri::command]
pub async fn music_account_qr_start() -> Result<MusicQrLogin, String> {
    let client = online_music_client()?;
    let resp = client
        .get(NETEASE_QR_KEY_URL)
        .header("Referer", "https://music.163.com/")
        .query(&[("type", "1"), ("os", "pc")])
        .send()
        .await
        .map_err(|e| format!("获取登录二维码失败：{}", online_error_text(&e)))?;
    if !resp.status().is_success() {
        return Err(format!("获取登录二维码失败（HTTP {}）", resp.status().as_u16()));
    }
    let value: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("登录二维码返回数据无法解析：{e}"))?;
    let key = value
        .get("unikey")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            let msg = value
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("没有返回二维码 key");
            format!("获取登录二维码失败：{msg}")
        })?;
    let url = format!("https://music.163.com/login?codekey={key}");
    let code = qrcode::QrCode::new(url.as_bytes())
        .map_err(|e| format!("生成登录二维码失败：{e}"))?;
    use qrcode::render::svg;
    let svg = code
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .quiet_zone(true)
        .dark_color(svg::Color("#111827"))
        .light_color(svg::Color("#ffffff"))
        .build();
    let encoded = base64::engine::general_purpose::STANDARD.encode(svg.as_bytes());
    Ok(MusicQrLogin {
        key,
        url,
        qr_data_url: format!("data:image/svg+xml;base64,{encoded}"),
    })
}

/// 轮询扫码状态：等待扫码(801) → 已扫码待确认(802) → 登录成功(803) → 过期(800)。
#[tauri::command]
pub async fn music_account_qr_poll(key: String) -> Result<MusicQrPoll, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("二维码 key 为空".into());
    }
    let client = online_music_client()?;
    let resp = client
        .get(NETEASE_QR_POLL_URL)
        .header("Referer", "https://music.163.com/")
        .query(&[("type", "1"), ("key", key), ("os", "pc")])
        .send()
        .await
        .map_err(|e| format!("查询扫码状态失败：{}", online_error_text(&e)))?;
    if !resp.status().is_success() {
        return Err(format!("查询扫码状态失败（HTTP {}）", resp.status().as_u16()));
    }
    let value: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("扫码状态返回数据无法解析：{e}"))?;
    let code = json_u64(value.get("code")) as u32;
    let message = value
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let waiting = |msg: &str| MusicQrPoll {
        status: "waiting".into(),
        message: msg.to_string(),
        account: None,
    };
    match code {
        800 => Ok(MusicQrPoll {
            status: "expired".into(),
            message: if message.is_empty() { "二维码已过期，请刷新".into() } else { message },
            account: None,
        }),
        801 => Ok(waiting("等待使用网易云音乐 App 扫码")),
        802 => Ok(MusicQrPoll {
            status: "scanned".into(),
            message: "已扫码，请在手机上点击确认登录".into(),
            account: None,
        }),
        803 => {
            let cookie = value
                .get("cookie")
                .and_then(|v| v.as_str())
                .map(|c| c.replace(['\r', '\n'], ""))
                .unwrap_or_default();
            if cookie.trim().is_empty() {
                return Ok(MusicQrPoll {
                    status: "error".into(),
                    message: "网易云没有返回登录凭据，请刷新二维码重试".into(),
                    account: None,
                });
            }
            let cookie_enc = crate::secret::encrypt(&cookie)
                .map_err(|e| format!("保存音乐账号失败：{e}"))?;
            let prev = load_stored_account().unwrap_or_default();
            let mut account = StoredMusicAccount {
                platform: "netease".into(),
                cookie_enc: cookie_enc.clone(),
                ..Default::default()
            };
            // 拉取昵称 / 头像；失败也保留登录状态，避免扫码成功后因资料接口临时异常而白扫。
            if let Ok(profile_resp) = client
                .get(NETEASE_ACCOUNT_URL)
                .header("Referer", "https://music.163.com/")
                .header("Cookie", cookie.as_str())
                .query(&[("os", "pc")])
                .send()
                .await
                && profile_resp.status().is_success()
                && let Ok(profile_value) = profile_resp.json::<serde_json::Value>().await
                && profile_value.get("code").and_then(|v| v.as_u64()) == Some(200)
            {
                account = parse_netease_profile(&profile_value, cookie_enc, &prev);
            }
            save_stored_account(&account)?;
            let status = account_status_from_stored(&account);
            Ok(MusicQrPoll {
                status: "confirmed".into(),
                message: "登录成功".into(),
                account: Some(status),
            })
        }
        _ => Ok(MusicQrPoll {
            status: "error".into(),
            message: if message.is_empty() { format!("扫码登录失败（code {code}）") } else { message },
            account: None,
        }),
    }
}

/// 在线歌曲可播放地址：返回带随机 key 的本机代理 URL（不需要先下载）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineStreamInfo {
    pub url: String,
    pub platform: String,
    pub id: String,
}

/// 解析在线歌曲流并注册到本机代理，`<audio>` 直接播放这个本机地址即可。
///
/// 在线歌曲不会写入音乐文件夹；只有用户点「下载」时才落盘。
#[tauri::command]
pub async fn music_stream_url(platform: String, id: String) -> Result<OnlineStreamInfo, String> {
    let platform = normalize_platform(&platform)?;
    let id = id.trim().to_string();
    if id.is_empty() {
        return Err("歌曲 ID 为空".into());
    }
    let client = online_music_client()?;
    let (url, referer) = resolve_online_music_url(&client, platform, &id).await?;
    let server = audio_server().ok_or_else(|| "初始化本地音频服务失败".to_string())?;
    let local_url = server.register_stream(url, referer);
    Ok(OnlineStreamInfo {
        url: local_url,
        platform: platform.into(),
        id,
    })
}

async fn fetch_netease_lyric(client: &reqwest::Client, id: &str) -> Option<MusicLyrics> {
    let mut request = client
        .get(NETEASE_LYRIC_URL)
        .header("Referer", "https://music.163.com/");
    if let Some(cookie) = netease_cookie_header() {
        request = request.header("Cookie", cookie);
    }
    let resp = request
        .query(&[("id", id.trim()), ("lv", "1"), ("kv", "1"), ("tv", "-1"), ("os", "pc")])
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let value: serde_json::Value = resp.json().await.ok()?;
    let text = value.pointer("/lrc/lyric").and_then(|v| v.as_str())?;
    if text.trim().is_empty() {
        return None;
    }
    let parsed = parse_lyrics(text, "online");
    (!parsed.lines.is_empty()).then_some(parsed)
}

async fn fetch_kuwo_lyric(client: &reqwest::Client, id: &str) -> Option<MusicLyrics> {
    let resp = client
        .get(KUWO_LYRIC_URL)
        .header("Referer", "https://www.kuwo.cn/")
        .query(&[("musicId", id.trim())])
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let value: serde_json::Value = resp.json().await.ok()?;
    let list = value.pointer("/data/lrclist").and_then(|v| v.as_array())?;
    let mut lrc = String::new();
    for item in list {
        let text = item
            .get("lineLyric")
            .map(value_string)
            .unwrap_or_default();
        if text.trim().is_empty() {
            continue;
        }
        let sec = item
            .get("time")
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
            })
            .unwrap_or(0.0)
            .max(0.0);
        let minutes = (sec / 60.0).floor() as u64;
        let seconds = sec - (minutes as f64) * 60.0;
        lrc.push_str(&format!("[{:02}:{:05.2}]{}\n", minutes, seconds, text));
    }
    if lrc.trim().is_empty() {
        return None;
    }
    let parsed = parse_lyrics(&lrc, "online");
    (!parsed.lines.is_empty()).then_some(parsed)
}

/// 在线歌曲歌词：优先使用平台自己的同步歌词，没有时回退 LRCLIB。
#[tauri::command]
pub async fn music_online_lyrics(
    platform: String,
    id: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
) -> Result<MusicLyrics, String> {
    let platform = normalize_platform(&platform)?;
    let client = online_music_client()?;
    let mut parsed = match platform {
        "netease" => fetch_netease_lyric(&client, &id).await,
        "kuwo" => fetch_kuwo_lyric(&client, &id).await,
        _ => None,
    };
    if parsed.is_none() {
        parsed = fetch_lyrics_from_lrclib(
            title.trim(),
            artist.trim(),
            album.trim(),
            duration_ms as f64 / 1000.0,
        )
        .await;
    }
    Ok(parsed.unwrap_or(MusicLyrics {
        source: "none".into(),
        ..Default::default()
    }))
}

/// 解析某个平台歌曲的实际可下载音频地址与下载时需要携带的 Referer。
async fn resolve_online_music_url(
    client: &reqwest::Client,
    platform: &str,
    id: &str,
) -> Result<(String, &'static str), String> {
    if id.trim().is_empty() {
        return Err("歌曲 ID 为空".into());
    }
    match platform {
        "netease" => {
            let ids = format!("[{}]", id.trim());
            let mut request = client
                .get(NETEASE_SONG_URL)
                .header("Referer", "https://music.163.com/");
            if let Some(cookie) = netease_cookie_header() {
                request = request.header("Cookie", cookie);
            }
            let resp = request
                .query(&[
                    ("id", id.trim()),
                    ("ids", ids.as_str()),
                    ("level", "standard"),
                    ("encodeType", "mp3"),
                    ("os", "pc"),
                ])
                .send()
                .await
                .map_err(|e| format!("网易云音乐获取下载地址失败：{}", online_error_text(&e)))?;
            if !resp.status().is_success() {
                return Err(format!(
                    "网易云音乐获取下载地址失败（HTTP {}）",
                    resp.status().as_u16()
                ));
            }
            let value: serde_json::Value = resp
                .json()
                .await
                .map_err(|e| format!("网易云音乐返回数据无法解析：{e}"))?;
            let url = value
                .pointer("/data/0/url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if url.starts_with("http") {
                Ok((url, "https://music.163.com/"))
            } else {
                Err("网易云音乐未返回可下载地址（可能是会员/版权受限歌曲），可以换其他平台搜索".into())
            }
        }
        "kuwo" => {
            let rid = format!("MUSIC_{}", id.trim());
            let resp = client
                .get(KUWO_SONG_URL)
                .header("Referer", "https://www.kuwo.cn/")
                .query(&[
                    ("type", "convert_url"),
                    ("format", "mp3"),
                    ("response", "url"),
                    ("rid", rid.as_str()),
                ])
                .send()
                .await
                .map_err(|e| format!("酷我音乐获取下载地址失败：{}", online_error_text(&e)))?;
            if !resp.status().is_success() {
                return Err(format!(
                    "酷我音乐获取下载地址失败（HTTP {}）",
                    resp.status().as_u16()
                ));
            }
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取酷我音乐下载地址失败：{e}"))?;
            let url = text.trim().to_string();
            if url.starts_with("http") {
                Ok((url, "https://www.kuwo.cn/"))
            } else {
                Err("酷我音乐未返回可下载地址（可能是付费/版权受限歌曲），可以换其他平台搜索".into())
            }
        }
        "kugou" => {
            let resp = client
                .get(KUGOU_SONG_URL)
                .header("Referer", "https://m.kugou.com/")
                .header("User-Agent", ONLINE_MUSIC_MOBILE_UA)
                .query(&[("cmd", "playInfo"), ("hash", id.trim())])
                .send()
                .await
                .map_err(|e| format!("酷狗音乐获取下载地址失败：{}", online_error_text(&e)))?;
            if !resp.status().is_success() {
                return Err(format!(
                    "酷狗音乐获取下载地址失败（HTTP {}）",
                    resp.status().as_u16()
                ));
            }
            let value: serde_json::Value = resp
                .json()
                .await
                .map_err(|e| format!("酷狗音乐返回数据无法解析：{e}"))?;
            let mut url = value
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if !url.starts_with("http") {
                url = value
                    .get("backup_url")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
            if url.starts_with("http") {
                Ok((url, "https://www.kugou.com/"))
            } else {
                Err("酷狗音乐未返回可下载地址（可能是付费/版权受限歌曲），可以换其他平台搜索".into())
            }
        }
        _ => Err("不支持的平台".into()),
    }
}

/// 供服务器全服音乐复用：解析在线歌曲地址并把音频下载到指定文件。
pub(crate) async fn download_online_audio_to(
    platform: &str,
    id: &str,
    dest: &Path,
) -> Result<(), String> {
    let platform = normalize_platform(platform)?;
    let client = online_music_client()?;
    let (url, referer) = resolve_online_music_url(&client, platform, id).await?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建缓存目录失败：{e}"))?;
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    let mut resp = client
        .get(&url)
        .header("Referer", referer)
        .send()
        .await
        .map_err(|e| format!("下载音频失败：{}", online_error_text(&e)))?;
    if !resp.status().is_success() {
        return Err(format!("下载音频失败（HTTP {}）", resp.status().as_u16()));
    }
    if let Some(content_type) = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        let ct = content_type.to_ascii_lowercase();
        if ct.starts_with("text/") || ct.contains("json") || ct.contains("html") {
            return Err("平台返回的不是音频文件（可能该歌曲暂无版权），可以换其他平台搜索".into());
        }
    }
    let mut file = fs::File::create(dest).map_err(|e| format!("创建音频缓存失败：{e}"))?;
    let mut total = 0u64;
    loop {
        let chunk = resp
            .chunk()
            .await
            .map_err(|e| format!("下载音频中断：{}", online_error_text(&e)))?;
        let Some(chunk) = chunk else { break };
        total = total.saturating_add(chunk.len() as u64);
        if total > MAX_ONLINE_AUDIO_BYTES {
            drop(file);
            let _ = fs::remove_file(dest);
            return Err("音频文件过大（超过 200 MB），已停止下载".into());
        }
        file.write_all(&chunk)
            .map_err(|e| format!("写入音频缓存失败：{e}"))?;
    }
    file.flush().map_err(|e| format!("写入音频缓存失败：{e}"))?;
    if total < 1024 {
        let _ = fs::remove_file(dest);
        return Err("平台返回的音频文件为空或无效".into());
    }
    Ok(())
}

fn unique_song_path(dir: &Path, base: &str) -> PathBuf {
    let mut dest = dir.join(format!("{base}.mp3"));
    let mut suffix = 2;
    while dest.exists() {
        dest = dir.join(format!("{base} ({suffix}).mp3"));
        suffix += 1;
    }
    dest
}

/// 下载在线搜到的歌曲到当前音乐文件夹（与本地音乐同一个目录）。
///
/// 下载完成后会尝试按歌名 / 歌手联网匹配歌词并写入同名 `.lrc`，
/// 这样扫描本地音乐时可以直接显示同步歌词。部分平台的付费 / 版权受限歌曲
/// 拿不到音频地址时会返回明确错误，提示用户换平台搜索。
#[tauri::command]
pub async fn music_download_online(
    platform: String,
    id: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
) -> Result<MusicDownloadResult, String> {
    let platform = normalize_platform(&platform)?;
    let title = title.trim().to_string();
    if title.is_empty() {
        return Err("歌曲名称为空".into());
    }
    let artist = artist.trim().to_string();
    let album = album.trim().to_string();
    let dir = resolve_music_dir(None);
    fs::create_dir_all(&dir).map_err(|e| format!("创建音乐文件夹失败：{e}"))?;
    let client = online_music_client()?;
    let (url, referer) = resolve_online_music_url(&client, platform, &id).await?;

    let raw_base = if artist.is_empty() {
        title.clone()
    } else {
        format!("{artist} - {title}")
    };
    let base = crate::content::safe_file_name(&raw_base, "song");
    let dest = unique_song_path(&dir, &base);
    let tmp = dest.with_extension("mp3.part");

    let download_result = async {
        let mut resp = client
            .get(&url)
            .header("Referer", referer)
            .send()
            .await
            .map_err(|e| format!("下载音频失败：{}", online_error_text(&e)))?;
        if !resp.status().is_success() {
            return Err(format!("下载音频失败（HTTP {}）", resp.status().as_u16()));
        }
        if let Some(content_type) = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
        {
            let ct = content_type.to_ascii_lowercase();
            if ct.starts_with("text/") || ct.contains("json") || ct.contains("html") {
                return Err("平台返回的不是音频文件（可能该歌曲暂无版权），可以换其他平台搜索".into());
            }
        }
        let mut file = fs::File::create(&tmp).map_err(|e| format!("创建下载文件失败：{e}"))?;
        let mut total = 0u64;
        loop {
            let chunk = resp
                .chunk()
                .await
                .map_err(|e| format!("下载音频中断：{}", online_error_text(&e)))?;
            let Some(chunk) = chunk else {
                break;
            };
            total = total.saturating_add(chunk.len() as u64);
            if total > MAX_ONLINE_AUDIO_BYTES {
                return Err("音频文件过大（超过 200 MB），已停止下载".into());
            }
            file.write_all(&chunk)
                .map_err(|e| format!("写入音乐文件失败：{e}"))?;
        }
        file.flush().map_err(|e| format!("写入音乐文件失败：{e}"))?;
        if total < 1024 {
            return Err("平台返回的音频文件为空或无效".into());
        }
        Ok(())
    }
    .await;
    if let Err(err) = download_result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    fs::rename(&tmp, &dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存音乐文件失败：{e}")
    })?;

    let lyrics = fetch_lyrics_from_lrclib(
        &title,
        &artist,
        &album,
        duration_ms as f64 / 1000.0,
    )
    .await;
    let lyrics_saved = lyrics
        .as_ref()
        .map(|l| write_lrc_for_audio(&dest, l).is_ok())
        .unwrap_or(false);
    let file_name = dest
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(MusicDownloadResult {
        path: dest.to_string_lossy().to_string(),
        file_name,
        lyrics_saved,
    })
}

fn sniff_image_mime(data: &[u8]) -> Option<String> {
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg".into())
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png".into())
    } else if data.starts_with(b"GIF8") {
        Some("image/gif".into())
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp".into())
    } else {
        None
    }
}

/// 解码歌词文件：UTF-8（带 / 不带 BOM）、UTF-16 BOM，出错时按 GB18030（兼容 GBK/GB2312）。
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return encoding_rs::UTF_16LE.decode(&bytes[2..]).0.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return encoding_rs::UTF_16BE.decode(&bytes[2..]).0.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => encoding_rs::GB18030.decode(bytes).0.into_owned(),
    }
}

/// 解析 `[mm:ss]` / `[mm:ss.xx]` / `[hh:mm:ss.xx]` 时间标签。
fn parse_time_tag(tag: &str) -> Option<u64> {
    let tag = tag.trim();
    let parts: Vec<&str> = tag.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let (hours, minutes_part, seconds_part) = match parts.len() {
        2 => (0u64, parts[0], parts[1]),
        3 => (parts[0].parse::<u64>().ok()?, parts[1], parts[2]),
        _ => return None,
    };
    let minutes = minutes_part.parse::<u64>().ok()?;
    let (sec_str, frac) = match seconds_part.split_once('.') {
        Some((sec, frac)) => (sec, Some(frac)),
        None => (seconds_part, None),
    };
    let seconds = sec_str.parse::<u64>().ok()?;
    let mut ms = 0u64;
    if let Some(frac) = frac {
        if frac.is_empty() || !frac.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let mut digits: String = frac.chars().take(3).collect();
        while digits.len() < 3 {
            digits.push('0');
        }
        ms = digits.parse::<u64>().ok()?;
    }
    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + ms)
}

/// 去掉增强型 LRC 里的逐字时间标签，例如 `<00:12.30>`。
fn strip_enhanced_timestamps(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after
            .find('>')
            .filter(|&end| parse_time_tag(&after[..end]).is_some())
        {
            rest = &after[end + 1..];
            continue;
        }
        out.push('<');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// 解析 LRC / 纯文本歌词。多条时间戳展开为多行；相同时间戳的原文与翻译合并为一行。
pub(crate) fn parse_lyrics(text: &str, source: &str) -> MusicLyrics {
    let text = text.trim_start_matches('\u{feff}');
    let mut offset_ms: i64 = 0;
    let mut title = None;
    let mut artist = None;
    let mut album = None;
    let mut by = None;
    let mut entries: Vec<(i64, String)> = Vec::new();
    let mut plain: Vec<String> = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut rest = line;
        let mut times: Vec<u64> = Vec::new();
        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(end) = stripped.find(']') else {
                break;
            };
            let tag = &stripped[..end];
            if let Some(ms) = parse_time_tag(tag) {
                times.push(ms);
                rest = &stripped[end + 1..];
                continue;
            }
            if let Some((key, value)) = tag.split_once(':') {
                let k = key.trim().to_ascii_lowercase();
                let v = value.trim();
                match k.as_str() {
                    "offset" => {
                        if let Ok(n) = v.parse::<i64>() {
                            offset_ms = n;
                        }
                    }
                    "ti" => {
                        if !v.is_empty() {
                            title = Some(v.to_string());
                        }
                    }
                    "ar" => {
                        if !v.is_empty() {
                            artist = Some(v.to_string());
                        }
                    }
                    "al" => {
                        if !v.is_empty() {
                            album = Some(v.to_string());
                        }
                    }
                    "by" => {
                        if !v.is_empty() {
                            by = Some(v.to_string());
                        }
                    }
                    _ => break,
                }
                rest = &stripped[end + 1..];
                continue;
            }
            break;
        }
        let body = strip_enhanced_timestamps(rest).trim().to_string();
        if times.is_empty() {
            if !body.is_empty() {
                plain.push(body);
            }
        } else if !body.is_empty() {
            for t in times {
                entries.push((t as i64, body.clone()));
            }
        }
    }

    let base = MusicLyrics {
        source: source.to_string(),
        title,
        artist,
        album,
        by,
        ..Default::default()
    };

    if entries.is_empty() {
        return MusicLyrics {
            lines: plain
                .into_iter()
                .map(|text| LyricLine {
                    time_ms: None,
                    text,
                })
                .collect(),
            ..base
        };
    }

    entries.sort_by_key(|(t, _)| *t);
    let mut merged: Vec<(u64, String)> = Vec::new();
    for (t, body) in entries {
        let adjusted = (t - offset_ms).max(0) as u64;
        if let Some(last) = merged.iter_mut().find(|(lt, _)| *lt == adjusted) {
            if !last.1.split('\n').any(|line| line == body) {
                last.1.push('\n');
                last.1.push_str(&body);
            }
        } else {
            merged.push((adjusted, body));
        }
    }
    MusicLyrics {
        synced: true,
        lines: merged
            .into_iter()
            .map(|(time_ms, text)| LyricLine {
                time_ms: Some(time_ms),
                text,
            })
            .collect(),
        ..base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lrc_parses_timestamps_offset_and_translation() {
        let text = "[ti:测试歌曲]\n[ar:歌手]\n[offset:500]\n[00:01.00]第一句\n[00:01.00]First line\n[00:05.5][00:10.250]<00:05.50>第二句 <00:05.80>加强\n[00:12]第三句";
        let parsed = parse_lyrics(text, "lrc");
        assert_eq!(parsed.source, "lrc");
        assert!(parsed.synced);
        assert_eq!(parsed.title.as_deref(), Some("测试歌曲"));
        assert_eq!(parsed.artist.as_deref(), Some("歌手"));
        assert_eq!(parsed.lines.len(), 4);
        assert_eq!(parsed.lines[0].time_ms, Some(500));
        assert_eq!(parsed.lines[0].text, "第一句\nFirst line");
        assert_eq!(parsed.lines[1].time_ms, Some(5000));
        assert_eq!(parsed.lines[1].text, "第二句 加强");
        assert_eq!(parsed.lines[2].time_ms, Some(9750));
        assert_eq!(parsed.lines[3].time_ms, Some(11500));
        assert_eq!(parsed.lines[3].text, "第三句");
    }

    #[test]
    fn lrc_plain_text_and_bracket_lyrics() {
        let parsed = parse_lyrics("没有时间戳的歌词\n[副歌]\n第二行", "embedded");
        assert!(!parsed.synced);
        assert_eq!(parsed.source, "embedded");
        assert_eq!(parsed.lines.len(), 3);
        assert_eq!(parsed.lines[0].time_ms, None);
        assert_eq!(parsed.lines[0].text, "没有时间戳的歌词");
        assert_eq!(parsed.lines[1].text, "[副歌]");
    }

    #[test]
    fn decodes_gbk_and_bom_text() {
        assert_eq!(decode_text(&[0xC4, 0xE3, 0xBA, 0xC3]), "你好");
        assert_eq!(decode_text(&[0xEF, 0xBB, 0xBF, b'a', b'b']), "ab");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'A', 0, b'B', 0]), "AB");
    }

    #[test]
    fn scan_library_finds_songs_and_lrc() {
        let dir = std::env::temp_dir().join(format!("mcw-music-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("album")).unwrap();
        fs::write(dir.join("Song A.wav"), b"RIFF").unwrap();
        fs::write(dir.join("Song A.lrc"), "[00:01.00]你好").unwrap();
        fs::write(dir.join("album").join("b.mp3"), b"ID3").unwrap();
        fs::write(dir.join("readme.txt"), b"x").unwrap();
        let lib = scan_dir(&dir, &dir.to_string_lossy(), true).unwrap();
        assert!(lib.exists);
        assert_eq!(lib.tracks.len(), 2);
        let a = lib
            .tracks
            .iter()
            .find(|t| t.file_name == "Song A.wav")
            .unwrap();
        assert_eq!(a.title, "Song A");
        assert_eq!(a.artist, "");
        assert!(a.has_lyrics);
        assert_eq!(a.lyrics_source, "lrc");
        assert_eq!(a.ext, "wav");
        let b = lib
            .tracks
            .iter()
            .find(|t| t.file_name == "b.mp3")
            .unwrap();
        assert_eq!(b.album, "album");
        assert!(!b.has_lyrics);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_missing_dir_reports_not_exists() {
        let missing = std::env::temp_dir().join("mcw-music-not-exist-xyz");
        let lib = scan_dir(&missing, "x", false).unwrap();
        assert!(!lib.exists);
        assert!(lib.tracks.is_empty());
    }

    #[test]
    fn range_parser_handles_common_forms() {
        assert_eq!(parse_range(Some("bytes=0-"), 100), Some((0, 99)));
        assert_eq!(parse_range(Some("bytes=10-19"), 100), Some((10, 19)));
        assert_eq!(parse_range(Some("bytes=90-200"), 100), Some((90, 99)));
        assert_eq!(parse_range(Some("bytes=-10"), 100), Some((90, 99)));
        assert_eq!(parse_range(Some("bytes=100-"), 100), None);
        assert_eq!(parse_range(Some("bytes=20-10"), 100), None);
        assert_eq!(parse_range(Some("items=0-1"), 100), None);
        assert_eq!(parse_range(None, 100), None);
        assert_eq!(parse_range(Some("bytes=0-"), 0), None);
    }

    #[test]
    fn audio_mime_maps_extensions() {
        assert_eq!(audio_mime(Path::new("a.MP3")), "audio/mpeg");
        assert_eq!(audio_mime(Path::new("a.flac")), "audio/flac");
        assert_eq!(audio_mime(Path::new("a.ogg")), "audio/ogg");
        assert_eq!(audio_mime(Path::new("a.m4a")), "audio/mp4");
        assert_eq!(audio_mime(Path::new("a.txt")), "application/octet-stream");
    }

    #[test]
    fn local_server_streams_range_with_token() {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!("mcw-music-http-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let file = dir.join("tone.mp3");
        let data: Vec<u8> = (0..4096u32).map(|i| (i % 251) as u8).collect();
        fs::write(&file, &data).unwrap();
        let server = audio_server().expect("audio server");
        server.allow_root(&dir);
        let url = server.track_url(&fs::canonicalize(&file).unwrap());
        let addr = url.strip_prefix("http://").unwrap().split('/').next().unwrap().to_string();
        let path = format!("/{}", url.splitn(4, '/').nth(3).unwrap());

        let mut stream = TcpStream::connect(&addr).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=100-199\r\n\r\n").unwrap();
        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).unwrap();
        let text = String::from_utf8_lossy(&resp);
        assert!(text.starts_with("HTTP/1.1 206 Partial Content"), "{text}");
        assert!(text.contains("Content-Range: bytes 100-199/4096"));
        assert!(text.contains("Content-Type: audio/mpeg"));
        let body_start = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        assert_eq!(&resp[body_start..], &data[100..200]);

        // 错误令牌被拒绝
        let mut bad = TcpStream::connect(&addr).unwrap();
        let bad_path = path.replace(&server.token, "bad");
        write!(bad, "GET {bad_path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let mut bad_resp = Vec::new();
        bad.read_to_end(&mut bad_resp).unwrap();
        assert!(String::from_utf8_lossy(&bad_resp).starts_with("HTTP/1.1 403"));

        let _ = fs::remove_dir_all(&dir);
    }

    fn sample_item(
        id: u64,
        title: &str,
        artist: &str,
        album: &str,
        duration: f64,
        synced: Option<&str>,
        plain: Option<&str>,
    ) -> LrclibItem {
        LrclibItem {
            id,
            track_name: Some(title.into()),
            artist_name: Some(artist.into()),
            album_name: Some(album.into()),
            duration: Some(duration),
            instrumental: false,
            plain_lyrics: plain.map(str::to_string),
            synced_lyrics: synced.map(str::to_string),
        }
    }

    #[test]
    fn online_pick_prefers_duration_album_and_synced_lyrics() {
        let items = vec![
            sample_item(
                1,
                "Bury the Light",
                "Casey Edwards",
                "Other Album",
                900.0,
                Some("[00:10.00]wrong version"),
                None,
            ),
            sample_item(
                2,
                "Bury the Light",
                "Casey Edwards",
                "Bury the Light",
                582.0,
                Some("[00:56.88] Immortal temptation takes over my mind\n[01:04.64] Condemned\n"),
                Some("Immortal temptation"),
            ),
            sample_item(
                3,
                "Bury the Light",
                "Casey Edwards, Victor Borba",
                "Bury the Light",
                581.0,
                None,
                Some("Plain only lyric"),
            ),
        ];
        let picked = pick_online_lyrics(
            &items,
            "Bury the Light",
            "Casey Edwards, Victor Borba",
            "Bury the Light",
            581.08,
        )
        .expect("should pick a match");
        assert_eq!(picked.source, "online");
        assert!(picked.synced);
        assert_eq!(picked.lines.len(), 2);
        assert_eq!(picked.lines[0].time_ms, Some(56_880));
        assert_eq!(picked.lines[0].text, "Immortal temptation takes over my mind");
    }

    #[test]
    fn online_pick_falls_back_to_plain_and_skips_instrumental() {
        let mut instr = sample_item(1, "晴天", "周杰伦", "叶惠美", 270.0, None, None);
        instr.instrumental = true;
        let plain = sample_item(
            2,
            "晴天",
            "周杰伦",
            "叶惠美",
            270.0,
            None,
            Some("故事的小黄花\n从出生那年就飘着"),
        );
        let picked = pick_online_lyrics(&[instr], "晴天", "周杰伦", "叶惠美", 270.0);
        assert!(picked.is_none());
        let picked = pick_online_lyrics(std::slice::from_ref(&plain), "晴天", "周杰伦", "叶惠美", 270.0)
            .expect("plain lyrics");
        assert!(!picked.synced);
        assert_eq!(picked.lines.len(), 2);
        assert_eq!(picked.lines[0].text, "故事的小黄花");
    }

    #[test]
    fn online_pick_rejects_unrelated_title() {
        let items = vec![sample_item(
            1,
            "Completely Different Song",
            "Nobody",
            "Nothing",
            100.0,
            Some("[00:01.00]hello"),
            None,
        )];
        assert!(pick_online_lyrics(&items, "Bury the Light", "Casey Edwards", "", 581.0).is_none());
    }

    #[test]
    fn artist_matching_handles_multi_artist_fields() {
        assert!(artist_matches("Casey Edwards, Victor Borba", "Casey Edwards"));
        assert!(artist_matches("Casey Edwards", "Casey Edwards, Victor Borba"));
        assert!(artist_matches("周杰伦", "周杰伦"));
        assert!(!artist_matches("Casey Edwards", "Linkin Park"));
        assert!(!artist_matches("", "Anyone"));
    }

    #[test]
    fn split_stem_artist_handles_artist_title_file_names() {
        assert_eq!(
            split_stem_artist("周杰伦 - 晴天"),
            ("晴天".to_string(), "周杰伦".to_string())
        );
        assert_eq!(
            split_stem_artist("Bury the Light"),
            ("Bury the Light".to_string(), String::new())
        );
        assert_eq!(
            split_stem_artist(" - broken"),
            (" - broken".to_string(), String::new())
        );
    }

    #[test]
    fn online_platform_aliases_and_text_cleaning() {
        assert_eq!(normalize_platform("netease").unwrap(), "netease");
        assert_eq!(normalize_platform("163").unwrap(), "netease");
        assert_eq!(normalize_platform("kuwo").unwrap(), "kuwo");
        assert_eq!(normalize_platform("kugou").unwrap(), "kugou");
        assert!(normalize_platform("unknown").is_err());
        assert_eq!(
            clean_online_text("晴天&nbsp;(原唱)&apos;s&nbsp; demo"),
            "晴天 (原唱)'s demo"
        );
    }

    #[test]
    fn writes_lrc_for_downloaded_song() {
        let dir = std::env::temp_dir().join(format!("mc-music-lrc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("周杰伦 - 晴天.mp3");
        fs::write(&audio, b"mp3").unwrap();
        let lyrics = MusicLyrics {
            source: "online".into(),
            synced: true,
            lines: vec![
                LyricLine {
                    time_ms: Some(56_880),
                    text: "故事的小黄花".into(),
                },
                LyricLine {
                    time_ms: Some(65_000),
                    text: "从出生那年就飘着".into(),
                },
            ],
            ..Default::default()
        };
        write_lrc_for_audio(&audio, &lyrics).unwrap();
        let lrc = fs::read_to_string(dir.join("周杰伦 - 晴天.lrc")).unwrap();
        assert_eq!(lrc, "[00:56.88]故事的小黄花\n[01:05.00]从出生那年就飘着\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore]
    async fn e2e_online_music_search_platforms() {
        let client = online_music_client().expect("client");
        let wy = search_netease_music(&client, "起风了").await.expect("netease");
        let kw = search_kuwo_music(&client, "晴天").await.expect("kuwo");
        let kg = search_kugou_music(&client, "晴天").await.expect("kugou");
        println!(
            "netease={} kuwo={} kugou={}",
            wy.len(),
            kw.len(),
            kg.len()
        );
        assert!(!wy.is_empty());
        assert!(!kw.is_empty());
        assert!(!kg.is_empty());
        for song in wy.iter().take(2).chain(kw.iter().take(2)).chain(kg.iter().take(2)) {
            println!("{} | {} | {} | {} | {}", song.platform, song.id, song.title, song.artist, song.duration_ms);
        }
    }

    #[tokio::test]
    #[ignore]
    async fn e2e_online_music_resolves_urls() {
        let client = online_music_client().expect("client");
        let cases: [(&str, &str); 3] = [("netease", "起风了"), ("kuwo", "晴天"), ("kugou", "晴天")];
        for (platform, query) in cases {
            let songs = match platform {
                "netease" => search_netease_music(&client, query).await.unwrap(),
                "kuwo" => search_kuwo_music(&client, query).await.unwrap(),
                _ => search_kugou_music(&client, query).await.unwrap(),
            };
            assert!(!songs.is_empty());
            let mut resolved = None;
            let mut last_err = String::new();
            for song in songs.iter().take(8) {
                match resolve_online_music_url(&client, platform, &song.id).await {
                    Ok(pair) => {
                        resolved = Some((song.title.clone(), pair.0));
                        break;
                    }
                    Err(err) => last_err = err,
                }
            }
            if let Some((title, url)) = resolved {
                println!("{platform} -> {title} -> {}...", &url[..url.len().min(80)]);
            } else {
                panic!("{platform} 没有解析到可下载地址：{last_err}");
            }
        }
    }

    #[test]
    fn parses_netease_account_profile() {
        let value: serde_json::Value = serde_json::from_str(
            r#"{"code":200,"account":{"id":42,"userName":"demo","vipType":11},"profile":{"userId":42,"nickname":"测试用户","avatarUrl":"http://p1.music.126.net/a.jpg","vipType":11}}"#,
        )
        .unwrap();
        let prev = StoredMusicAccount::default();
        let account = parse_netease_profile(&value, "enc".into(), &prev);
        assert_eq!(account.platform, "netease");
        assert_eq!(account.user_id, 42);
        assert_eq!(account.nickname, "测试用户");
        assert_eq!(account.avatar_url, "https://p1.music.126.net/a.jpg");
        assert_eq!(account.vip_type, 11);
    }

    #[test]
    fn stored_account_status_requires_decryptable_cookie() {
        let encrypted = crate::secret::encrypt("MUSIC_U=abc; __csrf=def").unwrap();
        let account = StoredMusicAccount {
            platform: "netease".into(),
            cookie_enc: encrypted,
            user_id: 7,
            nickname: "用户".into(),
            ..Default::default()
        };
        let status = account_status_from_stored(&account);
        assert!(status.logged_in);
        assert_eq!(status.nickname, "用户");
        assert_eq!(stored_account_cookie(&account).as_deref(), Some("MUSIC_U=abc; __csrf=def"));
        let broken = StoredMusicAccount {
            cookie_enc: "enc:v1:broken".into(),
            ..account
        };
        assert!(stored_account_cookie(&broken).is_none());
    }

    #[test]
    fn cover_thumbnail_url_only_touches_netease_cdn() {
        assert_eq!(
            cover_thumbnail_url("netease", "http://p1.music.126.net/a.jpg"),
            "https://p1.music.126.net/a.jpg?param=300y300"
        );
        assert_eq!(
            cover_thumbnail_url("netease", "https://p1.music.126.net/a.jpg?x=1"),
            "https://p1.music.126.net/a.jpg?x=1&param=300y300"
        );
        assert_eq!(
            cover_thumbnail_url("netease", "https://p1.music.126.net/a.jpg?param=120y120"),
            "https://p1.music.126.net/a.jpg?param=120y120"
        );
        assert_eq!(
            cover_thumbnail_url("kuwo", "http://img4.kuwo.cn/a.jpg"),
            "https://img4.kuwo.cn/a.jpg"
        );
        assert_eq!(cover_thumbnail_url("kugou", ""), "");
    }

    #[test]
    fn cover_cache_key_is_stable_and_distinct() {
        let a = cover_cache_key("https://p1.music.126.net/a.jpg?param=300y300");
        let b = cover_cache_key("https://p1.music.126.net/a.jpg?param=300y300");
        let c = cover_cache_key("https://p1.music.126.net/b.jpg?param=300y300");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 64);
    }

    #[test]
    fn cover_cache_reads_writes_and_detects_mime() {
        let dir = std::env::temp_dir().join(format!("mcw-cover-cache-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let jpeg = [0xFFu8, 0xD8, 0xFF, 0xE0, 0, 0x10];
        let png = [0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        let webp = b"RIFF\0\0\0\0WEBPVP8 ";
        assert!(cover_looks_like_image(&jpeg));
        assert!(cover_looks_like_image(&png));
        assert!(cover_looks_like_image(webp));
        assert!(!cover_looks_like_image(b"<html>blocked</html>"));
        assert_eq!(cover_mime(&jpeg), "image/jpeg");
        assert_eq!(cover_mime(&png), "image/png");
        assert_eq!(cover_mime(webp), "image/webp");

        write_cover_to_dir(&dir, "k1", &jpeg);
        assert_eq!(read_cover_from_dir(&dir, "k1").as_deref(), Some(&jpeg[..]));
        assert!(read_cover_from_dir(&dir, "missing").is_none());
        // 非图片字节即使文件存在也不能当封面读出来。
        fs::write(cover_cache_path(&dir, "k2"), b"<html>blocked</html>").unwrap();
        assert!(read_cover_from_dir(&dir, "k2").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_cache_normalizes_query_and_serves_hits() {
        assert_eq!(normalize_search_query("  Bury   THE Light "), "bury the light");
        let key = format!("test|{}", std::process::id());
        let songs = vec![OnlineSong {
            platform: "kuwo".into(),
            id: "1".into(),
            title: "测试".into(),
            artist: "歌手".into(),
            album: "".into(),
            duration_ms: 1000,
            cover: "".into(),
        }];
        search_cache_put(&key, &songs);
        let hit = search_cache_get(&key).expect("cache hit");
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].title, "测试");
        search_cache().lock().unwrap().remove(&key);
        assert!(search_cache_get(&key).is_none());
    }

    #[test]
    fn netease_risk_codes_are_negative() {
        assert!(is_netease_risk_code(-462));
        assert!(is_netease_risk_code(-460));
        assert!(!is_netease_risk_code(200));
        assert!(!is_netease_risk_code(0));
    }

    #[tokio::test]
    #[ignore]
    async fn e2e_online_cover_proxy_uses_disk_cache() {
        let songs = music_search_online("netease".into(), "起风了".into())
            .await
            .expect("search");
        let song = songs
            .iter()
            .find(|song| song.cover.starts_with("http://127.0.0.1:"))
            .expect("should have local cover proxy url");
        let key = song.cover.rsplit('/').next().unwrap().to_string();
        let source = audio_server().and_then(|s| s.cover_source(&key)).expect("cover source");
        assert!(source.url.contains("param=300y300"), "netease cover should request thumbnail: {}", source.url);
        let cache_key = cover_cache_key(&source.url);
        let cache_file = cover_cache_path(&cover_cache_dir(), &cache_key);
        let _ = fs::remove_file(&cache_file);

        let client = reqwest::Client::new();
        let resp = client.get(&song.cover).send().await.expect("fetch cover proxy");
        assert!(resp.status().is_success());
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(content_type.starts_with("image/"), "unexpected content-type {content_type}");
        let cache_control = resp
            .headers()
            .get(reqwest::header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(cache_control.contains("max-age=604800"), "unexpected cache-control {cache_control}");
        let bytes = resp.bytes().await.expect("cover bytes");
        assert!(bytes.len() > 512, "cover too small: {}", bytes.len());
        assert!(cache_file.exists(), "cover should be written to disk cache");
        assert_eq!(read_cached_cover(&cache_key).as_deref(), Some(bytes.as_ref()));

        // 第二次请求应直接命中磁盘缓存，仍返回同一张图片。
        let again = client.get(&song.cover).send().await.expect("fetch cached cover");
        assert!(again.status().is_success());
        assert_eq!(again.bytes().await.unwrap().len(), bytes.len());
        let _ = fs::remove_file(&cache_file);
    }

    #[tokio::test]
    #[ignore]
    async fn e2e_online_music_stream_and_lyrics() {
        let client = online_music_client().expect("client");
        let songs = search_netease_music(&client, "Bury the Light").await.unwrap();
        assert!(!songs.is_empty());
        let song = &songs[0];
        let (url, referer) = resolve_online_music_url(&client, "netease", &song.id).await.unwrap();
        println!("stream url {} referer={referer}", &url[..url.len().min(90)]);
        let resp = client
            .get(&url)
            .header("Referer", referer)
            .header("Range", "bytes=0-1023")
            .send()
            .await
            .unwrap();
        assert!(resp.status().is_success());
        let bytes = resp.bytes().await.unwrap();
        assert!(bytes.len() >= 512);
        let lyrics = fetch_netease_lyric(&client, &song.id).await;
        println!("lyrics lines={:?}", lyrics.as_ref().map(|l| l.lines.len()));
        assert!(lyrics.is_some());
    }
}
