//! 启动器自更新：从 GitHub Releases 检查最新版、下载当前平台安装包并替换重启。
//!
//! GitHub API 在部分网络/共享 IP 下会触发匿名限流（403），因此检查逻辑同时保留
//! `releases/latest` HTML + `expanded_assets` 的兜底解析，不把 API 当成唯一入口。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

const REPO: &str = "TaijiSectLeader/rustmc-launcher";
const API_LATEST: &str =
    "https://api.github.com/repos/TaijiSectLeader/rustmc-launcher/releases/latest";
const HTML_LATEST: &str = "https://github.com/TaijiSectLeader/rustmc-launcher/releases/latest";
const UA: &str = "MC-Weather-Launcher-Updater";

/// 前端展示的更新信息。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LauncherUpdate {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub notes: String,
    pub published_at: String,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    /// appimage / binary / deb / setup / msi / dmg；空表示没有找到当前平台资产。
    pub asset_kind: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct GhAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct GhRelease {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Clone, Serialize)]
struct UpdateProgress {
    stage: String,
    message: String,
    bytes: u64,
    total: u64,
}

const BLOCKMAP_FORMAT: &str = "mcw-blockmap";
const BLOCKMAP_VERSION: u32 = 1;
const DEFAULT_BLOCK_SIZE: u64 = 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlockMap {
    format: String,
    version: u32,
    size: u64,
    block_size: u64,
    sha256: String,
    blocks: Vec<String>,
}

fn blockmap_url(asset_url: &str) -> String {
    format!("{asset_url}.blockmap")
}

fn sha256_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// 候选旧包：优先当前 AppImage，其次 updates 目录里之前下载过的安装包。
/// 只有块哈希能对上的文件才会真正参与差量复用。
fn old_update_candidates(dest: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(appimage) = std::env::var("APPIMAGE") {
        let path = PathBuf::from(appimage);
        if path.is_file() && path != dest {
            out.push(path);
        }
    }
    let dir = updates_dir();
    let mut extra = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || path == dest {
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.ends_with(".blockmap") || name.ends_with(".diffpart") || name.ends_with(".part")
            {
                continue;
            }
            if fs::metadata(&path)
                .map(|m| m.len() >= DEFAULT_BLOCK_SIZE)
                .unwrap_or(false)
            {
                extra.push(path);
            }
        }
    }
    extra.sort_by_key(|p| std::cmp::Reverse(fs::metadata(p).and_then(|m| m.modified()).ok()));
    out.extend(extra.into_iter().take(3));
    out
}

/// 读取一份旧文件的块哈希索引：sha256 -> 块序号列表。
fn index_blocks(path: &Path, block_size: u64) -> HashMap<String, Vec<u64>> {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return HashMap::new();
    };
    let mut index: HashMap<String, Vec<u64>> = HashMap::new();
    let mut buf = vec![0u8; block_size as usize];
    let mut i = 0u64;
    loop {
        let mut filled = 0usize;
        while filled < buf.len() {
            match file.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(_) => return index,
            }
        }
        if filled == 0 {
            break;
        }
        let digest = Sha256::digest(&buf[..filled]);
        index.entry(hex::encode(digest)).or_default().push(i);
        i += 1;
        if filled < buf.len() {
            break;
        }
    }
    index
}

fn take_old_block(index: &mut HashMap<String, Vec<u64>>, hash: &str) -> Option<u64> {
    let list = index.get_mut(hash)?;
    let block = list.pop();
    if list.is_empty() {
        index.remove(hash);
    }
    block
}

async fn copy_local_block(
    source: &mut tokio::fs::File,
    target: &mut tokio::fs::File,
    block_size: u64,
    from_block: u64,
    to_block: u64,
    length: u64,
) -> Result<(), String> {
    use tokio::io::AsyncSeekExt as _;
    let mut buf = vec![0u8; block_size as usize];
    source
        .seek(std::io::SeekFrom::Start(from_block * block_size))
        .await
        .map_err(|e| e.to_string())?;
    source
        .read_exact(&mut buf[..length as usize])
        .await
        .map_err(|e| e.to_string())?;
    target
        .seek(std::io::SeekFrom::Start(to_block * block_size))
        .await
        .map_err(|e| e.to_string())?;
    target
        .write_all(&buf[..length as usize])
        .await
        .map_err(|e| e.to_string())
}

