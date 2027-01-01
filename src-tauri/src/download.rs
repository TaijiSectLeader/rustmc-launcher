//! 文件下载内核：支持单文件多线程分片、流式落盘与 SHA-1 校验。
//!
//! 行为约定：
//! - 已存在且校验通过的文件直接跳过（断点续传的基础）
//! - 服务器支持 `Range` 且文件较大时，按线程数切片并发下载，最后按序合并
//! - 服务器不支持 `Range` 时退回单连接流式下载，不影响功能
//! - 全程不把整个文件读进内存，避免 200MB+ 资源撑爆内存

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::StreamExt;
use sha1::{Digest, Sha1};

/// 小于该大小的文件不分片：切片开销大于收益。
const SEG_MIN_SIZE: u64 = 1024 * 1024;
/// 单片最小字节数，避免把 1MB 文件切成 256 片。
const SEG_MIN_CHUNK: u64 = 256 * 1024;
/// 线程数硬上限，与设置页保持一致。
pub const MAX_THREADS: usize = 256;
/// 下载临时目录序号，保证同一纳秒内并发下载也不会共用目录。
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 把线程数收敛到合法区间。
pub fn clamp_threads(threads: usize) -> usize {
    threads.clamp(1, MAX_THREADS)
}

/// 统一的下载 HTTP 客户端。
///
/// 必须设置连接超时和单次读取超时：镜像或 CDN 偶发挂起时，默认客户端
/// 会让一个分片任务占住并发槽位很久，表现为“安装卡住、几十分钟不动”。
/// 这里不设置总超时，避免大文件在慢速网络上被整体误杀。
pub fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("MCWeatherLauncher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(20))
        .pool_idle_timeout(Duration::from_secs(90))
        // 支持 HTTP/2 多路复用：几十个小资源可以共用一条 TLS 连接，
        // 避免每个文件都重新握手，镜像线路波动时也更快回退。
        .http2_adaptive_window(true)
        .gzip(true)
        .tcp_keepalive(Duration::from_secs(60))
        .pool_max_idle_per_host(64)
        .build()
        .map_err(|e| format!("创建下载客户端失败：{e}"))
}

/// 计算某个文件应切成几片。
///
/// 同时受线程数、分片下限与硬上限约束；小文件恒为 1。
pub fn segments_for(size: u64, threads: usize) -> usize {
    let threads = clamp_threads(threads);
    if threads <= 1 || size < SEG_MIN_SIZE {
        return 1;
    }
    let by_chunk = (size / SEG_MIN_CHUNK).max(1) as usize;
    threads.min(by_chunk).clamp(1, MAX_THREADS)
}

/// 远端文件的探测结果。
#[derive(Debug, Clone, Copy)]
pub struct RemoteMeta {
    pub size: u64,
    pub ranges: bool,
}

/// 流式计算文件 SHA-1。
pub fn file_sha1(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha1::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return None,
        }
    }
    Some(hex::encode(hasher.finalize()))
}

/// 文件是否已完整存在（有校验和时按 SHA-1 判断）。
///
/// 启动前供给会把全部依赖库与资源对象过一遍：文件没变过（大小、修改时间与
/// 上次校验时一致）就直接命中校验缓存，只做一次 stat；只有新增或被改动过的
/// 文件才真的读盘重新算 SHA-1。
pub fn file_ok(path: &Path, expected_sha1: &str, expected_size: u64) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 {
        return false;
    }
    if expected_size > 0 && meta.len() != expected_size {
        return false;
    }
    if expected_sha1.is_empty() {
        return true;
    }
    if crate::verify_cache::matches_expected(path, &meta, expected_sha1) {
        return true;
    }
    match file_sha1(path) {
        Some(h) if h.eq_ignore_ascii_case(expected_sha1) => {
            crate::verify_cache::remember(path, &meta, &h);
            true
        }
        _ => false,
    }
}

