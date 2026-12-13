//! Java 运行时检测与便携 JRE 下载。

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::model::JavaEntry;
use crate::paths;

/// 同一进程内串行化 JRE 下载，避免自动补装与手动下载同时改同一个目录。
static JAVA_DOWNLOAD_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Adoptium 国内镜像。按顺序尝试，任一可用即可；不再只依赖清华一个站。
const ADOPTIUM_MIRRORS: &[(&str, &str)] = &[
    ("清华 TUNA", "https://mirrors.tuna.tsinghua.edu.cn/Adoptium"),
    ("南京大学", "https://mirror.nju.edu.cn/adoptium"),
    ("兰州大学", "https://mirrors.lzu.edu.cn/adoptium"),
];

/// 从 `java -version` 输出解析主版本号。
fn parse_major(version_line: &str) -> u32 {
    // 形如 `openjdk version "17.0.9"`、`java version "1.8.0_381"`、`openjdk 21.0.1 2023-10-17`。
    let first = version_line
        .split_whitespace()
        .find(|s| s.contains('.'))
        .unwrap_or("");
    let num = first.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
    let mut parts = num.split('.');
    match parts.next().and_then(|s| s.parse::<u32>().ok()) {
        Some(1) => parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(1),
        Some(major) => major,
        None => 0,
    }
}

/// 解析 `1.20.1` 形式的 MC 版本号为 (主, 次, 修订)。
fn parse_mc_version(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.split('.');
    let a = it.next()?.parse().ok()?;
    let b = it.next().unwrap_or("0").parse().ok()?;
    let c = it.next().unwrap_or("0").parse().ok()?;
    Some((a, b, c))
}

/// 根据 MC 版本返回推荐的 Java 主版本号。
///
/// 对照官方与主流启动器规则：≤1.16.5 → 8；1.17 → 16；1.18–1.20.4 → 17；
/// 1.20.5–1.21.x → 21；26.x → 25。
pub fn required_major(mc_version: &str) -> Option<u32> {
    let (a, b, c) = parse_mc_version(mc_version)?;
    if a != 1 {
        return None;
    }
    Some(match b {
        17 => 16,
        18 | 19 => 17,
        20 => {
            if c >= 5 {
                21
            } else {
                17
            }
        }
        21..=25 => 21,
        26..=29 => 25,
        _ => 8,
    })
}

/// `java` 可执行文件名。
fn java_bin_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "java.exe"
    } else {
        "java"
    }
}

/// 检查路径是否存在且具备可执行权限。
fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// 探测某个 java 可执行文件的版本信息（3 秒超时，避免卡死）。
pub fn probe_path(java_path: &Path) -> Option<JavaEntry> {
    if !is_executable(java_path) {
        return None;
    }
    let mut child = Command::new(java_path)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }

    let mut out = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        out.push_str(&String::from_utf8_lossy(&buf));
    }
    if out.trim().is_empty()
        && let Some(mut stdout) = child.stdout.take()
    {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        out.push_str(&String::from_utf8_lossy(&buf));
    }

    let line = out.lines().next()?.trim().to_string();
    let major = parse_major(&line);
    if major == 0 {
        return None;
    }
    let version = line
        .trim_start_matches("openjdk version ")
        .trim_start_matches("openjdk ")
        .trim_start_matches("java version ")
        .trim_start_matches("java ")
        .trim()
        .to_string();

    let lower = out.to_lowercase();
    let vendor = if lower.contains("graalvm") {
        "GraalVM"
    } else if lower.contains("microsoft") {
        "Microsoft"
    } else if lower.contains("zulu") {
        "Azul Zulu"
    } else if lower.contains("temurin") || lower.contains("adoptium") {
        "Eclipse Temurin"
    } else if lower.contains("corretto") {
        "Amazon Corretto"
    } else if lower.contains("openjdk") {
        "OpenJDK"
    } else {
        ""
    };

    Some(JavaEntry {
        major,
        path: java_path.to_string_lossy().into_owned(),
        version,
        vendor: vendor.to_string(),
    })
}

/// 扫描目录下的一层子目录，收集其中的 `bin/java`。
fn scan_one_level(base: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let candidate = entry.path().join("bin").join(java_bin_name());
        if is_executable(&candidate) {
            out.push(candidate);
        }
    }
}

/// 展开通配前缀（如 `Program Files/Java/*`）形式的一层目录。
#[allow(dead_code)]
fn scan_glob_prefix(base: &Path, out: &mut Vec<PathBuf>) {
    scan_one_level(base, out);
}

/// 从 PATH 环境变量查找 java。
fn scan_path_env(out: &mut Vec<PathBuf>) {
    let Some(path) = std::env::var_os("PATH") else {
        return;
    };
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(java_bin_name());
        if is_executable(&candidate) {
            out.push(candidate);
        }
    }
}