/// 尝试块级差量更新。返回 Ok(true) 表示已用旧包拼出新包并写好 dest；
/// 任何一步不满足（没有 blockmap、没有旧包、Range 不支持、哈希不符）都返回
/// Ok(false)，由调用方回退整包下载，不影响更新可用性。
async fn try_differential_download(
    app: &AppHandle,
    client: &reqwest::Client,
    asset_url: &str,
    dest: &Path,
    expected_size: u64,
) -> Result<bool, String> {
    let resp = match client.get(blockmap_url(asset_url)).send().await {
        Ok(resp) if resp.status().is_success() => resp,
        _ => return Ok(false),
    };
    let map = match resp.json::<BlockMap>().await {
        Ok(map) => map,
        Err(_) => return Ok(false),
    };
    if map.format != BLOCKMAP_FORMAT
        || map.version != BLOCKMAP_VERSION
        || map.sha256.len() != 64
        || map.block_size == 0
        || map.block_size > 16 * 1024 * 1024
        || map.blocks.is_empty()
    {
        return Ok(false);
    }
    if expected_size > 0 && map.size != expected_size {
        return Ok(false);
    }
    let block_size = map.block_size;
    let expected_blocks = map.size.div_ceil(block_size) as usize;
    if map.blocks.len() != expected_blocks {
        return Ok(false);
    }

    // 选命中块最多的旧包，避免拿一个完全不同的安装包白算一轮。
    let mut best: Option<(PathBuf, HashMap<String, Vec<u64>>, usize)> = None;
    for path in old_update_candidates(dest) {
        let index = tokio::task::spawn_blocking({
            let path = path.clone();
            move || index_blocks(&path, block_size)
        })
        .await
        .map_err(|e| e.to_string())?;
        let mut score = 0usize;
        let mut seen: HashMap<&str, usize> = HashMap::new();
        for hash in &map.blocks {
            let available = index.get(hash).map(|v| v.len()).unwrap_or(0);
            let used = seen.entry(hash.as_str()).or_insert(0);
            if *used < available {
                *used += 1;
                score += 1;
            }
        }
        if best.as_ref().map(|(_, _, s)| score > *s).unwrap_or(true) {
            best = Some((path, index, score));
        }
    }
    let Some((old_path, mut old_index, reusable)) = best else {
        return Ok(false);
    };
    // 命中太少时差量收益有限，直接整包更稳。
    if reusable * 10 < map.blocks.len() {
        return Ok(false);
    }

    let mut plan: Vec<Option<u64>> = Vec::with_capacity(map.blocks.len());
    for hash in &map.blocks {
        plan.push(take_old_block(&mut old_index, hash));
    }
    let local_blocks = plan.iter().filter(|v| v.is_some()).count();
    let _ = app.emit(
        "update-progress",
        UpdateProgress {
            stage: "download".into(),
            message: format!(
                "差量更新：复用 {local_blocks}/{} 块，仅下载变化部分…",
                map.blocks.len()
            ),
            bytes: 0,
            total: map.size,
        },
    );

    let part = dest.with_extension(format!(
        "{}diffpart",
        dest.extension()
            .and_then(|e| e.to_str())
            .map(|e| format!("{e}."))
            .unwrap_or_default()
    ));
    let _ = fs::remove_file(&part);
    let result: Result<(), String> = async {
        let mut target = tokio::fs::File::create(&part)
            .await
            .map_err(|e| e.to_string())?;
        target.set_len(map.size).await.map_err(|e| e.to_string())?;
        let mut old = tokio::fs::File::open(&old_path)
            .await
            .map_err(|e| e.to_string())?;
        for (i, source_block) in plan.iter().enumerate() {
            let Some(source_block) = source_block else {
                continue;
            };
            let offset = i as u64 * block_size;
            let length = (map.size - offset).min(block_size);
            copy_local_block(
                &mut old,
                &mut target,
                block_size,
                *source_block,
                i as u64,
                length,
            )
            .await?;
        }
        drop(old);

        // 连续缺失块合并成一个 Range 请求，避免几十个零碎请求。
        let mut i = 0usize;
        let mut downloaded = 0u64;
        while i < plan.len() {
            if plan[i].is_some() {
                i += 1;
                continue;
            }
            let start_block = i;
            while i < plan.len() && plan[i].is_none() {
                i += 1;
            }
            let end_block = i; // exclusive
            let start = start_block as u64 * block_size;
            let end = (end_block as u64 * block_size).min(map.size) - 1;
            let resp = client
                .get(asset_url)
                .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                return Err("下载源不支持 Range".into());
            }
            target
                .seek(std::io::SeekFrom::Start(start))
                .await
                .map_err(|e| e.to_string())?;
            let mut stream = resp.bytes_stream();
            let mut written = 0u64;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|e| e.to_string())?;
                target.write_all(&chunk).await.map_err(|e| e.to_string())?;
                written += chunk.len() as u64;
                downloaded += chunk.len() as u64;
                let _ = app.emit(
                    "update-progress",
                    UpdateProgress {
                        stage: "download".into(),
                        message: format!(
                            "差量更新：已下载变化部分 {:.1} MB",
                            downloaded as f64 / 1048576.0
                        ),
                        bytes: (map.size - (end - start + 1)) + downloaded,
                        total: map.size,
                    },
                );
            }
            if written != end - start + 1 {
                return Err("Range 下载长度不符".into());
            }
        }
        target.flush().await.map_err(|e| e.to_string())?;
        target.sync_all().await.map_err(|e| e.to_string())?;
        Ok(())
    }
    .await;

    if let Err(err) = result {
        let _ = fs::remove_file(&part);
        let _ = app.emit(
            "update-progress",
            UpdateProgress {
                stage: "download".into(),
                message: format!("差量更新不可用（{err}），回退整包下载…"),
                bytes: 0,
                total: map.size,
            },
        );
        return Ok(false);
    }

    let verified = tokio::task::spawn_blocking({
        let part = part.clone();
        let expected = map.sha256.clone();
        move || sha256_file(&part).map(|actual| actual == expected)
    })
    .await
    .map_err(|e| e.to_string())?;
    if !matches!(verified, Ok(true)) {
        let _ = fs::remove_file(&part);
        return Ok(false);
    }
    let _ = fs::remove_file(dest);
    fs::rename(&part, dest).map_err(|e| e.to_string())?;
    Ok(true)
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(UA)
        // 安装包 80MB+，慢网下单次整包/Range 请求可能超过一分钟；给足 30 分钟，
        // 避免下到一半被总超时打断。
        .timeout(Duration::from_secs(30 * 60))
        .build()
        .map_err(|e| e.to_string())
}

