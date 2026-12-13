//! Java 运行时检测与便携 JRE 下载。

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::model::JavaEntry;
use crate::paths;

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

/// 清华 TUNA 的 Adoptium 镜像目录。国内网络下比 api.adoptium.net 稳定得多；
/// 目录页面只列当前最新 JRE，取第一个压缩包即可。
///
/// TUNA 的目录顺序是 `jre/<arch>/<os>/`，不是 Adoptium API 的
/// `jre/<os>/<arch>/`。这里必须按镜像站的实际层级拼接，否则会 404，
/// 然后回退到会重定向 GitHub 的官方 API，国内表现为几十 KB/s。
fn adoptium_mirror_base(major: u32) -> String {
    format!(
        "https://mirrors.tuna.tsinghua.edu.cn/Adoptium/{major}/jre/{}/{}/",
        adoptium_arch(),
        adoptium_os()
    )
}

async fn adoptium_mirror_url(client: &reqwest::Client, major: u32) -> Option<String> {
    let base = adoptium_mirror_base(major);
    let resp = client
        .get(&base)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let html = resp.text().await.ok()?;
    let want_zip = cfg!(target_os = "windows");
    let suffix = if want_zip { ".zip" } else { ".tar.gz" };
    for part in html.split("href=\"").skip(1) {
        let href = part.split('"').next().unwrap_or("").trim();
        if !href.ends_with(suffix) || href.contains('/') || href.contains("..") {
            continue;
        }
        if href.to_ascii_lowercase().starts_with("openjdk") {
            return Some(format!("{base}{href}"));
        }
    }
    None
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

/// 统计分片临时文件已落盘的字节数；非分片下载则是单个 .part 文件。
/// 镜像回退时会用 `.mcw-dl-*` 子目录，这里一并向下统计。
fn part_bytes(dir: &Path) -> u64 {
    fn walk(dir: &Path, depth: u8) -> u64 {
        let Ok(entries) = fs::read_dir(dir) else {
            return 0;
        };
        let mut total = 0;
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_file() {
                if entry.file_name().to_string_lossy().contains(".part") {
                    total += meta.len();
                }
            } else if depth > 0 && entry.file_name().to_string_lossy().starts_with(".mcw-dl-") {
                total += walk(&entry.path(), depth - 1);
            }
        }
        total
    }
    walk(dir, 2)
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

async fn download_jre_emit(major: u32, app: Option<&tauri::AppHandle>) -> Result<String, String> {
    if !matches!(major, 8 | 11 | 16 | 17 | 21 | 25) {
        return Err(format!("暂不支持下载 Java {major}"));
    }
    let target = paths::jre_dir().join(format!("jre-{major}"));
    fs::create_dir_all(&target).map_err(|e| e.to_string())?;

    // 已存在可用运行时直接复用。
    if let Some(home) = find_java_home(&target, 4) {
        emit_java(app, "Java 运行时已存在", 100, "");
        return Ok(home
            .join("bin")
            .join(java_bin_name())
            .to_string_lossy()
            .into_owned());
    }

    emit_java(app, "正在连接 Java 下载源", 8, &format!("Java {major}"));
    let official = format!(
        "https://api.adoptium.net/v3/binary/latest/{major}/ga/{}/{}/jre/hotspot/normal/eclipse",
        adoptium_os(),
        adoptium_arch()
    );
    let client = crate::download::http_client()?;
    // 国内镜像优先；TUNA 是 Adoptium 官方镜像，不依赖 BMCLAPI 开关。
    // 用户关闭“优先 BMCLAPI”通常只是想避开 MC 资源镜像，不应因此让 Java 走
    // api.adoptium.net → GitHub 的慢链路。
    let mut candidates = Vec::new();
    if let Some(mirror) = adoptium_mirror_url(&client, major).await {
        emit_java(
            app,
            "正在使用国内 Java 镜像",
            10,
            &format!("清华 TUNA · Java {major}"),
        );
        candidates.push(mirror);
    }
    candidates.push(official);
    // JRE 包约 40–50MB，走多线程分片下载并落盘到临时文件。
    let archive = target.join(if cfg!(target_os = "windows") {
        "jre.zip"
    } else {
        "jre.tar.gz"
    });
    let _ = fs::remove_file(&archive);
    // 先探测总大小，下载期间轮询分片临时文件，任务栏能显示字节和速度。
    let mut total_bytes = 0;
    for url in &candidates {
        if let Ok(meta) = crate::download::probe(&client, url).await
            && meta.size > 0
        {
            total_bytes = meta.size;
            break;
        }
    }
    emit_java_bytes(
        app,
        "正在下载 Java 运行时",
        25,
        &format!("Java {major} 大文件，请稍候"),
        0,
        total_bytes,
    );
    let app_for_poll = app.cloned();
    let poll_dir = target.clone();
    let fetch = crate::download::fetch_to_file_any(
        &client,
        &candidates,
        &archive,
        "",
        // 镜像与官方源可能指向不同补丁版本，大小只用于进度展示，不能作为强校验；
        // 每个源下载时由 downloader 自己探测实际大小。
        0,
        crate::config::load().file_threads(),
    );
    tokio::pin!(fetch);
    let download_result = loop {
        tokio::select! {
            res = &mut fetch => break res,
            _ = tokio::time::sleep(Duration::from_millis(500)) => {
                if total_bytes > 0 {
                    let done = part_bytes(&poll_dir).min(total_bytes);
                    let pct = 25 + ((done.saturating_mul(45)) / total_bytes) as u8;
                    emit_java_bytes(
                        app_for_poll.as_ref(),
                        "正在下载 Java 运行时",
                        pct,
                        &format!("Java {major} · {:.1} MB", done as f64 / 1024.0 / 1024.0),
                        done,
                        total_bytes,
                    );
                }
            }
        }
    };
    download_result.map_err(|e| format!("JRE 下载失败：{e}"))?;
    if total_bytes > 0 {
        emit_java_bytes(
            app,
            "正在解压 Java 运行时",
            85,
            "",
            total_bytes,
            total_bytes,
        );
    } else {
        emit_java(app, "正在解压 Java 运行时", 85, "");
    }
    // 流式解压：压缩包留在磁盘上，按条目读取，不再把 40–50MB 整包读进内存。
    let archive_for_extract = archive.clone();
    let target_for_extract = target.clone();
    let extract_result = tokio::task::spawn_blocking(move || {
        if cfg!(target_os = "windows") {
            extract_zip_file(&archive_for_extract, &target_for_extract)
        } else {
            extract_tar_gz_file(&archive_for_extract, &target_for_extract)
        }
    })
    .await
    .map_err(|e| format!("JRE 解压任务失败：{e}"))?;
    let _ = fs::remove_file(&archive);
    extract_result?;

    let home = find_java_home(&target, 4)
        .ok_or_else(|| "JRE 解压完成但未找到 java 可执行文件".to_string())?;
    let java = home.join("bin").join(java_bin_name());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&java) {
            let mut perms = meta.permissions();
            perms.set_mode(perms.mode() | 0o755);
            let _ = fs::set_permissions(&java, perms);
        }
    }
    emit_java(app, "Java 运行时安装完成", 100, "");
    Ok(java.to_string_lossy().into_owned())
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