/// macOS 上使用 `/usr/libexec/java_home -V` 列出所有 JDK。
#[cfg(target_os = "macos")]
fn scan_macos_java_home(out: &mut Vec<PathBuf>) {
    let output = Command::new("/usr/libexec/java_home")
        .arg("-V")
        .stdin(Stdio::null())
        .output();
    if let Ok(outp) = output {
        let text = String::from_utf8_lossy(&outp.stderr);
        for line in text.lines() {
            if let Some(start) = line.find("/Library/Java/") {
                let path = line[start..].trim();
                let candidate = Path::new(path)
                    .join("Contents/Home/bin")
                    .join(java_bin_name());
                if is_executable(&candidate) {
                    out.push(candidate);
                }
            }
        }
    }
}

/// 收集候选 Java 路径：自定义路径 + 环境变量 + 各平台常见安装目录。
fn candidate_paths() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();

    let cfg = crate::config::load();
    if !cfg.custom_java_path.is_empty() {
        out.push(PathBuf::from(&cfg.custom_java_path));
    }

    // JAVA_HOME 优先。
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        let candidate = PathBuf::from(home).join("bin").join(java_bin_name());
        if is_executable(&candidate) {
            out.push(candidate);
        }
    }

    // 启动器自带的便携 JRE（解压后通常是 jre-17/<jdk 目录>/bin/java，需要向下找）。
    if let Ok(entries) = fs::read_dir(paths::jre_dir()) {
        for entry in entries.flatten() {
            // 下载器解压用的隐藏临时目录不是可用的 Java 运行时。
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(".mcw-jre-")
            {
                continue;
            }
            if let Some(home) = find_java_home(&entry.path(), 4) {
                out.push(home.join("bin").join(java_bin_name()));
            }
        }
    }

    scan_path_env(&mut out);

    #[cfg(target_os = "linux")]
    {
        for dir in ["/usr/lib/jvm", "/usr/java", "/opt/java", "/opt/jdk", "/opt"] {
            scan_one_level(Path::new(dir), &mut out);
        }
        if let Some(home) = dirs::home_dir() {
            scan_one_level(&home.join(".sdkman/candidates/java"), &mut out);
            scan_one_level(&home.join(".jdks"), &mut out);
            scan_one_level(&home.join(".gradle/jdks"), &mut out);
        }
    }

    #[cfg(target_os = "windows")]
    {
        let mut roots: Vec<PathBuf> = Vec::new();
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(v) = std::env::var_os(var) {
                roots.push(PathBuf::from(v));
            }
        }
        for root in roots {
            for sub in [
                "Java",
                "Eclipse Adoptium",
                "Eclipse Foundation",
                "Microsoft",
                "Zulu",
                "BellSoft",
                "Amazon Corretto",
                "Semeru",
                "Programs/Eclipse Adoptium",
            ] {
                scan_glob_prefix(&root.join(sub), &mut out);
            }
            // 便携 JRE 常见布局：<root>/jdk-21/bin/java.exe
            scan_one_level(&root, &mut out);
        }
    }

    #[cfg(target_os = "macos")]
    {
        scan_one_level(Path::new("/Library/Java/JavaVirtualMachines"), &mut out);
        if let Some(home) = dirs::home_dir() {
            scan_one_level(&home.join("Library/Java/JavaVirtualMachines"), &mut out);
            scan_one_level(&home.join(".sdkman/candidates/java"), &mut out);
        }
        for dir in ["/opt/homebrew/opt", "/usr/local/opt"] {
            let base = Path::new(dir);
            if let Ok(entries) = fs::read_dir(base) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.contains("openjdk") || name.contains("jdk") {
                        let candidate = entry.path().join("bin").join(java_bin_name());
                        if is_executable(&candidate) {
                            out.push(candidate);
                        }
                        let libexec = entry
                            .path()
                            .join("libexec/openjdk.jdk/Contents/Home/bin")
                            .join(java_bin_name());
                        if is_executable(&libexec) {
                            out.push(libexec);
                        }
                    }
                }
            }
        }
        scan_macos_java_home(&mut out);
    }

    // macOS 的 JavaVirtualMachines 目录下是 `*.jdk/Contents/Home/bin/java`，补一层。
    #[cfg(target_os = "macos")]
    {
        for base in [
            PathBuf::from("/Library/Java/JavaVirtualMachines"),
            dirs::home_dir()
                .unwrap_or_default()
                .join("Library/Java/JavaVirtualMachines"),
        ] {
            if let Ok(entries) = fs::read_dir(&base) {
                for entry in entries.flatten() {
                    let candidate = entry.path().join("Contents/Home/bin").join(java_bin_name());
                    if is_executable(&candidate) {
                        out.push(candidate);
                    }
                }
            }
        }
    }

    out
}

/// `java -version` 检测缓存。JDK 可执行文件很大，探测一次通常要几十到几百毫秒；
/// 路径、大小、mtime 都没变时直接复用上次结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct JavaCacheEntry {
    path: String,
    size: u64,
    modified: u64,
    entry: JavaEntry,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct JavaCacheFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: Vec<JavaCacheEntry>,
}