/// 当前版本。测试时可用 `MC_WEATHER_CURRENT_VERSION` 临时伪装旧版本，验证更新提示。
fn current_version() -> String {
    std::env::var("MC_WEATHER_CURRENT_VERSION")
        .ok()
        .map(|v| v.trim().trim_start_matches('v').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

fn clean_version(v: &str) -> String {
    v.trim().trim_start_matches('v').to_string()
}

/// 数字段版本比较；0.2.10 > 0.2.9，缺失段按 0 处理。
fn version_parts(v: &str) -> Vec<u64> {
    clean_version(v)
        .split(['.', '-', '+'])
        .map(|s| {
            s.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect()
}

fn is_newer(latest: &str, current: &str) -> bool {
    let a = version_parts(latest);
    let b = version_parts(current);
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = *a.get(i).unwrap_or(&0);
        let y = *b.get(i).unwrap_or(&0);
        if x != y {
            return x > y;
        }
    }
    false
}

/// 从 GitHub 匿名 API 获取 latest release。
async fn fetch_release_api(client: &reqwest::Client) -> Result<GhRelease, String> {
    let resp = client
        .get(API_LATEST)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("GitHub API 请求失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub API 返回 {}", resp.status()));
    }
    resp.json::<GhRelease>()
        .await
        .map_err(|e| format!("GitHub Release 解析失败：{e}"))
}

/// 从 release 页面的 `body-content` 中提取纯文本更新说明（无第三方 HTML 解析依赖）。
fn extract_release_notes(html: &str) -> String {
    let marker = "data-test-selector=\"body-content\"";
    let Some(pos) = html.find(marker) else {
        return String::new();
    };
    let rest = &html[pos..];
    let Some(gt) = rest.find('>') else {
        return String::new();
    };
    let body_start = pos + gt + 1;
    let body_end = html[body_start..]
        .find("</div>")
        .map(|i| body_start + i)
        .unwrap_or(html.len());
    let raw = &html[body_start..body_end];

    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for ch in raw.chars() {
        if in_tag {
            if ch == '>' {
                let t = tag.trim().to_ascii_lowercase();
                if t.starts_with("br")
                    || t.starts_with("/p")
                    || t.starts_with("/li")
                    || t.starts_with("/h")
                {
                    out.push('\n');
                }
                in_tag = false;
                tag.clear();
            } else {
                tag.push(ch);
            }
        } else if ch == '<' {
            in_tag = true;
        } else {
            out.push(ch);
        }
    }
    let out = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    out.trim().to_string()
}

/// 从 release 页面 HTML 兜底解析 tag 与资产下载链接。
async fn fetch_release_html(client: &reqwest::Client) -> Result<GhRelease, String> {
    let resp = client
        .get(HTML_LATEST)
        .header(reqwest::header::ACCEPT, "text/html")
        .send()
        .await
        .map_err(|e| format!("GitHub Release 页面请求失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub Release 页面返回 {}", resp.status()));
    }
    let final_url = resp.url().to_string();
    let tag = final_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string();
    if !tag.starts_with('v') || tag == "latest" {
        return Err("没有找到可用的 GitHub Release".into());
    }
    let html = resp.text().await.map_err(|e| e.to_string())?;
    let notes = extract_release_notes(&html);
    let assets_url = format!("https://github.com/{REPO}/releases/expanded_assets/{tag}");
    let assets_html = client
        .get(&assets_url)
        .header(reqwest::header::ACCEPT, "text/html")
        .send()
        .await
        .map_err(|e| format!("Release 资产列表请求失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("Release 资产列表返回错误：{e}"))?
        .text()
        .await
        .map_err(|e| e.to_string())?;

    let mut assets: Vec<GhAsset> = Vec::new();
    for part in assets_html.split("href=\"").skip(1) {
        let href = part.split('"').next().unwrap_or("");
        if !href.contains("/releases/download/") {
            continue;
        }
        let name = href.rsplit('/').next().unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        if assets.iter().any(|a| a.name == name) {
            continue;
        }
        assets.push(GhAsset {
            name,
            size: 0,
            browser_download_url: format!("https://github.com{href}"),
        });
    }
    if assets.is_empty() {
        return Err("Release 中没有找到下载资产".into());
    }
    Ok(GhRelease {
        tag_name: tag,
        body: notes,
        published_at: String::new(),
        html_url: final_url,
        assets,
    })
}

async fn fetch_release(client: &reqwest::Client) -> Result<GhRelease, String> {
    match fetch_release_api(client).await {
        Ok(r) if !r.tag_name.is_empty() => Ok(r),
        Ok(_) => fetch_release_html(client).await,
        Err(api_err) => fetch_release_html(client)
            .await
            .map_err(|html_err| format!("{api_err}；{html_err}")),
    }
}

fn name_has(name: &str, needles: &[&str]) -> bool {
    let lower = name.to_ascii_lowercase();
    needles.iter().all(|n| lower.contains(n))
}

fn arch_tokens() -> &'static [&'static str] {
    match std::env::consts::ARCH {
        "x86_64" => &["x86_64", "amd64", "x64"],
        "aarch64" => &["aarch64", "arm64"],
        _ => &[],
    }
}

fn is_aux_asset(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".blockmap") || lower.ends_with(".sha256") || lower.ends_with(".sig")
}