/// 探测远端大小与是否支持分片。
///
/// 用 `Range: bytes=0-0` 而不是 HEAD：部分 CDN 对 HEAD 返回 403/405。
pub async fn probe(client: &reqwest::Client, url: &str) -> Result<RemoteMeta, String> {
    crate::cancel::check()?;
    let resp = client
        .get(url)
        .header(reqwest::header::RANGE, "bytes=0-0")
        .send()
        .await
        .map_err(|e| format!("探测失败 {url}：{e}"))?;
    crate::cancel::check()?;

    let status = resp.status();
    if status == reqwest::StatusCode::PARTIAL_CONTENT {
        let total = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(0);
        return Ok(RemoteMeta {
            size: total,
            ranges: true,
        });
    }
    if !status.is_success() {
        return Err(format!("探测失败 {url}：HTTP {status}"));
    }
    let size = resp.content_length().unwrap_or(0);
    Ok(RemoteMeta {
        size,
        ranges: false,
    })
}

/// 单连接流式下载到 `part` 文件（一次尝试）。
async fn download_stream_once(
    client: &reqwest::Client,
    url: &str,
    part: &Path,
) -> Result<(), String> {
    crate::cancel::check()?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("下载失败 {url}：{e}"))?
        .error_for_status()
        .map_err(|e| format!("下载失败 {url}：{e}"))?;

    let mut file = fs::File::create(part).map_err(|e| format!("创建临时文件失败：{e}"))?;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        crate::cancel::check()?;
        let chunk = chunk.map_err(|e| format!("读取失败 {url}：{e}"))?;
        file.write_all(&chunk)
            .map_err(|e| format!("写入失败：{e}"))?;
    }
    crate::cancel::check()?;
    file.flush().map_err(|e| e.to_string())
}

/// 单连接流式下载。CDN / 代理偶尔会在传输中途断开，这里整体重试 3 次，
/// 每次重新创建 `.part`，避免把半截文件当成完整文件。
async fn download_stream(
    client: &reqwest::Client,
    url: &str,
    part: &Path,
    attempts: u32,
) -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..attempts {
        if crate::cancel::cancelled() {
            let _ = fs::remove_file(part);
            return Err(crate::cancel::CANCELED.to_string());
        }
        match download_stream_once(client, url, part).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = e;
                let _ = fs::remove_file(part);
                if crate::cancel::is_cancel_error(&last_err) {
                    return Err(last_err);
                }
                if attempt + 1 < attempts {
                    tokio::time::sleep(std::time::Duration::from_millis(300 * (attempt as u64 + 1))).await;
                }
            }
        }
    }
    Err(format!("下载失败（已重试 {attempts} 次）：{last_err}"))
}

/// 下载一个字节区间到指定分片文件，失败重试若干次。
async fn download_segment(
    client: &reqwest::Client,
    url: &str,
    start: u64,
    end: u64,
    part: PathBuf,
    attempts: u32,
) -> Result<(), String> {
    let want = end - start + 1;
    let mut last_err = String::new();
    for attempt in 0..attempts {
        if crate::cancel::cancelled() {
            let _ = fs::remove_file(&part);
            return Err(crate::cancel::CANCELED.to_string());
        }
        let result = async {
            crate::cancel::check()?;
            let resp = client
                .get(url)
                .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
                .send()
                .await
                .map_err(|e| format!("分片请求失败：{e}"))?;
            if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                return Err(format!("分片状态异常：HTTP {}", resp.status()));
            }
            let mut file = fs::File::create(&part).map_err(|e| format!("创建分片失败：{e}"))?;
            let mut written = 0u64;
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                crate::cancel::check()?;
                let chunk = chunk.map_err(|e| format!("分片读取失败：{e}"))?;
                written += chunk.len() as u64;
                file.write_all(&chunk)
                    .map_err(|e| format!("分片写入失败：{e}"))?;
            }
            crate::cancel::check()?;
            file.flush().map_err(|e| e.to_string())?;
            if written != want {
                return Err(format!("分片长度不符：期望 {want} 实际 {written}"));
            }
            Ok::<(), String>(())
        }
        .await;
        match result {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = e;
                let _ = fs::remove_file(&part);
                if crate::cancel::is_cancel_error(&last_err) {
                    return Err(last_err);
                }
                // 简单退避，避免瞬时故障直接失败。
                if attempt + 1 < attempts {
                    tokio::time::sleep(std::time::Duration::from_millis(200 * (attempt as u64 + 1))).await;
                }
            }
        }
    }
    Err(format!("分片下载失败（已重试 {attempts} 次）：{last_err}"))
}