const JAVA_CACHE_VERSION: u32 = 1;

fn java_cache_file() -> PathBuf {
    paths::root_dir().join("java-cache.json")
}

fn file_stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(u64::MAX as u128) as u64)
        .unwrap_or(0);
    Some((meta.len(), modified))
}

fn load_java_cache() -> HashMap<String, JavaCacheEntry> {
    let Ok(text) = fs::read_to_string(java_cache_file()) else {
        return HashMap::new();
    };
    let Ok(file) = serde_json::from_str::<JavaCacheFile>(&text) else {
        return HashMap::new();
    };
    if file.version != JAVA_CACHE_VERSION {
        return HashMap::new();
    }
    file.entries
        .into_iter()
        .map(|entry| (entry.path.clone(), entry))
        .collect()
}

fn save_java_cache(cache: &HashMap<String, JavaCacheEntry>) {
    let mut entries = cache.values().cloned().collect::<Vec<_>>();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let file = JavaCacheFile {
        version: JAVA_CACHE_VERSION,
        entries,
    };
    if let Ok(text) = serde_json::to_string(&file) {
        let _ = fs::write(java_cache_file(), text);
    }
}

/// 检测系统中可用的 Java 运行时；命中缓存时不再执行 `java -version`。
fn detect_java_inner(force: bool) -> Vec<JavaEntry> {
    let cached = if force {
        HashMap::new()
    } else {
        load_java_cache()
    };
    let mut next_cache = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for p in candidate_paths() {
        let key_path = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        let key = key_path.to_string_lossy().into_owned();
        if !seen.insert(key.clone()) {
            continue;
        }
        let Some((size, modified)) = file_stamp(&key_path) else {
            continue;
        };
        let entry = cached
            .get(&key)
            .filter(|old| old.size == size && old.modified == modified)
            .map(|old| old.entry.clone())
            .or_else(|| probe_path(&p));
        let Some(entry) = entry else {
            continue;
        };
        next_cache.insert(
            key.clone(),
            JavaCacheEntry {
                path: key,
                size,
                modified,
                entry: entry.clone(),
            },
        );
        out.push(entry);
    }
    // 只在探测结果变化时落盘，避免每次打开 Java 页都写配置目录。
    let changed = next_cache.len() != cached.len()
        || next_cache.iter().any(|(key, value)| {
            cached
                .get(key)
                .map(|old| {
                    old.size != value.size
                        || old.modified != value.modified
                        || old.entry.version != value.entry.version
                        || old.entry.major != value.entry.major
                })
                .unwrap_or(true)
        });
    if changed {
        save_java_cache(&next_cache);
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.major));
    out
}

/// 检测系统中可用的 Java 运行时（带缓存）。
#[tauri::command]
pub fn detect_java() -> Vec<JavaEntry> {
    detect_java_inner(false)
}

/// 忽略缓存重新执行 `java -version`，供 Java 页「重新检测」使用。
#[tauri::command]
pub fn refresh_java() -> Vec<JavaEntry> {
    let _ = fs::remove_file(java_cache_file());
    detect_java_inner(true)
}

/// Adoptium 下载地址中使用的系统名。
fn adoptium_os() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    }
}

/// Adoptium 下载地址中使用的架构名。
fn adoptium_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        _ => "x64",
    }
}

/// 在解压目录中查找 `bin/java`。
fn find_java_home(root: &Path, depth: usize) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let candidate = root.join("bin").join(java_bin_name());
    if is_executable(&candidate) {
        return Some(root.to_path_buf());
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && let Some(found) = find_java_home(&path, depth - 1)
        {
            return Some(found);
        }
    }
    None
}