fn pick_asset(assets: &[GhAsset]) -> Option<(GhAsset, String)> {
    // `.blockmap` 等辅助文件和安装包同名（xxx.AppImage.blockmap），必须先排除，
    // 否则更新时可能把索引文件当成安装包下载。
    let assets: Vec<GhAsset> = assets
        .iter()
        .filter(|a| !is_aux_asset(&a.name))
        .cloned()
        .collect();
    let arch = arch_tokens();
    let matching_arch = |name: &str| {
        if arch.is_empty() {
            true
        } else {
            arch.iter().any(|a| name.to_ascii_lowercase().contains(a))
        }
    };

    #[cfg(target_os = "linux")]
    {
        let appimage = assets
            .iter()
            .find(|a| name_has(&a.name, &["appimage"]) && matching_arch(&a.name));
        let deb = assets
            .iter()
            .find(|a| name_has(&a.name, &[".deb"]) && matching_arch(&a.name));
        let raw = assets.iter().find(|a| {
            !a.name.contains('.')
                && matching_arch(&a.name)
                && a.name.to_ascii_lowercase().contains("linux")
        });

        // AppImage 能安全自替换；deb 安装到 /usr/bin 时交给 pkexec；裸二进制则原地替换。
        let is_appimage = std::env::var("APPIMAGE")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .is_some();
        let exe = std::env::current_exe().unwrap_or_default();
        let installed = exe.starts_with("/usr/bin") || exe.starts_with("/opt");
        if is_appimage && let Some(a) = appimage {
            return Some((a.clone(), "appimage".into()));
        }
        if installed && let Some(a) = deb {
            return Some((a.clone(), "deb".into()));
        }
        if let Some(a) = raw {
            return Some((a.clone(), "binary".into()));
        }
        if let Some(a) = appimage {
            return Some((a.clone(), "appimage".into()));
        }
        if let Some(a) = deb {
            return Some((a.clone(), "deb".into()));
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(a) = assets
            .iter()
            .find(|a| name_has(&a.name, &["setup.exe"]) && matching_arch(&a.name))
        {
            return Some((a.clone(), "setup".into()));
        }
        if let Some(a) = assets
            .iter()
            .find(|a| name_has(&a.name, &[".msi"]) && matching_arch(&a.name))
        {
            return Some((a.clone(), "msi".into()));
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(a) = assets
            .iter()
            .find(|a| name_has(&a.name, &[".dmg"]) && matching_arch(&a.name))
        {
            return Some((a.clone(), "dmg".into()));
        }
    }

    None
}

/// 当前启动器版本（设置页展示 / 更新弹窗兜底）。
#[tauri::command]
pub fn launcher_version() -> String {
    current_version()
}

/// 当前运行的二进制是否是 Pro 版。
///
/// 普通版和 Pro 版共用前端资源；普通版的发布包里不能出现“启动器 / 工作室”
/// 外壳，因此由后端按可执行文件名给出权威判断，前端只负责隐藏对应区域。
#[tauri::command]
pub fn is_pro_build() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(stem) = exe.file_stem().map(|s| s.to_string_lossy().to_lowercase()) else {
        return false;
    };
    matches!(
        stem.as_str(),
        "mc-weather-launcher-pro" | "mc weather launcher pro"
    )
}

/// 启动时 / 设置页手动检查更新。网络失败返回 Err，前端静默忽略启动检查。
#[tauri::command]
pub async fn check_launcher_update() -> Result<LauncherUpdate, String> {
    let c = client()?;
    let release = fetch_release(&c).await?;
    let latest = clean_version(&release.tag_name);
    if latest.is_empty() {
        return Err("GitHub Release 版本号为空".into());
    }
    let current = current_version();
    let has_update = is_newer(&latest, &current);
    let picked = if has_update {
        pick_asset(&release.assets)
    } else {
        None
    };
    let (asset_name, asset_url, asset_size, asset_kind) = match picked {
        Some((a, kind)) => (a.name, a.browser_download_url, a.size, kind),
        None => (String::new(), String::new(), 0, String::new()),
    };
    Ok(LauncherUpdate {
        current_version: current,
        latest_version: latest,
        has_update,
        release_url: if release.html_url.is_empty() {
            format!("https://github.com/{REPO}/releases")
        } else {
            release.html_url
        },
        notes: release.body,
        published_at: release.published_at,
        asset_name,
        asset_url,
        asset_size,
        asset_kind,
    })
}

fn safe_asset_name(raw: &str) -> String {
    let base = raw.rsplit('/').next().unwrap_or("launcher-update");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() {
        "launcher-update".into()
    } else {
        cleaned
    }
}

fn updates_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("mcweather-launcher")
        .join("updates")
}