/// 按顺序把分片合并为完整文件。
fn merge_parts(parts: &[PathBuf], dest: &Path) -> Result<(), String> {
    let mut out = fs::File::create(dest).map_err(|e| format!("创建合并文件失败：{e}"))?;
    let mut buf = vec![0u8; 256 * 1024];
    for part in parts {
        crate::cancel::check()?;
        let mut f = fs::File::open(part).map_err(|e| format!("打开分片失败：{e}"))?;
        loop {
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        }
    }
    out.flush().map_err(|e| e.to_string())
}

/// 校验并原子落盘。
fn finalize(tmp: &Path, dest: &Path, sha1: &str, size: u64) -> Result<(), String> {
    crate::cancel::check()?;
    let meta = fs::metadata(tmp).map_err(|e| format!("读取临时文件失败：{e}"))?;
    if size > 0 && meta.len() != size {
        let _ = fs::remove_file(tmp);
        return Err(format!("大小不符：期望 {size} 实际 {}", meta.len()));
    }
    if !sha1.is_empty() {
        let got = file_sha1(tmp).ok_or_else(|| "校验读取失败".to_string())?;
        if !got.eq_ignore_ascii_case(sha1) {
            let _ = fs::remove_file(tmp);
            return Err(format!("校验失败：期望 {sha1} 实际 {got}"));
        }
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::rename(tmp, dest).map_err(|e| format!("落盘失败：{e}"))?;
    // 刚校验过的文件直接记进校验缓存，下次启动不必再读一遍。
    crate::verify_cache::remember_written(dest, sha1);
    Ok(())
}

/// 下载一个文件到目标路径（已存在且校验通过时跳过）。
///
/// `threads` 为允许使用的最大并发分片数，调用方通常传入设置里的线程数。
/// 统计单个目标文件尚未合并的分片/临时文件字节数。
///
/// `fetch_to_file` 落盘时使用 `<stem>.part` 或 `<stem>.part.N`，
/// 任务栏轮询这个值就能显示实时速度，而不必改动下载器内部实现。
/// 统计 `dir` 下与 stem 匹配的 `.part` 文件；镜像回退时临时文件在
/// `.mcw-dl-*` 子目录里，因此最多向下看两层。
fn sum_part_bytes(dir: &Path, stem: &str, depth: u8) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_file() {
            if !stem.is_empty() && name.starts_with(stem) && name.contains(".part") {
                total += meta.len();
            }
        } else if depth > 0 && name.starts_with(".mcw-dl-") {
            total += sum_part_bytes(&entry.path(), stem, depth - 1);
        }
    }
    total
}

pub fn partial_bytes(dest: &Path) -> u64 {
    let Some(parent) = dest.parent() else {
        return 0;
    };
    let stem = dest
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    sum_part_bytes(parent, &stem, 2)
}

pub async fn fetch_to_file(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_sha1: &str,
    expected_size: u64,
    threads: usize,
) -> Result<(), String> {
    fetch_to_file_tries(client, url, dest, expected_sha1, expected_size, threads, 3).await
}