fn extract_zip_file(path: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(path).map_err(|e| format!("打开 JRE 压缩包失败：{e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let out = dest.join(&name);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut file = fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut file).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn extract_tar_gz_file(path: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(path).map_err(|e| format!("打开 JRE 压缩包失败：{e}"))?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);
    archive.unpack(dest).map_err(|e| e.to_string())?;
    Ok(())
}

/// Adoptium 镜像的目录层级是 `jre/<arch>/<os>/`，不是官方 API 的
/// `jre/<os>/<arch>/`；拼错会 404，然后被迫回退到会重定向 GitHub 的官方源。
#[cfg(test)]
fn adoptium_mirror_base(major: u32) -> String {
    format!(
        "{}/{major}/jre/{}/{}/",
        ADOPTIUM_MIRRORS[0].1,
        adoptium_arch(),
        adoptium_os()
    )
}

/// Adoptium 官方“最新版本”直链。即使 API 元数据接口不可用，这个地址通常也能
/// 通过 302 拿到文件；作为最后一个兜底源。
fn adoptium_official_direct(major: u32) -> String {
    format!(
        "https://api.adoptium.net/v3/binary/latest/{major}/ga/{}/{}/jre/hotspot/normal/eclipse",
        adoptium_os(),
        adoptium_arch()
    )
}

/// 一次 JRE 下载尝试使用的源。
#[derive(Debug, Clone)]
struct JavaSource {
    label: String,
    url: String,
    /// Adoptium API 提供的 SHA-256；镜像页解析没有校验和，此时为 None。
    sha256: Option<String>,
    size: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct AdoptiumRelease {
    binary: AdoptiumBinary,
}

#[derive(Debug, Deserialize)]
struct AdoptiumBinary {
    package: AdoptiumPackage,
}

#[derive(Debug, Deserialize)]
struct AdoptiumPackage {
    name: String,
    #[serde(default)]
    link: String,
    #[serde(default)]
    checksum: String,
    #[serde(default)]
    size: u64,
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_adoptium_asset(json: &str) -> Option<AdoptiumPackage> {
    let assets: Vec<AdoptiumRelease> = serde_json::from_str(json).ok()?;
    let package = assets.into_iter().next()?.binary.package;
    if package.name.is_empty() {
        return None;
    }
    Some(package)
}

/// 从 Adoptium API 拿到“当前最新 JRE 的精确文件名 / SHA-256 / 大小”。
/// 有了这些元数据，镜像和官方源可以指向同一份文件，下载后能真正校验，
/// 而不是像以前那样只看“文件非空”。
async fn adoptium_api_asset(client: &reqwest::Client, major: u32) -> Option<AdoptiumPackage> {
    let url = format!(
        "https://api.adoptium.net/v3/assets/latest/{major}/hotspot?architecture={}&image_type=jre&os={}&vendor=eclipse",
        adoptium_arch(),
        adoptium_os()
    );
    let resp = client
        .get(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = resp.text().await.ok()?;
    parse_adoptium_asset(&text)
}

/// 解析单个镜像目录页。只接受 `<base>` 下的压缩包文件名，避免 href 注入。
async fn adoptium_mirror_url_from(
    client: &reqwest::Client,
    base: &str,
    major: u32,
) -> Option<String> {
    let base_url = format!(
        "{base}/{major}/jre/{}/{}/",
        adoptium_arch(),
        adoptium_os()
    );
    let resp = client
        .get(&base_url)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let html = resp.text().await.ok()?;
    let suffix = if cfg!(target_os = "windows") {
        ".zip"
    } else {
        ".tar.gz"
    };
    for part in html.split("href=\"").skip(1) {
        let href = part.split('"').next().unwrap_or("").trim();
        if !href.ends_with(suffix) || href.contains('/') || href.contains("..") {
            continue;
        }
        if href.to_ascii_lowercase().starts_with("openjdk") {
            return Some(format!("{base_url}{href}"));
        }
    }
    None
}

/// 兼容旧测试/调用：只看清华镜像。
#[cfg(test)]
async fn adoptium_mirror_url(client: &reqwest::Client, major: u32) -> Option<String> {
    adoptium_mirror_url_from(client, ADOPTIUM_MIRRORS[0].1, major).await
}

/// 并发查询多个镜像目录页，保留优先级顺序返回可用地址。
async fn adoptium_mirror_urls(client: &reqwest::Client, major: u32) -> Vec<(String, String)> {
    let tasks = ADOPTIUM_MIRRORS.iter().map(|(label, base)| {
        let label = (*label).to_string();
        let base = (*base).to_string();
        async move {
            let url = adoptium_mirror_url_from(client, &base, major).await;
            (label, url)
        }
    });
    futures::future::join_all(tasks)
        .await
        .into_iter()
        .filter_map(|(label, url)| url.map(|url| (label, url)))
        .collect()
}

/// 组装本次 JRE 下载的候选源：国内镜像优先，官方源兜底。
///
/// 优先使用 Adoptium API 的精确文件名和 SHA-256，这样多个镜像下载的是同一份
/// 文件，任何一个镜像内容损坏都能被校验发现并自动换下一个源。
async fn adoptium_sources(client: &reqwest::Client, major: u32) -> Vec<JavaSource> {
    // 同时查官方元数据和镜像目录：API 给出精确文件与 SHA-256；镜像目录用于
    // 兜底“镜像还没同步到 API 最新补丁”的情况，避免三个镜像都 404 后只能走 GitHub。
    let (api, mirror_urls) = tokio::join!(
        adoptium_api_asset(client, major),
        adoptium_mirror_urls(client, major)
    );
    let mut sources = Vec::new();
    if let Some(package) = api {
        let sha256 = is_sha256(&package.checksum).then(|| package.checksum.clone());
        let size = (package.size > 0).then_some(package.size);
        for (label, base) in ADOPTIUM_MIRRORS {
            sources.push(JavaSource {
                label: format!("{label}镜像"),
                url: format!(
                    "{base}/{major}/jre/{}/{}/{}",
                    adoptium_arch(),
                    adoptium_os(),
                    package.name
                ),
                sha256: sha256.clone(),
                size,
            });
        }
        // 镜像目录里实际存在的版本（可能比 API 旧一个补丁）。
        for (label, url) in mirror_urls {
            sources.push(JavaSource {
                label: format!("{label}镜像目录"),
                url,
                sha256: None,
                size: None,
            });
        }
        if !package.link.is_empty() {
            sources.push(JavaSource {
                label: "Adoptium 官方源".to_string(),
                url: package.link,
                sha256: sha256.clone(),
                size,
            });
        }
    } else {
        for (label, url) in mirror_urls {
            sources.push(JavaSource {
                label: format!("{label}镜像"),
                url,
                sha256: None,
                size: None,
            });
        }
    }
    sources.push(JavaSource {
        label: "Adoptium 官方源".to_string(),
        url: adoptium_official_direct(major),
        sha256: None,
        size: None,
    });

    // 去重，保持“镜像优先、官方最后”的顺序。
    let mut seen = std::collections::HashSet::new();
    sources.retain(|source| seen.insert(source.url.clone()));
    sources
}

/// 下载并解压便携 JRE（Adoptium Temurin），返回 java 可执行文件路径。
#[tauri::command]
pub async fn download_jre(major: u32, app: tauri::AppHandle) -> Result<String, String> {
    // Java 包体较大，下载/解压分成几个阶段回报，任务栏不会一直停在 8%。
    download_jre_emit(major, Some(&app)).await
}

/// JRE 下载实现本体（便于测试与复用）。
pub async fn download_jre_inner(major: u32) -> Result<String, String> {
    download_jre_emit(major, None).await
}

fn unique_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn file_sha256(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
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

/// 校验磁盘上的文件确实是可解压的 JRE 包，而不是镜像站返回的 HTML 错误页。
/// 先看 magic，再打开归档确认里面有 `bin/java`；损坏的包不会进入解压阶段。
fn verify_java_archive(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("读取压缩包信息失败：{e}"))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err("下载结果为空文件".to_string());
    }
    let mut magic = [0u8; 4];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .map_err(|e| format!("读取压缩包头部失败：{e}"))?;
    let is_zip = magic[0] == b'P' && magic[1] == b'K';
    let is_gz = magic[0] == 0x1f && magic[1] == 0x8b;
    if cfg!(target_os = "windows") {
        if !is_zip {
            return Err("下载结果不是 ZIP 压缩包（可能是镜像错误页）".to_string());
        }
    } else if !is_gz {
        return Err("下载结果不是 tar.gz 压缩包（可能是镜像错误页）".to_string());
    }

    if is_zip {
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("ZIP 结构损坏：{e}"))?;
        for i in 0..zip.len() {
            let entry = zip.by_index(i).map_err(|e| format!("ZIP 条目损坏：{e}"))?;
            let name = entry
                .name()
                .map_err(|e| format!("ZIP 条目名称损坏：{e}"))?
                .replace('\\', "/");
            if name.ends_with("bin/java.exe") || name.ends_with("bin/java") {
                return Ok(());
            }
        }
        return Err("ZIP 压缩包里没有 bin/java".to_string());
    }

    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);
    let entries = archive
        .entries()
        .map_err(|e| format!("tar.gz 结构损坏：{e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("tar.gz 条目损坏：{e}"))?;
        let path = entry.path().map_err(|e| format!("tar.gz 路径损坏：{e}"))?;
        let name = path.to_string_lossy().replace('\\', "/");
        if name.ends_with("bin/java.exe") || name.ends_with("bin/java") {
            return Ok(());
        }
    }
    Err("tar.gz 压缩包里没有 bin/java".to_string())
}

#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(perms.mode() | 0o755);
        let _ = fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) {}

/// 只复用真正能运行、且主版本号匹配的 JRE。
/// 以前只看 `bin/java` 是否存在，解压中断留下的半套文件会被当成可用运行时。
fn valid_existing_java(target: &Path, major: u32) -> Option<PathBuf> {
    let home = find_java_home(target, 4)?;
    let java = home.join("bin").join(java_bin_name());
    let entry = probe_path(&java)?;
    if entry.major != major {
        eprintln!(
            "[java] 忽略版本不匹配的运行时：{} 期望 Java {major}，实际 Java {}",
            java.display(),
            entry.major
        );
        return None;
    }
    Some(java)
}

/// 把解压好的临时目录整体换到正式目录。先移走旧目录，再 rename，
/// 避免解压到一半的内容和旧内容混在一起。
fn install_extracted(temp: &Path, target: &Path) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "JRE 目标目录没有父目录".to_string())?;
    if target.exists() {
        let broken = parent.join(format!(".mcw-jre-broken-{}", unique_suffix()));
        if fs::rename(target, &broken).is_ok() {
            let _ = fs::remove_dir_all(&broken);
        } else if fs::metadata(target).map(|m| m.is_dir()).unwrap_or(false) {
            fs::remove_dir_all(target).map_err(|e| format!("清理旧 JRE 目录失败：{e}"))?;
        } else {
            fs::remove_file(target).map_err(|e| format!("清理旧 JRE 文件失败：{e}"))?;
        }
    }
    fs::rename(temp, target).map_err(|e| format!("安装 JRE 失败：{e}"))
}