fn validate_asset_url(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "更新下载地址无效".to_string())?;
    if parsed.scheme() != "https" {
        return Err("更新下载地址必须使用 HTTPS".into());
    }
    match parsed.host_str() {
        Some("github.com")
        | Some("objects.githubusercontent.com")
        | Some("release-assets.githubusercontent.com") => Ok(()),
        _ => Err("更新下载地址不是 GitHub 官方域名".into()),
    }
}

/// 下载更新资产到缓存目录；通过 `update-progress` 事件回报进度。
#[tauri::command]
pub async fn download_launcher_update(
    app: AppHandle,
    asset_url: String,
    asset_name: String,
    asset_size: u64,
) -> Result<String, String> {
    validate_asset_url(&asset_url)?;
    let name = safe_asset_name(&asset_name);
    let dir = updates_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建更新目录失败：{e}"))?;
    let dest = dir.join(name);
    // 清掉上次可能残留的坏文件，避免 GitHub 资产无 hash 时被误判为已完成。
    if dest.exists() {
        let ok = asset_size == 0
            || fs::metadata(&dest)
                .map(|m| m.len() == asset_size)
                .unwrap_or(false);
        if !ok {
            let _ = fs::remove_file(&dest);
        }
    }
    let _ = app.emit(
        "update-progress",
        UpdateProgress {
            stage: "download".into(),
            message: "正在下载启动器更新…".into(),
            bytes: 0,
            total: asset_size,
        },
    );

    let c = client()?;
    // 先用 blockmap 尝试块级差量：首次更新或下载源不支持 Range 时自动回退整包。
    let differential = try_differential_download(&app, &c, &asset_url, &dest, asset_size)
        .await
        .unwrap_or(false);
    if differential {
        let size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
        if size > 0 && (asset_size == 0 || size == asset_size) {
            let _ = app.emit(
                "update-progress",
                UpdateProgress {
                    stage: "downloaded".into(),
                    message: "差量更新完成，准备安装…".into(),
                    bytes: size,
                    total: if asset_size > 0 { asset_size } else { size },
                },
            );
            return Ok(dest.to_string_lossy().to_string());
        }
        let _ = fs::remove_file(&dest);
    }
    let dest_for_poll = dest.clone();
    let app_for_poll = app.clone();
    let poll = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let bytes = crate::download::partial_bytes(&dest_for_poll);
            let _ = app_for_poll.emit(
                "update-progress",
                UpdateProgress {
                    stage: "download".into(),
                    message: "正在下载启动器更新…".into(),
                    bytes,
                    total: asset_size,
                },
            );
        }
    });

    let result = crate::download::fetch_to_file(&c, &asset_url, &dest, "", asset_size, 8).await;
    poll.abort();
    result?;

    let size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    if size == 0 || (asset_size > 0 && size != asset_size) {
        return Err(format!(
            "更新包大小校验失败：期望 {asset_size} 字节，实际 {size} 字节"
        ));
    }
    let _ = app.emit(
        "update-progress",
        UpdateProgress {
            stage: "downloaded".into(),
            message: "更新包下载完成，准备安装…".into(),
            bytes: size,
            total: if asset_size > 0 { asset_size } else { size },
        },
    );
    Ok(dest.to_string_lossy().to_string())
}