/// 与 `fetch_to_file` 相同，但允许指定单次尝试次数。
///
/// `fetch_to_file_any` / `run_job` 用它让“备用源”只快速试一次就切换，
/// 避免镜像线路挂起时每个文件都在坏线路上等待三次重试。
pub(crate) async fn fetch_to_file_tries(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_sha1: &str,
    expected_size: u64,
    threads: usize,
    attempts: u32,
) -> Result<(), String> {
    crate::cancel::check()?;
    if file_ok(dest, expected_sha1, expected_size) {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    // 资源文件数量通常有几千个，而且大小、SHA-1、目标大小在资源索引里
    // 已经全部知道。此时再为每个文件发一次 `Range: bytes=0-0` 探测，
    // 等于把请求数翻倍，几千个小文件会因此多花好几分钟。
    // 只有大小未知，或确实需要判断大文件是否支持分片时才探测。
    let need_probe = expected_size == 0 || (threads > 1 && expected_size >= SEG_MIN_SIZE);
    let meta = if need_probe {
        probe(client, url).await.unwrap_or(RemoteMeta {
            size: 0,
            ranges: false,
        })
    } else {
        RemoteMeta {
            size: expected_size,
            ranges: false,
        }
    };
    let size = if expected_size > 0 {
        expected_size
    } else {
        meta.size
    };
    let segs = if need_probe && meta.ranges {
        segments_for(size, threads)
    } else {
        1
    };

    let tmp = dest.with_extension("part");
    if segs <= 1 {
        download_stream(client, url, &tmp, attempts).await?;
        return finalize(&tmp, dest, expected_sha1, size);
    }

    // 分片并发下载：每片独立文件，最后按序合并。
    let chunk = size.div_ceil(segs as u64);
    let mut parts: Vec<(u64, PathBuf)> = Vec::with_capacity(segs);
    let mut tasks = Vec::with_capacity(segs);
    for i in 0..segs as u64 {
        let start = i * chunk;
        if start >= size {
            break;
        }
        let end = ((i + 1) * chunk - 1).min(size - 1);
        let part = dest.with_extension(format!("part.{i}"));
        parts.push((i, part.clone()));
        tasks.push((start, end, part));
    }

    let mut stream = futures::stream::iter(tasks.into_iter().map(|(start, end, part)| {
        let client = client.clone();
        let url = url.to_string();
        async move { download_segment(&client, &url, start, end, part, attempts).await }
    }))
    .buffer_unordered(clamp_threads(threads));

    while let Some(result) = stream.next().await {
        if let Err(err) = result {
            for (_, part) in &parts {
                let _ = fs::remove_file(part);
            }
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
    }

    if let Err(err) = crate::cancel::check() {
        for (_, part) in &parts {
            let _ = fs::remove_file(part);
        }
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }

    let ordered: Vec<PathBuf> = {
        let mut indexed: Vec<(u64, PathBuf)> = parts;
        indexed.sort_by_key(|(i, _)| *i);
        indexed.into_iter().map(|(_, p)| p).collect()
    };
    let result = merge_parts(&ordered, &tmp);
    for p in &ordered {
        let _ = fs::remove_file(p);
    }
    if let Err(err) = result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    finalize(&tmp, dest, expected_sha1, size)
}

/// 按候选 URL 顺序下载，成功一个即返回；用于镜像失败自动回退官方源。
pub async fn fetch_to_file_any(
    client: &reqwest::Client,
    urls: &[String],
    dest: &Path,
    expected_sha1: &str,
    expected_size: u64,
    threads: usize,
) -> Result<(), String> {
    if file_ok(dest, expected_sha1, expected_size) {
        return Ok(());
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    // 每个候选 URL 使用独立的临时目录：上一个源失败后，仍在收尾的分片任务
    // 不会误删下一个源刚创建的分片文件（镜像回退时曾出现这种竞态）。
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_dir = parent.join(format!(".mcw-dl-{}-{stamp}-{seq}", std::process::id()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建下载临时目录失败：{e}"))?;
    let file_name = dest
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_else(|| "download".into());
    let temp_dest = temp_dir.join(file_name);

    let mut last_err = String::new();
    let candidate_count = urls.len();
    for (idx, url) in urls.iter().enumerate() {
        if crate::cancel::cancelled() {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(crate::cancel::CANCELED.to_string());
        }
        // 清掉上一个源留下的半成品，保证本次从干净状态开始。
        if let Ok(entries) = fs::read_dir(&temp_dir) {
            for entry in entries.flatten() {
                let _ = fs::remove_file(entry.path());
            }
        }
        // 非最后一个候选（通常是镜像）只快速尝试 1 次；失败立刻换下一个源。
        // 最后一个候选保留 3 次重试，保证偶发断流仍能下载成功。
        let attempts = if idx + 1 < candidate_count { 1 } else { 3 };
        match fetch_to_file_tries(
            client,
            url,
            &temp_dest,
            expected_sha1,
            expected_size,
            threads,
            attempts,
        )
        .await
        {
            Ok(()) => {
                if dest.exists() {
                    let _ = fs::remove_file(dest);
                }
                fs::rename(&temp_dest, dest).map_err(|e| format!("落盘失败：{e}"))?;
                let _ = fs::remove_dir_all(&temp_dir);
                return Ok(());
            }
            Err(e) => {
                if crate::cancel::is_cancel_error(&e) {
                    let _ = fs::remove_dir_all(&temp_dir);
                    return Err(e);
                }
                last_err = e;
            }
        }
    }
    let _ = fs::remove_dir_all(&temp_dir);
    if last_err.is_empty() {
        Err("没有可用的下载地址".into())
    } else {
        Err(last_err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_respect_limits() {
        assert_eq!(segments_for(100, 256), 1, "小文件不分片");
        assert_eq!(segments_for(1024 * 1024, 256), 4, "1MB 按 256KB 分片");
        assert_eq!(segments_for(100 * 1024 * 1024, 8), 8, "大文件按线程数分片");
        assert_eq!(
            segments_for(100 * 1024 * 1024, 9999),
            256,
            "线程数硬上限 256"
        );
        assert_eq!(segments_for(100 * 1024 * 1024, 0), 1, "0 线程退化为单线程");
    }

    /// 端到端：用真实客户端 jar 跑多线程分片下载，校验 SHA-1 与大小。
    #[test]
    #[ignore = "需要联网"]
    fn e2e_multi_thread_download() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let vjson = std::fs::read_to_string(
                crate::versions::instance_dir("1.20.4").join("version.json"),
            )
            .expect("缺少 1.20.4 的 version.json，请先下载该版本");
            let v: serde_json::Value = serde_json::from_str(&vjson).unwrap();
            let client_json = &v["downloads"]["client"];
            let url = client_json["url"].as_str().unwrap().to_string();
            let sha1 = client_json["sha1"].as_str().unwrap_or("").to_string();
            let size = client_json["size"].as_u64().unwrap_or(0);
            assert!(size > 10 * 1024 * 1024, "客户端 jar 应大于 10MB");

            let dest = std::env::temp_dir().join("mcw_dl_multi_test.jar");
            let _ = std::fs::remove_file(&dest);

            let client = reqwest::Client::builder()
                .user_agent("MCWeatherLauncher/test")
                .build()
                .unwrap();
            let meta = probe(&client, &url).await.unwrap();
            println!("远端大小 {} 支持分片 {}", meta.size, meta.ranges);
            let threads: usize = std::env::var("MCW_TEST_THREADS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(32);
            let segs = segments_for(meta.size.max(size), threads);
            println!("线程 {threads} 分片数 {segs}");
            assert!(segs > 1, "大文件应当分片下载");

            let start = std::time::Instant::now();
            fetch_to_file(&client, &url, &dest, &sha1, size, threads)
                .await
                .expect("多线程下载失败");
            println!("耗时 {:?}", start.elapsed());

            let got = file_sha1(&dest).unwrap();
            assert_eq!(got, sha1, "SHA-1 不一致");
            assert_eq!(std::fs::metadata(&dest).unwrap().len(), size);

            // 再跑一次应直接跳过（断点续传判定）。
            let again = std::time::Instant::now();
            fetch_to_file(&client, &url, &dest, &sha1, size, threads)
                .await
                .unwrap();
            println!("二次调用（应跳过）耗时 {:?}", again.elapsed());
            let _ = std::fs::remove_file(&dest);
        });
    }

    #[test]
    fn threads_are_clamped() {
        assert_eq!(clamp_threads(0), 1);
        assert_eq!(clamp_threads(64), 64);
        assert_eq!(clamp_threads(1000), MAX_THREADS);
    }

    #[test]
    fn partial_bytes_sees_mirror_temp_directory() {
        let dir = std::env::temp_dir().join(format!(
            "mcw-part-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let temp = dir.join(".mcw-dl-test");
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::write(temp.join("game.jar.part.0"), vec![0u8; 1024]).unwrap();
        std::fs::write(temp.join("other.jar.part.0"), vec![0u8; 2048]).unwrap();
        assert_eq!(partial_bytes(&dir.join("game.jar")), 1024);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn fetch_stops_before_network_when_task_is_cancelled() {
        let client = reqwest::Client::new();
        let dest = std::env::temp_dir().join("mcw_cancel_test.jar");
        let err = crate::cancel::with_task(Some("cancel-test".into()), async {
            assert!(crate::cancel::cancel("cancel-test"));
            fetch_to_file(&client, "https://example.invalid/a.jar", &dest, "", 0, 1).await
        })
        .await
        .unwrap_err();
        assert!(
            crate::cancel::is_cancel_error(&err),
            "应返回取消错误：{err}"
        );
        assert!(!dest.exists());
    }
}