fn emit_java_bytes(
    app: Option<&tauri::AppHandle>,
    stage: &str,
    progress: u8,
    detail: &str,
    done: u64,
    total: u64,
) {
    use tauri::Emitter;
    if let Some(app) = app {
        let _ = app.emit(
            "java-progress",
            serde_json::json!({
                "stage": stage,
                "detail": detail,
                "progress": progress,
                "done": 0,
                "total": 0,
                "bytes_done": done,
                "bytes_total": total,
            }),
        );
    }
}

fn emit_java(app: Option<&tauri::AppHandle>, stage: &str, progress: u8, detail: &str) {
    use tauri::Emitter;
    if let Some(app) = app {
        let _ = app.emit(
            "java-progress",
            serde_json::json!({
                "stage": stage,
                "detail": detail,
                "progress": progress,
                "done": 0,
                "total": 0,
            }),
        );
    }
}

async fn try_java_source(
    client: &reqwest::Client,
    source: &JavaSource,
    major: u32,
    app: Option<&tauri::AppHandle>,
) -> Result<PathBuf, String> {
    let parent = paths::jre_dir();
    fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    let archive = parent.join(format!(
        ".mcw-jre-{major}-{}.download",
        unique_suffix()
    ));
    let temp = parent.join(format!(".mcw-jre-{major}-install-{}", unique_suffix()));
    let _ = fs::remove_file(&archive);
    let _ = fs::remove_dir_all(&temp);

    let result = async {
        // 先探测大小只用于进度展示；真正的下载由 fetch_to_file 再做一次 Range 探测。
        let total_bytes = match source.size {
            Some(size) => size,
            None => tokio::time::timeout(
                Duration::from_secs(8),
                crate::download::probe(client, &source.url),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .map(|meta| meta.size)
            .unwrap_or(0),
        };
        emit_java_bytes(
            app,
            "正在下载 Java 运行时",
            25,
            &format!("{} · Java {major}", source.label),
            0,
            total_bytes,
        );

        let fetch = crate::download::fetch_to_file(
            client,
            &source.url,
            &archive,
            "",
            source.size.unwrap_or(0),
            crate::config::load().file_threads(),
        );
        tokio::pin!(fetch);
        let app_for_poll = app.cloned();
        let archive_for_poll = archive.clone();
        let label = source.label.clone();
        let download_result = loop {
            tokio::select! {
                res = &mut fetch => break res,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {
                    if total_bytes > 0 {
                        let done = crate::download::partial_bytes(&archive_for_poll).min(total_bytes);
                        let pct = 25 + ((done.saturating_mul(45)) / total_bytes) as u8;
                        emit_java_bytes(
                            app_for_poll.as_ref(),
                            "正在下载 Java 运行时",
                            pct,
                            &format!(
                                "Java {major} · {} · {:.1}/{:.1} MB",
                                label,
                                done as f64 / 1024.0 / 1024.0,
                                total_bytes as f64 / 1024.0 / 1024.0
                            ),
                            done,
                            total_bytes,
                        );
                    }
                }
            }
        };
        download_result.map_err(|e| format!("下载失败：{e}"))?;

        emit_java(app, "正在校验 Java 安装包", 78, &source.label);
        if let Some(expected) = &source.sha256 {
            let got = file_sha256(&archive)
                .ok_or_else(|| "读取下载文件的 SHA-256 失败".to_string())?;
            if !got.eq_ignore_ascii_case(expected) {
                return Err(format!("SHA-256 校验失败（期望 {expected}，实际 {got}）"));
            }
        }
        verify_java_archive(&archive)?;

        emit_java(app, "正在解压 Java 运行时", 85, &source.label);
        let archive_for_extract = archive.clone();
        let temp_for_extract = temp.clone();
        tokio::task::spawn_blocking(move || {
            if cfg!(target_os = "windows") {
                extract_zip_file(&archive_for_extract, &temp_for_extract)
            } else {
                extract_tar_gz_file(&archive_for_extract, &temp_for_extract)
            }
        })
        .await
        .map_err(|e| format!("JRE 解压任务失败：{e}"))?
        .map_err(|e| format!("JRE 解压失败：{e}"))?;

        let home = find_java_home(&temp, 4)
            .ok_or_else(|| "解压完成但未找到 bin/java".to_string())?;
        let java = home.join("bin").join(java_bin_name());
        make_executable(&java);
        let probe = probe_path(&java)
            .ok_or_else(|| "解压后的 java -version 无法运行（运行时文件不完整）".to_string())?;
        if probe.major != major {
            return Err(format!(
                "解压后的 Java 主版本不匹配（期望 {major}，实际 {}）",
                probe.major
            ));
        }

        install_extracted(&temp, &paths::jre_dir().join(format!("jre-{major}")))?;
        let target = paths::jre_dir().join(format!("jre-{major}"));
        let rel = home.strip_prefix(&temp).unwrap_or_else(|_| Path::new(""));
        let installed = target.join(rel).join("bin").join(java_bin_name());
        make_executable(&installed);
        if !installed.is_file() {
            return Err(format!("JRE 安装完成后找不到 {}", installed.display()));
        }
        Ok(installed)
    }
    .await;

    if result.is_err() {
        let _ = fs::remove_file(&archive);
        let _ = fs::remove_dir_all(&temp);
    } else {
        let _ = fs::remove_file(&archive);
    }
    result
}

async fn download_jre_emit(major: u32, app: Option<&tauri::AppHandle>) -> Result<String, String> {
    if !matches!(major, 8 | 11 | 16 | 17 | 21 | 25) {
        return Err(format!("暂不支持下载 Java {major}"));
    }
    // 启动器自动补 Java、Java 页手动下载、开服检查可能同时触发；串行化避免
    // 两个任务同时往 jre-{major} 里解压，互相删掉对方的临时目录。
    let _guard = JAVA_DOWNLOAD_LOCK.lock().await;

    let jre_root = paths::jre_dir();
    fs::create_dir_all(&jre_root).map_err(|e| e.to_string())?;
    let target = jre_root.join(format!("jre-{major}"));

    // 只有真正能执行 `java -version` 且主版本匹配的运行时才复用。
    if let Some(java) = valid_existing_java(&target, major) {
        emit_java(app, "Java 运行时已存在", 100, "");
        return Ok(java.to_string_lossy().into_owned());
    }
    // 旧目录可能是上次解压失败留下的半成品，不能继续往里面写。
    if target.exists() {
        let broken = jre_root.join(format!(".mcw-jre-broken-{}", unique_suffix()));
        if fs::rename(&target, &broken).is_ok() {
            let _ = fs::remove_dir_all(&broken);
        } else if target.is_dir() {
            fs::remove_dir_all(&target)
                .map_err(|e| format!("清理损坏的 Java {major} 目录失败：{e}"))?;
        } else {
            fs::remove_file(&target)
                .map_err(|e| format!("清理损坏的 Java {major} 文件失败：{e}"))?;
        }
    }

    emit_java(app, "正在连接 Java 下载源", 8, &format!("Java {major}"));
    let client = crate::download::http_client()?;
    let sources = adoptium_sources(&client, major).await;
    if sources.is_empty() {
        return Err(format!("没有找到 Java {major} 的可用下载源"));
    }
    emit_java(
        app,
        "正在使用国内 Java 镜像",
        10,
        &format!("Java {major} · {} 个源可用", sources.len()),
    );

    let mut errors = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        crate::cancel::check()?;
        eprintln!(
            "[java] 尝试 Java {major} 下载源 {}/{}：{}",
            index + 1,
            sources.len(),
            source.url
        );
        match try_java_source(&client, source, major, app).await {
            Ok(java) => {
                emit_java(app, "Java 运行时安装完成", 100, &source.label);
                return Ok(java.to_string_lossy().into_owned());
            }
            Err(err) => {
                if crate::cancel::is_cancel_error(&err) {
                    return Err(err);
                }
                eprintln!("[java] {} 失败：{err}", source.label);
                errors.push(format!("{}：{err}", source.label));
            }
        }
    }
    Err(format!(
        "Java {major} 下载失败，已尝试 {} 个源：{}",
        sources.len(),
        errors.join("；")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_major_new_and_legacy() {
        assert_eq!(parse_major("openjdk version \"21.0.1\" 2023-10-17"), 21);
        assert_eq!(parse_major("java version \"1.8.0_381\""), 8);
        assert_eq!(parse_major("openjdk version \"17.0.9\" 2023-10-17"), 17);
        assert_eq!(parse_major("openjdk 11.0.20 2023-07-18"), 11);
        assert_eq!(parse_major("garbage"), 0);
    }

    #[test]
    fn required_major_table() {
        assert_eq!(required_major("1.12.2"), Some(8));
        assert_eq!(required_major("1.16.5"), Some(8));
        assert_eq!(required_major("1.17.1"), Some(16));
        assert_eq!(required_major("1.18"), Some(17));
        assert_eq!(required_major("1.20.1"), Some(17));
        assert_eq!(required_major("1.20.4"), Some(17));
        assert_eq!(required_major("1.20.5"), Some(21));
        assert_eq!(required_major("1.21.1"), Some(21));
        assert_eq!(required_major("26.3"), None);
        assert_eq!(required_major("abc"), None);
    }

    #[test]
    fn parses_adoptium_asset_metadata() {
        let json = r#"[
            {"binary": {"package": {
                "name": "OpenJDK21U-jre_x64_linux_hotspot_21.0.13.1_2.tar.gz",
                "link": "https://github.com/adoptium/temurin21-binaries/releases/download/test.tar.gz",
                "checksum": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "size": 12345
            }}}
        ]"#;
        let package = parse_adoptium_asset(json).expect("应能解析 Adoptium 资产");
        assert!(package.name.starts_with("OpenJDK21U-jre"));
        assert_eq!(package.size, 12345);
        assert!(is_sha256(&package.checksum));
        assert!(!is_sha256("not-a-sha256"));
    }

    #[test]
    fn rejects_html_as_java_archive() {
        let path = std::env::temp_dir().join(format!(
            "mcw-jre-html-{}-{}.tar.gz",
            std::process::id(),
            unique_suffix()
        ));
        fs::write(&path, b"<html><body>mirror error</body></html>").unwrap();
        let result = verify_java_archive(&path);
        assert!(result.is_err(), "HTML 错误页不应被当成 JRE 包");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn adoptium_mirror_uses_arch_then_os() {
        // 镜像站是 /Adoptium/<major>/jre/<arch>/<os>/；Adoptium API 才是
        // /binary/latest/<major>/ga/<os>/<arch>/。两者顺序不能混用。
        let base = adoptium_mirror_base(21);
        assert!(
            base.contains(&format!("/21/jre/{}/{}/", adoptium_arch(), adoptium_os())),
            "unexpected mirror path: {base}"
        );
    }

    #[test]
    #[ignore = "需要联网"]
    fn e2e_tuna_mirror_resolves_jre() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let client = crate::download::http_client().unwrap();
            let url = adoptium_mirror_url(&client, 21)
                .await
                .expect("TUNA 应能解析出 Java 21 JRE 包");
            println!("TUNA_JRE_URL={url}");
            assert!(url.contains("/21/jre/"));
            assert!(url.ends_with(if cfg!(target_os = "windows") {
                ".zip"
            } else {
                ".tar.gz"
            }));
        });
    }

    #[test]
    #[ignore = "需要联网，并会下载约 50MB JRE；用 XDG_CONFIG_HOME 指向临时目录"]
    fn e2e_download_jre_from_tuna_mirror() {
        let started = std::time::Instant::now();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let java = rt.block_on(download_jre_inner(21)).expect("JRE 下载失败");
        println!("JRE_JAVA={java}");
        println!("JRE_ELAPSED={:.2}s", started.elapsed().as_secs_f64());
        assert!(Path::new(&java).exists(), "下载后找不到 java 可执行文件");
    }

    #[test]
    #[ignore = "需要联网，并会下载两次约 50MB JRE；用 XDG_CONFIG_HOME 指向临时目录"]
    fn e2e_recovers_broken_jre() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let first = rt.block_on(download_jre_inner(21)).expect("首次 JRE 下载失败");
        // 模拟上次解压中断：留下一个不可执行的 bin/java。
        fs::write(&first, b"broken java").expect("破坏 java 文件失败");
        let second = rt
            .block_on(download_jre_inner(21))
            .expect("发现损坏 JRE 后应自动重新下载");
        assert!(
            probe_path(Path::new(&second))
                .map(|entry| entry.major == 21)
                .unwrap_or(false),
            "重新下载后的 Java 21 不可用：{second}"
        );
    }

    #[test]
    fn streams_zip_and_tar_gz_extraction() {
        let dir = std::env::temp_dir().join(format!(
            "mcw-jre-extract-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("jre.zip");
        {
            use std::io::Write;
            let file = fs::File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            zip.start_file("bin/java", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"zip-java").unwrap();
            zip.finish().unwrap();
        }
        let zip_out = dir.join("zip-out");
        fs::create_dir_all(&zip_out).unwrap();
        extract_zip_file(&zip_path, &zip_out).unwrap();
        assert_eq!(fs::read(zip_out.join("bin/java")).unwrap(), b"zip-java");

        let tar_path = dir.join("jre.tar.gz");
        {
            let file = fs::File::create(&tar_path).unwrap();
            let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut tar = tar::Builder::new(gz);
            let mut header = tar::Header::new_gnu();
            header.set_size(8);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, "bin/java", &b"tar-java"[..])
                .unwrap();
            tar.into_inner().unwrap().finish().unwrap();
        }
        let tar_out = dir.join("tar-out");
        fs::create_dir_all(&tar_out).unwrap();
        extract_tar_gz_file(&tar_path, &tar_out).unwrap();
        assert_eq!(fs::read(tar_out.join("bin/java")).unwrap(), b"tar-java");
        let _ = fs::remove_dir_all(&dir);
    }
}