fn write_helper(script: &str) -> Result<PathBuf, String> {
    let dir = updates_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("apply-update.sh");
    fs::write(&path, script).map_err(|e| format!("写入更新脚本失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("设置更新脚本权限失败：{e}"))?;
    }
    Ok(path)
}

#[cfg(target_os = "linux")]
fn spawn_linux_helper(target: &Path, new_file: &Path, kind: &str) -> Result<(), String> {
    // 先等启动器退出，再替换；替换完成后重新打开。脚本只接受位置参数，避免拼接注入。
    let script = r#"#!/bin/sh
pid="$1"
target="$2"
new="$3"
kind="$4"
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
case "$kind" in
  appimage)
    tmp="${target}.new.$$"
    # 新版 AppImage 统一用 extract-and-run 重启：没有 FUSE 的 Linux（容器、
    # 部分 Kali 精简环境）也能启动，有 FUSE 时只是多解压一次。
    if cp "$new" "$tmp" 2>/dev/null; then
      chmod +x "$tmp" && mv -f "$tmp" "$target" && APPIMAGE_EXTRACT_AND_RUN=1 "$target" >/dev/null 2>&1 &
    elif command -v pkexec >/dev/null 2>&1; then
      pkexec sh -c 'cp "$1" "$2" && chmod +x "$2" && APPIMAGE_EXTRACT_AND_RUN=1 "$2"' sh "$new" "$target" >/dev/null 2>&1 &
    fi
    ;;
  binary)
    tmp="${target}.new.$$"
    if cp "$new" "$tmp" 2>/dev/null; then
      chmod +x "$tmp" && mv -f "$tmp" "$target" && "$target" >/dev/null 2>&1 &
    elif command -v pkexec >/dev/null 2>&1; then
      pkexec sh -c 'cp "$1" "$2" && chmod +x "$2" && "$2"' sh "$new" "$target" >/dev/null 2>&1 &
    fi
    ;;
  deb)
    if command -v pkexec >/dev/null 2>&1; then
      pkexec dpkg -i "$new"
      command -v "$target" >/dev/null 2>&1 && "$target" >/dev/null 2>&1 &
    else
      xdg-open "$new" >/dev/null 2>&1 &
    fi
    ;;
esac
"#;
    let helper = write_helper(script)?;
    Command::new("/bin/sh")
        .arg(&helper)
        .arg(std::process::id().to_string())
        .arg(target)
        .arg(new_file)
        .arg(kind)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动更新脚本失败：{e}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn spawn_windows_helper(new_file: &Path, kind: &str) -> Result<(), String> {
    // 批处理等待本进程退出后静默安装，再尝试启动安装后的程序。
    let script = r#"@echo off
set "pid=%~1"
set "new=%~2"
set "kind=%~3"
:wait
tasklist /FI "PID eq %pid%" 2>nul | find "%pid%" >nul
if not errorlevel 1 (
  timeout /t 1 /nobreak >nul
  goto wait
)
if /I "%kind%"=="setup" (
  start "" "%new%" /S
) else (
  msiexec /i "%new%" /passive /norestart
)
"#;
    let path = updates_dir().join("apply-update.bat");
    fs::create_dir_all(updates_dir()).map_err(|e| e.to_string())?;
    fs::write(&path, script).map_err(|e| format!("写入更新脚本失败：{e}"))?;
    Command::new("cmd")
        .arg("/C")
        .arg(&path)
        .arg(std::process::id().to_string())
        .arg(new_file)
        .arg(kind)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动更新脚本失败：{e}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn spawn_macos_helper(new_file: &Path) -> Result<(), String> {
    Command::new("open")
        .arg(new_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("打开 dmg 失败：{e}"))?;
    Ok(())
}

fn validate_update_path(path: &str) -> Result<PathBuf, String> {
    let raw = PathBuf::from(path);
    let canonical = raw
        .canonicalize()
        .map_err(|e| format!("更新包不存在或不可读：{e}"))?;
    let dir = updates_dir()
        .canonicalize()
        .map_err(|e| format!("更新目录不可用：{e}"))?;
    if !canonical.starts_with(&dir) {
        return Err("更新包路径不在启动器更新目录内".into());
    }
    if !canonical.is_file() {
        return Err("更新包不是文件".into());
    }
    Ok(canonical)
}

/// 退出当前进程并由后台脚本替换 / 安装更新包，安装完成后重新启动。
#[tauri::command]
pub fn install_launcher_update(
    app: AppHandle,
    path: String,
    asset_kind: String,
) -> Result<(), String> {
    let new_file = validate_update_path(&path)?;

    #[cfg(target_os = "linux")]
    {
        let target = std::env::var("APPIMAGE")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .map(|p| p.canonicalize().unwrap_or(p))
            .or_else(|| std::env::current_exe().ok())
            .ok_or_else(|| "无法定位当前启动器可执行文件".to_string())?;
        spawn_linux_helper(&target, &new_file, &asset_kind)?;
        app.exit(0);
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        spawn_windows_helper(&new_file, &asset_kind)?;
        app.exit(0);
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        spawn_macos_helper(&new_file)?;
        app.exit(0);
        return Ok(());
    }

    #[allow(unreachable_code)]
    Err("当前平台不支持自动更新，请到 GitHub Release 手动下载".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn ignores_blockmap_assets_when_picking_installer() {
        assert!(is_aux_asset(
            "MC.Weather.Launcher_0.10.0_amd64.AppImage.blockmap"
        ));
        assert!(is_aux_asset(
            "MC.Weather.Launcher_0.10.0_x64-setup.exe.sha256"
        ));
        assert!(!is_aux_asset("MC.Weather.Launcher_0.10.0_amd64.AppImage"));
        let assets = vec![
            GhAsset {
                name: "MC.Weather.Launcher_0.10.0_amd64.AppImage.blockmap".into(),
                size: 100,
                browser_download_url: "https://github.com/x/y.blockmap".into(),
            },
            GhAsset {
                name: "MC.Weather.Launcher_0.10.0_amd64.AppImage".into(),
                size: 90_000_000,
                browser_download_url: "https://github.com/x/y.AppImage".into(),
            },
        ];
        let picked = pick_asset(&assets).expect("应选中安装包");
        assert_eq!(picked.0.name, "MC.Weather.Launcher_0.10.0_amd64.AppImage");
    }

    #[test]
    fn blockmap_parses_and_indexes_old_blocks() {
        let dir = std::env::temp_dir().join(format!(
            "mcw-blockmap-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let old = dir.join("old.bin");
        let mut bytes = vec![0u8; DEFAULT_BLOCK_SIZE as usize + 128];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        fs::write(&old, &bytes).unwrap();
        let index = index_blocks(&old, DEFAULT_BLOCK_SIZE);
        assert_eq!(index.len(), 2);
        let first = Sha256::digest(&bytes[..DEFAULT_BLOCK_SIZE as usize]);
        let first = hex::encode(first);
        assert_eq!(take_old_block(&mut index.clone(), &first), Some(0));

        let map: BlockMap = serde_json::from_str(&format!(
            r#"{{"format":"mcw-blockmap","version":1,"size":{},"blockSize":{},"sha256":"{}","blocks":["{}","{}"]}}"#,
            bytes.len(),
            DEFAULT_BLOCK_SIZE,
            "0".repeat(64),
            first,
            "1".repeat(64),
        ))
        .unwrap();
        assert_eq!(map.block_size, DEFAULT_BLOCK_SIZE);
        assert_eq!(map.blocks.len(), 2);
        assert_eq!(map.size, bytes.len() as u64);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compares_semver_numerically() {
        assert!(is_newer("0.2.10", "0.2.9"));
        assert!(is_newer("0.3.0", "0.2.99"));
        assert!(!is_newer("0.2.2", "0.2.2"));
        assert!(!is_newer("0.2.2", "0.2.3"));
        assert!(is_newer("v0.2.2", "0.2.1"));
    }

    #[test]
    fn parses_assets_from_html() {
        let html = r#"
        <a href="/TaijiSectLeader/rustmc-launcher/releases/download/v0.2.2/MC.Weather.Launcher_0.2.2_amd64.AppImage">x</a>
        <a href="/TaijiSectLeader/rustmc-launcher/releases/download/v0.2.2/MC.Weather.Launcher_0.2.2_amd64.deb">y</a>
        "#;
        let mut assets = Vec::new();
        for part in html.split("href=\"").skip(1) {
            let href = part.split('"').next().unwrap_or("");
            if href.contains("/releases/download/") {
                assets.push(GhAsset {
                    name: href.rsplit('/').next().unwrap().to_string(),
                    size: 0,
                    browser_download_url: format!("https://github.com{href}"),
                });
            }
        }
        assert_eq!(assets.len(), 2);
        assert_eq!(assets[0].name, "MC.Weather.Launcher_0.2.2_amd64.AppImage");
    }

    #[test]
    fn extracts_release_notes_from_html() {
        let html = r#"<div data-test-selector="body-content" class="markdown-body"><h2>v0.2.2</h2>
<p>模组前置与<b>发布通道</b></p><ul><li>启动器自更新</li></ul></div>"#;
        let notes = extract_release_notes(html);
        assert!(notes.contains("v0.2.2"));
        assert!(notes.contains("模组前置与发布通道"));
        assert!(notes.contains("启动器自更新"));
    }

    #[test]
    fn sanitizes_asset_names() {
        assert_eq!(safe_asset_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_asset_name("a b.AppImage"), "a b.AppImage");
        assert_eq!(safe_asset_name(""), "launcher-update");
    }

    #[test]
    fn rejects_non_github_update_urls() {
        assert!(validate_asset_url("https://github.com/a/b").is_ok());
        assert!(validate_asset_url("https://objects.githubusercontent.com/a").is_ok());
        assert!(validate_asset_url("http://github.com/a").is_err());
        assert!(validate_asset_url("https://evil.example/a").is_err());
    }
}
