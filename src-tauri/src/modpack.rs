//! 整合包安装：解析 Modrinth `.mrpack` / CurseForge `manifest.json`，
//! 自动创建实例、安装真实加载器、下载模组与覆盖文件。
//!
//! 与旧 `download_content(kind=modpack)` 的区别：旧逻辑只把压缩包丢进
//! 实例的 `modpacks/` 目录；这里按 HMCL 一类启动器的做法，把整合包当成
//! “创建一个新实例”的完整流程，不需要用户先选实例。

use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use crate::model::LocalVersion;

#[derive(Debug, Clone)]
struct PackPlan {
    name: String,
    version: String,
    mc_version: String,
    loader: String,
    loader_version: String,
    /// MultiMC / HMCL 导出包里单独声明的 OptiFine 版本。
    /// Forge 组合包会把它作为模组放进 mods；纯 OptiFine 包则走独立安装。
    optifine_version: Option<String>,
    files: Vec<PackFile>,
    /// 需要解压到实例根目录的压缩包前缀（Modrinth: overrides/；
    /// MultiMC: .minecraft/；HMCL: minecraft/）。
    content_prefixes: Vec<&'static str>,
    /// 复制内容时需要跳过的相对路径（例如 HMCL 的 pack.json）。
    skip_content: Vec<&'static str>,
}

#[derive(Debug, Clone)]
struct PackFile {
    /// 相对实例根目录的目标路径；CurseForge 在解析文件信息前为空。
    path: String,
    /// Modrinth 清单直接给出的下载地址；CurseForge 为空，需要按 fileID 解析。
    url: String,
    sha1: String,
    size: u64,
    /// CurseForge 用 (projectID, fileID) 延迟解析下载地址。
    cf: Option<(String, String)>,
}

/// 安装整合包并返回新实例。命令不接收 instance_id，实例由整合包自己创建。
#[tauri::command]
pub async fn install_modpack(
    app: tauri::AppHandle,
    project_id: String,
    version_id: String,
    source: String,
    task_id: Option<String>,
) -> Result<LocalVersion, String> {
    crate::cancel::with_task(
        task_id,
        install_modpack_inner(&project_id, &version_id, &source, Some(&app)),
    )
    .await
}

pub async fn install_modpack_inner(
    project_id: &str,
    version_id: &str,
    source: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    let client = crate::content::content_client()?;
    emit(app, "正在解析整合包", 0, 1, "");

    // 1. 重新向平台确认文件并下载整合包本体。
    let resolved = crate::content::resolve_content_file(&client, project_id, version_id, source)
        .await
        .map_err(|e| format!("整合包信息读取失败：{e}"))?;
    crate::content::validate_content_url(&resolved.url, source)
        .map_err(|e| format!("整合包下载地址无效：{e}"))?;
    if resolved.size > 2 * 1024 * 1024 * 1024 {
        return Err("整合包超过 2GB，已停止下载".into());
    }

    let cache = crate::paths::root_dir().join("cache").join("modpacks");
    fs::create_dir_all(&cache).map_err(|e| format!("创建整合包缓存目录失败：{e}"))?;
    let archive = cache.join(format!(
        "{}-{}.zip",
        safe_component(project_id, "modpack"),
        safe_component(version_id, "version")
    ));
    emit(app, "正在下载整合包", 0, 1, "");
    crate::download::fetch_to_file(
        &client,
        &resolved.url,
        &archive,
        &resolved.sha1,
        resolved.size,
        crate::config::load().file_threads(),
    )
    .await
    .map_err(|e| format!("整合包下载失败：{e}"))?;
    emit(app, "整合包下载完成", 1, 1, "");

    let plan = parse_pack(&archive)?;
    install_pack_plan(
        &archive,
        plan,
        &format!("{project_id}:{version_id}"),
        project_id,
        version_id,
        source,
        app,
    )
    .await
}

/// 整合包预览信息：不创建实例、不下载文件，只读清单。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModpackInspect {
    pub name: String,
    pub version: String,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: String,
    pub file_count: usize,
    pub total_size: u64,
    pub archive_size: u64,
    pub content_dirs: String,
    pub warnings: Vec<String>,
    /// 整合包文件的本地路径：本地文件是原路径，网址下载的是缓存路径。
    /// 前端确认安装时直接把这个路径交回 `install_local_modpack`。
    pub path: String,
    /// 整合包来源网址；本地文件为空。
    pub source_url: String,
}

/// 解析整合包文件并生成预览信息。
fn inspect_pack(path: &Path, source_url: &str) -> Result<ModpackInspect, String> {
    let plan = parse_pack(path)?;
    let total_size = plan.files.iter().map(|f| f.size).sum();
    let archive_size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut warnings = Vec::new();
    if plan.files.is_empty() {
        warnings.push("整合包没有声明需要下载的文件，只包含覆盖配置".into());
    }
    if plan.loader.eq_ignore_ascii_case("vanilla") {
        warnings.push("这是原版整合包，不会安装 Forge / Fabric 等加载器".into());
    }
    Ok(ModpackInspect {
        name: plan.name,
        version: plan.version,
        mc_version: plan.mc_version,
        loader: plan.loader,
        loader_version: plan.loader_version,
        file_count: plan.files.len(),
        total_size,
        archive_size,
        content_dirs: plan.content_prefixes.join(" / "),
        warnings,
        path: path.to_string_lossy().into_owned(),
        source_url: source_url.to_string(),
    })
}

/// 预览本地整合包：解析格式、版本、加载器与文件数量，供安装前确认。
#[tauri::command]
pub fn inspect_local_modpack(path: String) -> Result<ModpackInspect, String> {
    let src = PathBuf::from(&path);
    if !src.is_file() {
        return Err("整合包文件不存在".into());
    }
    let ext = src
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "mrpack" && ext != "zip" {
        return Err(
            "只支持 Modrinth .mrpack、CurseForge .zip、MultiMC / HMCL 导出的 .zip 整合包".into(),
        );
    }
    inspect_pack(&src, "")
}

/* ---------------- 从自定义网址下载整合包 ---------------- */

/// 自定义网址整合包的大小上限，与本地安装保持一致。
const MAX_URL_PACK_SIZE: u64 = 2 * 1024 * 1024 * 1024;

/// 规范化用户输入的整合包网址：只接受 http/https，缺少协议时自动补 https。
fn normalize_modpack_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请输入整合包下载网址".into());
    }
    if trimmed.len() > 4096 {
        return Err("网址过长，请检查后重试".into());
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let url = reqwest::Url::parse(&with_scheme)
        .map_err(|_| "网址格式无效，请检查后重试".to_string())?;
    match url.scheme() {
        "http" | "https" => {}
        _ => return Err("只支持 http:// 或 https:// 开头的下载网址".into()),
    }
    if url.host_str().unwrap_or("").is_empty() {
        return Err("网址缺少域名".into());
    }
    Ok(url.to_string())
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 把网址路径里的 %XX 解码成可读文件名（不依赖额外的 crate）。
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_digit(bytes[i + 1]), hex_digit(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 从网址路径里推断整合包文件名主干与扩展名；没有扩展名时按 zip 处理。
fn url_pack_names(url: &str) -> (String, String) {
    let parsed = reqwest::Url::parse(url).ok();
    let last = parsed
        .as_ref()
        .and_then(|u| u.path_segments())
        .and_then(|mut s| s.next_back())
        .unwrap_or("");
    let decoded = percent_decode(last);
    let trimmed = decoded.trim();
    let lower = trimmed.to_ascii_lowercase();
    let (stem, ext) = if lower.ends_with(".mrpack") {
        (&trimmed[..trimmed.len() - ".mrpack".len()], "mrpack")
    } else if lower.ends_with(".zip") {
        (&trimmed[..trimmed.len() - ".zip".len()], "zip")
    } else {
        (trimmed, "zip")
    };
    let stem = stem.trim().trim_matches('.');
    let stem = if stem.is_empty() {
        "url-pack".to_string()
    } else {
        stem.chars().take(60).collect()
    };
    (stem, ext.to_string())
}

/// 粗略判断文件是不是 zip（所有整合包格式都是 zip，网页/错误页不是）。
fn zip_head_ok(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 4];
    matches!(file.read_exact(&mut head), Ok(())) && &head[..2] == b"PK"
}

/// 清掉某个目标文件残留的分片 / 临时文件（取消或失败时调用）。
fn cleanup_parts(dest: &Path) {
    let Some(parent) = dest.parent() else {
        return;
    };
    let Some(stem) = dest.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
        return;
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&stem) && name.contains(".part") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn fmt_size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", bytes as f64 / (1024.0 * MB))
    } else {
        format!("{:.1} MB", bytes as f64 / MB)
    }
}

/// 下载阶段的进度事件：走 `modpack-progress` 通道，带明确百分比和字节数，
/// 前端任务栏能显示进度条和实时速度。
fn emit_download(app: Option<&tauri::AppHandle>, done: u64, total: u64) {
    use tauri::Emitter;
    let Some(app) = app else {
        return;
    };
    let detail = if total > 0 {
        format!("{} / {}", fmt_size(done.min(total)), fmt_size(total))
    } else {
        format!("已下载 {}", fmt_size(done))
    };
    let mut payload = serde_json::json!({
        "stage": "正在下载整合包",
        "detail": detail,
        "bytes_done": done,
        "bytes_total": total,
    });
    if total > 0 {
        // 下载阶段占 1~45%，后续创建实例 / 安装加载器 / 下载模组接着往回 100% 走。
        let percent = ((done.min(total) as f64 / total as f64) * 44.0 + 1.0)
            .clamp(1.0, 45.0)
            .round();
        payload["progress"] = serde_json::json!(percent);
    }
    let _ = app.emit("modpack-progress", payload);
}

/// 下载自定义网址上的整合包并解析清单（不创建实例）。
///
/// 支持 Modrinth `.mrpack`、CurseForge `.zip`、MultiMC / Prism / HMCL `.zip`
/// 的任意 http/https 直链。下载到缓存后返回预览信息，前端确认后再调用
/// `install_local_modpack` 安装，两步之间不会重复下载。
#[tauri::command]
pub async fn fetch_modpack_url(
    app: tauri::AppHandle,
    url: String,
    task_id: Option<String>,
) -> Result<ModpackInspect, String> {
    crate::cancel::with_task(task_id, fetch_modpack_url_inner(&url, Some(&app))).await
}

pub async fn fetch_modpack_url_inner(
    raw_url: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<ModpackInspect, String> {
    let url = normalize_modpack_url(raw_url)?;
    let client = crate::download::http_client()?;
    emit(app, "正在连接下载源", 0, 1, "");

    // 先探测远端大小：既用于大小上限，也用于下载进度。部分网盘直链不支持
    // Range 探测，失败时仍然继续下载（进度退化为“已下载 x MB”）。
    let total = match crate::download::probe(&client, &url).await {
        Ok(meta) => {
            if meta.size > MAX_URL_PACK_SIZE {
                return Err("整合包超过 2GB，已停止下载".into());
            }
            meta.size
        }
        Err(e) => {
            if crate::cancel::is_cancel_error(&e) {
                return Err(e);
            }
            0
        }
    };
    crate::cancel::check()?;

    let cache = crate::paths::root_dir().join("cache").join("custom");
    fs::create_dir_all(&cache).map_err(|e| format!("创建整合包缓存目录失败：{e}"))?;
    let (stem, ext) = url_pack_names(&url);
    let archive = cache.join(format!(
        "{}-{}.{ext}",
        safe_component(&stem, "url-pack"),
        short_hash(&url)
    ));

    // 同一个网址之前下载过、文件大小和 zip 头都对得上时直接复用，避免重复下载。
    let cached_size = fs::metadata(&archive).map(|m| m.len()).unwrap_or(0);
    let cached_ok = cached_size > 0
        && zip_head_ok(&archive)
        && (total == 0 || cached_size == total)
        && parse_pack(&archive).is_ok();
    if cached_ok {
        emit(app, "使用已下载的整合包缓存", 1, 1, "");
    } else {
        if archive.exists() {
            let _ = fs::remove_file(&archive);
        }
        let threads = crate::config::load().file_threads();
        emit_download(app, 0, total);
        let download = crate::download::fetch_to_file(&client, &url, &archive, "", total, threads);
        tokio::pin!(download);
        let mut ticker = tokio::time::interval(std::time::Duration::from_millis(300));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let result: Result<(), String> = loop {
            tokio::select! {
                r = &mut download => break r,
                _ = ticker.tick() => {
                    if let Err(e) = crate::cancel::check() {
                        break Err(e);
                    }
                    let done = fs::metadata(&archive)
                        .map(|m| m.len())
                        .unwrap_or(0)
                        .max(crate::download::partial_bytes(&archive));
                    emit_download(app, done, total);
                }
            }
        };
        if let Err(e) = result {
            cleanup_parts(&archive);
            let _ = fs::remove_file(&archive);
            if crate::cancel::is_cancel_error(&e) {
                return Err(e);
            }
            return Err(format!("整合包下载失败：{e}"));
        }
    }

    // 防止网页 / 错误页 / 登录页被当成整合包。
    if !zip_head_ok(&archive) {
        let _ = fs::remove_file(&archive);
        return Err("下载到的不是 zip 整合包（可能是网页、错误页或需要登录的链接），请确认填写的是 .mrpack / .zip 整合包的下载直链".into());
    }
    let size = fs::metadata(&archive).map(|m| m.len()).unwrap_or(0);
    if size > MAX_URL_PACK_SIZE {
        let _ = fs::remove_file(&archive);
        return Err("整合包超过 2GB，已停止下载".into());
    }
    // 把字节进度补到 100%，任务栏就不会停在“0 B / 515 B”。
    emit_download(app, size, size);
    emit(app, "正在解析整合包清单", 1, 1, "");
    let inspect = inspect_pack(&archive, &url)?;
    emit(app, "整合包下载完成，等待确认安装", 1, 1, "");
    Ok(inspect)
}

/// 从本地文件安装整合包。支持 Modrinth `.mrpack` 与 CurseForge `.zip`。
#[tauri::command]
pub async fn install_local_modpack(
    app: tauri::AppHandle,
    path: String,
    task_id: Option<String>,
) -> Result<LocalVersion, String> {
    crate::cancel::with_task(task_id, install_local_modpack_inner(&path, Some(&app))).await
}

pub async fn install_local_modpack_inner(
    path: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    let src = PathBuf::from(path);
    if !src.is_file() {
        return Err("整合包文件不存在".into());
    }
    let ext = src
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "mrpack" && ext != "zip" {
        return Err(
            "只支持 Modrinth .mrpack、CurseForge .zip、MultiMC / HMCL 导出的 .zip 整合包".into(),
        );
    }
    let size = fs::metadata(&src)
        .map_err(|e| format!("读取整合包信息失败：{e}"))?
        .len();
    if size > 2 * 1024 * 1024 * 1024 {
        return Err("整合包超过 2GB，已停止安装".into());
    }

    // 复制到缓存后再解析，避免安装过程中用户移动/删除原文件。
    let cache = crate::paths::root_dir().join("cache").join("modpacks");
    fs::create_dir_all(&cache).map_err(|e| format!("创建整合包缓存目录失败：{e}"))?;
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "local".into());
    let archive = cache.join(format!(
        "local-{}-{}.zip",
        safe_component(&stem, "local"),
        short_hash(path)
    ));
    emit(app, "正在读取本地整合包", 0, 1, &src.to_string_lossy());
    fs::copy(&src, &archive).map_err(|e| format!("复制整合包失败：{e}"))?;
    let plan = parse_pack(&archive)?;
    install_pack_plan(
        &archive,
        plan,
        &format!("local:{}:{}", stem, short_hash(path)),
        "",
        &stem,
        "local",
        app,
    )
    .await
}

/// 创建实例、安装加载器并下载整合包文件的公共流程。
async fn install_pack_plan(
    archive: &Path,
    plan: PackPlan,
    key: &str,
    project_id: &str,
    version_id: &str,
    source: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    if plan.mc_version.trim().is_empty() {
        return Err("整合包没有声明 Minecraft 版本，无法自动安装".into());
    }

    let client = crate::content::content_client()?;
    let instance_id = unique_instance_id(&plan.name, key);
    let run_dir = crate::versions::instance_dir(&instance_id);
    // 安装中途失败时删除刚创建的半成品实例，避免启动页留下无法启动的条目。
    let outcome: Result<LocalVersion, String> = async {
        crate::cancel::check()?;
        // 与 HMCL 一致：整合包需要的 Java 也由启动器准备，避免安装完成后
        // 因缺少 Java 21/25 而无法直接启动。已有精确版本时不会重复下载。
        if let Some(major) = crate::java::required_major(&plan.mc_version) {
            emit(app, "正在检查 Java 运行时", 0, 1, &format!("Java {major}"));
            crate::loaders::ensure_java(major).await?;
        }
        crate::cancel::check()?;
        emit(
            app,
            &format!("正在安装 {} {}", plan.mc_version, plan.loader),
            0,
            1,
            &plan.name,
        );
        install_loader_for_plan(&plan, &instance_id, app).await?;
        crate::cancel::check()?;
        fs::create_dir_all(&run_dir).map_err(|e| format!("创建实例目录失败：{e}"))?;

        // 4. 下载整合包内的所有模组 / 资源 / 配置。
        let total = plan.files.len();
        if total > 0 {
            emit(app, "正在下载整合包文件", 0, total, "");
            let mut done = 0usize;
            let mut jobs = stream::iter(plan.files.clone())
                .map(|file| {
                    let client = client.clone();
                    let run_dir = run_dir.clone();
                    let label = if file.path.is_empty() {
                        file.cf
                            .as_ref()
                            .map(|(p, f)| format!("CurseForge 文件 {p}/{f}"))
                            .unwrap_or_else(|| "整合包文件".into())
                    } else {
                        file.path.clone()
                    };
                    async move {
                        download_pack_file(&client, file, &run_dir)
                            .await
                            .map(|_| label)
                    }
                })
                .buffer_unordered(4);
            while let Some(result) = jobs.next().await {
                crate::cancel::check()?;
                let label = result?;
                done += 1;
                emit(app, "正在下载整合包文件", done, total, &label);
            }
        }

        // 5. 解压整合包内容（配置、模组、默认按键等）：Modrinth / CurseForge
        //    使用 overrides/，MultiMC 使用 .minecraft/，HMCL 使用 minecraft/。
        crate::cancel::check()?;
        emit(app, "正在应用整合包覆盖文件", 0, 1, "");
        let extracted = extract_pack_content(
            archive,
            &run_dir,
            &plan.content_prefixes,
            &plan.skip_content,
        )?;
        crate::cancel::check()?;

        // Forge + OptiFine：必须等整合包覆盖文件解压完再放 OptiFine，
        // 否则包内自带的 OptiFine 会在解压时覆盖或并存，导致重复加载。
        if plan.loader.eq_ignore_ascii_case("forge")
            && let Some(optifine) = &plan.optifine_version
        {
            crate::loaders::install_optifine_mod(&plan.mc_version, optifine, &instance_id, app)
                .await?;
        }

        // 6. 把实例显示名改成整合包名，并写一份整合包元信息，便于以后识别。
        let mut meta = crate::versions::load_instance(&instance_id)
            .ok_or_else(|| "整合包实例登记失败：找不到 instance.json".to_string())?;
        meta.local.name = plan.name.clone();
        meta.local.version_type = "release".into();
        let optifine_only =
            plan.loader.eq_ignore_ascii_case("vanilla") && plan.optifine_version.is_some();
        meta.local.loader = if optifine_only {
            "OptiFine".to_string()
        } else {
            plan.loader.clone()
        };
        meta.local.loader_version = if optifine_only {
            plan.optifine_version.clone().unwrap_or_default()
        } else {
            plan.loader_version.clone()
        };
        crate::versions::save_instance(&meta)?;
        let info = serde_json::json!({
            "name": plan.name.clone(),
            "version": plan.version.clone(),
            "project_id": project_id,
            "version_id": version_id,
            "source": source,
            "minecraft": plan.mc_version.clone(),
            "loader": meta.local.loader.clone(),
            "loader_version": meta.local.loader_version.clone(),
            "optifine_version": plan.optifine_version.clone(),
            "files": plan.files.len() + extracted,
        });
        let _ = fs::write(
            run_dir.join("modpack.json"),
            serde_json::to_string_pretty(&info).unwrap_or_default(),
        );

        emit(app, "整合包安装完成", 1, 1, &plan.name);
        Ok(meta.local)
    }
    .await;
    if outcome.is_err() {
        let _ = fs::remove_dir_all(&run_dir);
    }
    outcome
}

/// 按整合包声明的加载器安装（Vanilla 也要建立独立实例）。
async fn install_loader_for_plan(
    plan: &PackPlan,
    instance_id: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    if plan.loader.eq_ignore_ascii_case("vanilla") {
        if let Some(optifine) = &plan.optifine_version {
            return crate::loaders::install_optifine(
                &plan.mc_version,
                optifine,
                Some(instance_id),
                Some(&plan.name),
                app,
            )
            .await;
        }
        return install_vanilla_instance(plan, instance_id, app).await;
    }
    let local = crate::loaders::install_loader_named(
        &plan.loader,
        &plan.mc_version,
        &plan.loader_version,
        Some(instance_id),
        Some(&plan.name),
        app,
    )
    .await?;
    if let Some(optifine) = &plan.optifine_version
        && !plan.loader.eq_ignore_ascii_case("forge")
    {
        return Err(format!(
            "整合包同时声明了 {} 和 OptiFine {optifine}；当前只支持 Forge / 原版 + OptiFine。",
            plan.loader
        ));
    }
    Ok(local)
}

/// 原版整合包：复制原版版本 JSON / jar，建立独立实例。
async fn install_vanilla_instance(
    plan: &PackPlan,
    instance_id: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    let vanilla = crate::versions::ensure_vanilla_base(&plan.mc_version, app).await?;
    let src = crate::versions::instance_dir(&vanilla.local.id);
    let dir = crate::versions::instance_dir(instance_id);
    fs::create_dir_all(&dir).map_err(|e| format!("创建实例目录失败：{e}"))?;
    fs::copy(src.join("version.json"), dir.join("version.json"))
        .map_err(|e| format!("复制原版版本 JSON 失败：{e}"))?;
    let jar_name = format!("{}.jar", plan.mc_version);
    fs::copy(
        src.join(format!("{}.jar", vanilla.local.id)),
        dir.join(&jar_name),
    )
    .map_err(|e| format!("复制原版客户端失败：{e}"))?;

    let main_class = vanilla.main_class.clone();
    let meta = crate::versions::InstanceMeta {
        local: LocalVersion {
            id: instance_id.to_string(),
            name: plan.name.clone(),
            version_type: "release".into(),
            mc_version: plan.mc_version.clone(),
            loader: "Vanilla".into(),
            loader_version: String::new(),
            java: String::new(),
            installed_at: crate::versions::chrono_like_now_reexport(),
            ..Default::default()
        },
        version_url: String::new(),
        jar: jar_name,
        main_class,
        shared: !crate::config::load().version_isolation,
        ..Default::default()
    };
    crate::versions::save_instance(&meta)?;
    let uuid = crate::accounts::offline_uuid("Player");
    crate::provision::provision(instance_id, "Player", &uuid, app)
        .await
        .map_err(|e| format!("实例已登记，但原版依赖未下载完整：{e}"))?;
    let _ = fs::write(dir.join(".provisioned"), b"ok");
    Ok(meta.local)
}

/* ---------------- manifest 解析 ---------------- */

fn parse_pack(archive: &Path) -> Result<PackPlan, String> {
    let file = fs::File::open(archive).map_err(|e| format!("打开整合包失败：{e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("整合包不是有效的 zip：{e}"))?;
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|s| s.ok().map(|v| v.into_owned()))
        .collect();
    if names.iter().any(|n| n == "modrinth.index.json") {
        let text = read_zip_text(&mut zip, "modrinth.index.json", 8 * 1024 * 1024)?;
        return parse_modrinth(&text);
    }
    if names.iter().any(|n| n == "mmc-pack.json") {
        return parse_multimc(&mut zip, archive);
    }
    if names.iter().any(|n| n == "modpack.json") {
        let meta = read_zip_text(&mut zip, "modpack.json", 8 * 1024 * 1024)?;
        if names.iter().any(|n| n == "minecraft/pack.json") {
            let pack = read_zip_text(&mut zip, "minecraft/pack.json", 16 * 1024 * 1024)?;
            return parse_hmcl(&meta, &pack, archive);
        }
        return Err("这是 HMCL 自建整合包，但压缩包里缺少 minecraft/pack.json，无法识别游戏版本与加载器；请重新用 HMCL 导出完整整合包。".into());
    }
    if names.iter().any(|n| n == "manifest.json") {
        let text = read_zip_text(&mut zip, "manifest.json", 8 * 1024 * 1024)?;
        return parse_curseforge(&text);
    }
    Err("压缩包里没有 modrinth.index.json / manifest.json / mmc-pack.json / modpack.json，无法识别整合包格式".into())
}

/// MultiMC / PrismLauncher 导出的实例包：root 下是 `instance.cfg`、
/// `mmc-pack.json` 和 `.minecraft/`。把 `.minecraft` 当作 overrides 复制，
/// 加载器版本从 `mmc-pack.json` 的 components 读取。
fn parse_multimc(zip: &mut zip::ZipArchive<fs::File>, archive: &Path) -> Result<PackPlan, String> {
    let text = read_zip_text(zip, "mmc-pack.json", 8 * 1024 * 1024)?;
    let pack: MmcPack =
        serde_json::from_str(&text).map_err(|e| format!("MultiMC mmc-pack.json 解析失败：{e}"))?;
    let mc_version = pack
        .components
        .iter()
        .find(|c| c.uid == "net.minecraft")
        .map(|c| c.version.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "MultiMC 整合包没有声明 net.minecraft 组件".to_string())?;

    let mut loaders: Vec<(String, String)> = Vec::new();
    let mut optifine: Option<String> = None;
    for component in &pack.components {
        let uid = component.uid.to_ascii_lowercase();
        let version = component.version.trim();
        if uid == "net.minecraft" || version.is_empty() {
            continue;
        }
        let mapped = if uid == "net.minecraftforge" {
            Some("Forge")
        } else if uid == "net.neoforged" || uid == "net.neoforged.forge" {
            Some("NeoForge")
        } else if uid == "net.fabricmc.fabric-loader" {
            Some("Fabric")
        } else if uid == "org.quiltmc.quilt-loader" {
            Some("Quilt")
        } else if uid == "com.mumfrey.liteloader" {
            Some("LiteLoader")
        } else {
            None
        };
        if let Some(loader) = mapped {
            let loader_version = normalize_loader_version(loader, version, &mc_version);
            if !loaders.iter().any(|(l, _)| l == loader) {
                loaders.push((loader.to_string(), loader_version));
            }
        } else if uid == "net.optifine" || uid == "optifine" {
            if version.is_empty() {
                return Err("MultiMC 整合包的 net.optifine 组件没有版本号".into());
            }
            optifine = Some(normalize_optifine_version(version, &mc_version));
        }
    }

    if loaders.len() > 1 {
        return Err(format!(
            "这个 MultiMC 整合包同时声明了多个加载器（{}），当前版本暂不支持组合安装；请先在 MultiMC 中只保留一个加载器再导出。",
            loaders
                .iter()
                .map(|(l, v)| format!("{l} {v}"))
                .collect::<Vec<_>>()
                .join(" + ")
        ));
    }
    let (loader, loader_version) = loaders
        .into_iter()
        .next()
        .unwrap_or_else(|| ("Vanilla".to_string(), String::new()));
    validate_optifine_combo(&loader, &optifine)?;

    let name = read_zip_text(zip, "instance.cfg", 1024 * 1024)
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key.trim() == "name" && !value.trim().is_empty()).then(|| value.trim().to_string())
            })
        })
        .unwrap_or_else(|| archive_stem(archive));

    Ok(PackPlan {
        name,
        version: String::new(),
        mc_version,
        loader,
        loader_version,
        optifine_version: optifine,
        files: Vec::new(),
        content_prefixes: vec![if zip_has_prefix(zip, ".minecraft/") {
            ".minecraft/"
        } else {
            "minecraft/"
        }],
        skip_content: Vec::new(),
    })
}

#[derive(Debug, Default, Deserialize)]
struct MmcPack {
    #[serde(default)]
    components: Vec<MmcComponent>,
}

#[derive(Debug, Default, Deserialize)]
struct MmcComponent {
    #[serde(default)]
    uid: String,
    #[serde(default)]
    version: String,
}

/// HMCL 自建整合包：root 下有 `modpack.json`，`minecraft/pack.json` 是实例的
/// 版本清单，`minecraft/` 下的其余文件就是 mods/config 等内容。
fn parse_hmcl(meta_text: &str, pack_text: &str, archive: &Path) -> Result<PackPlan, String> {
    let meta: HmclMeta =
        serde_json::from_str(meta_text).map_err(|e| format!("HMCL modpack.json 解析失败：{e}"))?;
    let pack: serde_json::Value = serde_json::from_str(pack_text)
        .map_err(|e| format!("HMCL minecraft/pack.json 解析失败：{e}"))?;

    let pack_id = json_string(&pack, "id");
    let pack_id_version = find_mc_version(&pack_id);
    let mc_version = first_nonempty([
        meta.game_version.as_str(),
        json_string(&pack, "jar").as_str(),
        json_string(&pack, "inheritsFrom").as_str(),
        pack_id_version.as_deref().unwrap_or(""),
        json_string(&pack, "assetIndex.id").as_str(),
    ]);
    if mc_version.is_empty() {
        return Err("HMCL 整合包没有声明 Minecraft 版本（modpack.json.gameVersion 与 minecraft/pack.json 都为空）".into());
    }

    let (loader, loader_version, optifine) = detect_hmcl_loader(&pack, &mc_version)?;
    let name = if meta.name.trim().is_empty() {
        archive_stem(archive)
    } else {
        meta.name
    };

    Ok(PackPlan {
        name,
        version: meta.version,
        mc_version,
        loader,
        loader_version,
        optifine_version: optifine,
        files: Vec::new(),
        content_prefixes: vec!["minecraft/"],
        skip_content: vec!["pack.json"],
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HmclMeta {
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default, alias = "game_version")]
    game_version: String,
}

/// 从 HMCL pack.json 的 libraries / patches 中识别加载器与版本。
fn detect_hmcl_loader(
    pack: &serde_json::Value,
    mc_version: &str,
) -> Result<(String, String, Option<String>), String> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut optifine: Option<String> = None;

    if let Some(libraries) = pack.get("libraries").and_then(|v| v.as_array()) {
        for library in libraries {
            let Some(name) = library.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let parts: Vec<&str> = name.split(':').collect();
            if parts.len() < 3 {
                continue;
            }
            let (group, artifact, version) = (parts[0], parts[1], parts[2]);
            let mapped = match (group, artifact) {
                ("net.minecraftforge", "forge")
                | ("net.minecraftforge", "fmlloader")
                | ("net.minecraftforge", "fmlcore") => Some("Forge"),
                ("net.neoforged", "neoforge")
                | ("net.neoforged", "forge")
                | ("net.neoforged", "fmlcore") => Some("NeoForge"),
                ("net.fabricmc", "fabric-loader") => Some("Fabric"),
                ("org.quiltmc", "quilt-loader") => Some("Quilt"),
                ("com.mumfrey", "liteloader") => Some("LiteLoader"),
                _ => None,
            };
            if let Some(loader) = mapped {
                let normalized = normalize_loader_version(loader, version, mc_version);
                if !found.iter().any(|(l, _)| l == loader) {
                    found.push((loader.to_string(), normalized));
                }
            } else if group.eq_ignore_ascii_case("optifine")
                || artifact.eq_ignore_ascii_case("OptiFine")
            {
                optifine = Some(normalize_optifine_version(version, mc_version));
            }
        }
    }

    // 部分 HMCL 版本把组件写在 patches 里，libraries 可能被精简；
    // 也有整合包把 Forge 放 libraries、OptiFine 放 patches，因此不能只在
    // found 为空时扫描 patches。
    if let Some(patches) = pack.get("patches").and_then(|v| v.as_array()) {
        for patch in patches {
            let Some(id) = patch.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let id = id.to_ascii_lowercase();
            let mapped = if id.starts_with("net.minecraftforge") {
                Some("Forge")
            } else if id.starts_with("net.neoforged") {
                Some("NeoForge")
            } else if id.starts_with("net.fabricmc") {
                Some("Fabric")
            } else if id.starts_with("org.quiltmc") {
                Some("Quilt")
            } else if id.starts_with("com.mumfrey.liteloader") {
                Some("LiteLoader")
            } else {
                None
            };
            if let Some(loader) = mapped {
                let version = patch.get("version").and_then(|v| v.as_str()).unwrap_or("");
                if !version.is_empty() && !found.iter().any(|(l, _)| l == loader) {
                    found.push((
                        loader.to_string(),
                        normalize_loader_version(loader, version, mc_version),
                    ));
                }
            } else if id.starts_with("net.optifine") || id.starts_with("optifine") {
                let version = patch.get("version").and_then(|v| v.as_str()).unwrap_or("");
                if version.is_empty() {
                    return Err("HMCL 整合包的 OptiFine patch 没有版本号".into());
                }
                optifine = Some(normalize_optifine_version(version, mc_version));
            }
        }
    }

    if found.len() > 1 {
        return Err(format!(
            "这个 HMCL 整合包同时声明了多个加载器（{}），当前版本暂不支持组合安装。",
            found
                .iter()
                .map(|(l, v)| format!("{l} {v}"))
                .collect::<Vec<_>>()
                .join(" + ")
        ));
    }
    let (loader, loader_version) = if found.is_empty() {
        ("Vanilla".to_string(), String::new())
    } else {
        found.remove(0)
    };
    validate_optifine_combo(&loader, &optifine)?;
    Ok((loader, loader_version, optifine))
}

fn normalize_loader_version(loader: &str, version: &str, mc_version: &str) -> String {
    let version = version.trim();
    let prefix = format!("{mc_version}-");
    let version = version.strip_prefix(&prefix).unwrap_or(version);
    if loader.eq_ignore_ascii_case("neoforge") && mc_version == "1.20.1" {
        version.trim_start_matches(&prefix).to_string()
    } else {
        version.to_string()
    }
}

/// MultiMC / HMCL 可能把 OptiFine 版本写成 `1.20.1_HD_U_I6`、
/// `1.20.1-HD_U_I6` 或直接 `HD_U_I6`，统一成 BMCLAPI 需要的短版本。
fn normalize_optifine_version(version: &str, mc_version: &str) -> String {
    let mut value = version.trim();
    for prefix in [format!("{mc_version}_"), format!("{mc_version}-")] {
        if let Some(rest) = value.strip_prefix(&prefix) {
            value = rest;
            break;
        }
    }
    value.to_string()
}

/// OptiFine 只能以两种方式与整合包组合：
/// - Forge：OptiFine 作为普通模组放进 mods；
/// - 原版：使用 OptiFine 自己的 launchwrapper profile。
///
/// Fabric / Quilt 需要 OptiFabric 兼容层，NeoForge 没有可用组合，直接拒绝，
/// 避免装出一个启动必崩的实例。
fn validate_optifine_combo(loader: &str, optifine: &Option<String>) -> Result<(), String> {
    let Some(version) = optifine else {
        return Ok(());
    };
    if loader.eq_ignore_ascii_case("forge") || loader.eq_ignore_ascii_case("vanilla") {
        return Ok(());
    }
    if loader.eq_ignore_ascii_case("neoforge") {
        return Err(format!(
            "整合包同时声明了 NeoForge 和 OptiFine {version}；OptiFine 不支持 NeoForge，请改用 Forge 版整合包或移除 OptiFine。"
        ));
    }
    Err(format!(
        "整合包同时声明了 {loader} 和 OptiFine {version}；Fabric / Quilt 需要 OptiFabric 兼容层，当前版本只支持 Forge / 原版 + OptiFine。请改用 Forge 版整合包，或移除 OptiFine 后安装 Iris / Embeddium。"
    ))
}

fn archive_stem(archive: &Path) -> String {
    archive
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "整合包".into())
}

fn first_nonempty<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    values
        .into_iter()
        .map(str::trim)
        .find(|v| !v.is_empty())
        .unwrap_or("")
        .to_string()
}

fn json_string(value: &serde_json::Value, path: &str) -> String {
    let mut current = value;
    for key in path.split('.') {
        current = &current[key];
    }
    current.as_str().unwrap_or("").to_string()
}

fn find_mc_version(text: &str) -> Option<String> {
    for token in text.split(|c: char| !c.is_ascii_digit() && c != '.') {
        let token = token.trim_matches('.');
        if token.starts_with("1.") && token.matches('.').count() >= 1 {
            return Some(token.to_string());
        }
    }
    None
}

fn zip_has_prefix(zip: &mut zip::ZipArchive<fs::File>, prefix: &str) -> bool {
    zip.file_names()
        .filter_map(|name| name.ok())
        .any(|name| name.starts_with(prefix))
}

fn read_zip_text(
    zip: &mut zip::ZipArchive<fs::File>,
    name: &str,
    max: u64,
) -> Result<String, String> {
    let mut entry = zip
        .by_name(name)
        .map_err(|e| format!("读取 {name} 失败：{e}"))?;
    if entry.size() > max {
        return Err(format!("{name} 超过 {}MB，已停止解析", max / 1024 / 1024));
    }
    let mut text = String::new();
    entry
        .read_to_string(&mut text)
        .map_err(|e| format!("读取 {name} 失败：{e}"))?;
    Ok(text)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MrIndex {
    #[serde(default)]
    name: String,
    #[serde(default)]
    version_id: String,
    #[serde(default)]
    files: Vec<MrFile>,
    #[serde(default)]
    dependencies: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MrFile {
    #[serde(default)]
    path: String,
    #[serde(default)]
    hashes: HashMap<String, String>,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    file_size: u64,
    #[serde(default)]
    env: Option<MrEnv>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct MrEnv {
    #[serde(default)]
    client: String,
}

fn parse_modrinth(text: &str) -> Result<PackPlan, String> {
    let index: MrIndex =
        serde_json::from_str(text).map_err(|e| format!("Modrinth 清单解析失败：{e}"))?;
    let mc_version = index
        .dependencies
        .get("minecraft")
        .cloned()
        .unwrap_or_default();
    let (loader, loader_version) = if let Some(v) = index.dependencies.get("fabric-loader") {
        ("Fabric".to_string(), v.clone())
    } else if let Some(v) = index.dependencies.get("quilt-loader") {
        ("Quilt".to_string(), v.clone())
    } else if let Some(v) = index.dependencies.get("forge") {
        ("Forge".to_string(), v.clone())
    } else if let Some(v) = index.dependencies.get("neoforge") {
        ("NeoForge".to_string(), v.clone())
    } else {
        ("Vanilla".to_string(), String::new())
    };
    if loader != "Vanilla" && loader_version.trim().is_empty() {
        return Err(format!("整合包声明了 {loader}，但没有加载器版本号"));
    }

    let mut files = Vec::new();
    for file in index.files {
        if file
            .env
            .as_ref()
            .is_some_and(|env| env.client.eq_ignore_ascii_case("unsupported"))
        {
            continue;
        }
        let url = file
            .downloads
            .iter()
            .find(|u| u.starts_with("https://"))
            .cloned()
            .ok_or_else(|| format!("整合包文件 {} 没有 https 下载地址", file.path))?;
        let sha1 = file.hashes.get("sha1").cloned().unwrap_or_default();
        files.push(PackFile {
            path: file.path,
            url,
            sha1,
            size: file.file_size,
            cf: None,
        });
    }

    Ok(PackPlan {
        name: if index.name.trim().is_empty() {
            index.version_id.clone()
        } else {
            index.name
        },
        version: index.version_id,
        mc_version,
        loader,
        loader_version,
        optifine_version: None,
        files,
        content_prefixes: vec!["overrides/", "client-overrides/"],
        skip_content: Vec::new(),
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfManifest {
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    minecraft: CfMinecraft,
    #[serde(default)]
    mod_loaders: Vec<CfModLoader>,
    #[serde(default)]
    files: Vec<CfModFile>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CfMinecraft {
    #[serde(default)]
    version: String,
    /// 1.20.1 之后的 CurseForge 清单把 modLoaders 放在 minecraft 对象里；
    /// 少数旧清单放在顶层，因此两处都解析并优先使用内层。
    #[serde(default)]
    mod_loaders: Vec<CfModLoader>,
}

#[derive(Debug, Deserialize)]
struct CfModLoader {
    #[serde(default)]
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Debug, Deserialize)]
struct CfModFile {
    #[serde(rename = "projectID", default)]
    project_id: u64,
    #[serde(rename = "fileID", default)]
    file_id: u64,
    #[serde(default)]
    #[allow(dead_code)]
    required: bool,
}

fn parse_curseforge(text: &str) -> Result<PackPlan, String> {
    let manifest: CfManifest =
        serde_json::from_str(text).map_err(|e| format!("CurseForge 清单解析失败：{e}"))?;
    let loaders = if manifest.minecraft.mod_loaders.is_empty() {
        &manifest.mod_loaders
    } else {
        &manifest.minecraft.mod_loaders
    };
    let loader_entry = loaders
        .iter()
        .find(|l| l.primary)
        .or_else(|| loaders.first())
        .ok_or_else(|| "CurseForge 整合包没有声明 modLoaders".to_string())?;
    let (loader_key, loader_version) = loader_entry
        .id
        .split_once('-')
        .ok_or_else(|| format!("无法识别的 CurseForge 加载器：{}", loader_entry.id))?;
    let loader = match loader_key.to_ascii_lowercase().as_str() {
        "fabric" => "Fabric",
        "quilt" => "Quilt",
        "forge" => "Forge",
        "neoforge" => "NeoForge",
        _ => return Err(format!("暂不支持的 CurseForge 加载器：{}", loader_entry.id)),
    };
    if manifest.minecraft.version.trim().is_empty() {
        return Err("CurseForge 整合包没有声明 Minecraft 版本".into());
    }
    let files = manifest
        .files
        .into_iter()
        .filter(|f| f.project_id > 0 && f.file_id > 0)
        .map(|f| PackFile {
            path: String::new(),
            url: String::new(),
            sha1: String::new(),
            size: 0,
            cf: Some((f.project_id.to_string(), f.file_id.to_string())),
        })
        .collect();
    Ok(PackPlan {
        name: if manifest.name.trim().is_empty() {
            "CurseForge 整合包".into()
        } else {
            manifest.name
        },
        version: manifest.version,
        mc_version: manifest.minecraft.version,
        loader: loader.to_string(),
        loader_version: loader_version.to_string(),
        optifine_version: None,
        files,
        content_prefixes: vec!["overrides/"],
        skip_content: Vec::new(),
    })
}

/* ---------------- 文件下载 / 解压 ---------------- */

async fn download_pack_file(
    client: &reqwest::Client,
    file: PackFile,
    run_dir: &Path,
) -> Result<(), String> {
    let (url, sha1, size, relative) = if let Some((project_id, file_id)) = &file.cf {
        let resolved =
            crate::content::resolve_content_file(client, project_id, file_id, "curseforge")
                .await
                .map_err(|e| format!("CurseForge 文件 {file_id} 解析失败：{e}"))?;
        crate::content::validate_content_url(&resolved.url, "curseforge")?;
        let name = safe_component(&resolved.file_name, &format!("{project_id}-{file_id}.jar"));
        (
            resolved.url,
            resolved.sha1,
            resolved.size,
            format!("mods/{name}"),
        )
    } else {
        validate_pack_url(&file.url)?;
        (file.url, file.sha1, file.size, file.path)
    };
    if url.is_empty() {
        return Err("整合包文件缺少下载地址".into());
    }
    let dest = safe_join(run_dir, &relative)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建 {} 目录失败：{e}", parent.display()))?;
    }
    crate::download::fetch_to_file(
        client,
        &url,
        &dest,
        &sha1,
        size,
        crate::config::load().file_threads(),
    )
    .await
    .map_err(|e| format!("下载 {} 失败：{e}", dest.display()))?;
    Ok(())
}

/// 整合包清单里的下载地址只允许可信 CDN，避免压缩包被塞入任意内网地址。
fn validate_pack_url(raw: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(raw).map_err(|_| "整合包文件下载地址无效".to_string())?;
    if url.scheme() != "https" {
        return Err("整合包文件必须使用 https".into());
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let allowed = host == "modrinth.com"
        || host.ends_with(".modrinth.com")
        || host == "forgecdn.net"
        || host.ends_with(".forgecdn.net")
        || host == "mcimirror.top"
        || host.ends_with(".mcimirror.top")
        || host == "github.com"
        || host.ends_with(".github.com")
        || host == "githubusercontent.com"
        || host.ends_with(".githubusercontent.com");
    if !allowed {
        return Err(format!("不支持的整合包文件域名：{host}"));
    }
    Ok(())
}

fn extract_pack_content(
    archive: &Path,
    run_dir: &Path,
    prefixes: &[&str],
    skip: &[&str],
) -> Result<usize, String> {
    let file = fs::File::open(archive).map_err(|e| format!("打开整合包失败：{e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("解析整合包失败：{e}"))?;
    let mut copied = 0usize;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| format!("读取整合包条目失败：{e}"))?;
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let name = name.to_string_lossy().replace('\\', "/");
        let Some(relative) = prefixes.iter().find_map(|prefix| name.strip_prefix(prefix)) else {
            continue;
        };
        if relative.trim().is_empty() || entry.is_dir() {
            continue;
        }
        if skip.contains(&relative) {
            continue;
        }
        // 启动器自己生成/维护的实例元信息不能被整合包覆盖。
        if matches!(relative, "version.json" | "instance.json") {
            continue;
        }
        let dest = safe_join(run_dir, relative)?;
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建覆盖文件目录失败：{e}"))?;
        }
        let mut out =
            fs::File::create(&dest).map_err(|e| format!("写入 {} 失败：{e}", dest.display()))?;
        std::io::copy(&mut entry, &mut out)
            .map_err(|e| format!("解压 {} 失败：{e}", dest.display()))?;
        copied += 1;
    }
    Ok(copied)
}

fn safe_join(base: &Path, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if rel.is_absolute() {
        return Err(format!("整合包路径不能是绝对路径：{relative}"));
    }
    for component in rel.components() {
        match component {
            Component::Normal(_) => {}
            _ => return Err(format!("整合包路径包含非法目录：{relative}")),
        }
    }
    Ok(base.join(rel))
}

fn safe_component(raw: &str, fallback: &str) -> String {
    let mut name: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    name = name.trim().to_string();
    if name.is_empty() || name == "." || name == ".." {
        name = fallback.to_string();
    }
    if name.chars().count() > 160 {
        name = name.chars().take(160).collect();
    }
    name
}

/* ---------------- 实例导出 ---------------- */

/// 导出结果，前端用于提示与任务栏。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub path: String,
    pub file_count: usize,
    pub bytes: u64,
}

/// 可导出的实例内容：只收整合包需要的目录，避免把存档、日志、截图一起打进去。
/// `saves` 由用户勾选后再加入。
const EXPORT_DIRS: &[&str] = &[
    "mods",
    "config",
    "defaultconfigs",
    "kubejs",
    "scripts",
    "resourcepacks",
    "shaderpacks",
    "packmenu",
    "openloader",
    "global_packs",
    "saves",
];

/// 把实例导出为 Modrinth `.mrpack`。
///
/// 采用 `overrides/` 携带全部文件、`files` 留空的方式：这样不需要知道每个
/// 模组的平台 project/file ID，也能被 HMCL、Prism、Modrinth App 等支持
/// `.mrpack` 的启动器导入。加载器版本写进 `dependencies`，导入方会先装对应
/// 的 Minecraft 与 Forge/Fabric/Quilt/NeoForge。
#[tauri::command]
pub async fn export_modpack(
    version_id: String,
    dest: String,
    include_saves: Option<bool>,
    format: Option<String>,
    categories: Option<Vec<String>>,
) -> Result<ExportResult, String> {
    let meta = crate::versions::load_instance(&version_id)
        .ok_or_else(|| "实例不存在，无法导出".to_string())?;
    let local = meta.local.clone();
    let run_dir = meta.run_dir();
    let dest = PathBuf::from(dest);
    let format = format.unwrap_or_else(|| "mrpack".into()).to_lowercase();
    if format != "mrpack" && format != "curseforge" {
        return Err("只支持导出 Modrinth .mrpack 或 CurseForge .zip".into());
    }
    let include_saves = include_saves.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        export_modpack_inner(
            &local,
            &run_dir,
            &dest,
            include_saves,
            &format,
            categories.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("导出任务失败：{e}"))?
}

fn normalize_export_categories(categories: Option<&[String]>, include_saves: bool) -> Vec<String> {
    let mut out: Vec<String> = categories
        .map(|list| {
            list.iter()
                .map(|c| c.trim().to_ascii_lowercase())
                .filter(|c| !c.is_empty())
                .collect()
        })
        .unwrap_or_else(|| {
            ["mods", "config", "resourcepacks", "shaderpacks", "options"]
                .into_iter()
                .map(String::from)
                .collect()
        });
    if include_saves && !out.iter().any(|c| c == "saves") {
        out.push("saves".into());
    }
    out
}

fn export_file_allowed(relative: &str, categories: &[String]) -> bool {
    let top = relative.split('/').next().unwrap_or(relative);
    categories.iter().any(|category| match category.as_str() {
        "mods" => top == "mods",
        "config" => matches!(
            top,
            "config"
                | "defaultconfigs"
                | "kubejs"
                | "scripts"
                | "packmenu"
                | "openloader"
                | "global_packs"
        ),
        "resourcepacks" => top == "resourcepacks",
        "shaderpacks" => top == "shaderpacks",
        "saves" => top == "saves",
        "options" => relative == "options.txt" || relative == "servers.dat",
        _ => false,
    })
}

fn export_modpack_inner(
    meta: &LocalVersion,
    run_dir: &Path,
    dest: &Path,
    include_saves: bool,
    format: &str,
    categories: Option<&[String]>,
) -> Result<ExportResult, String> {
    if !run_dir.is_dir() {
        return Err(format!("实例目录不存在：{}", run_dir.display()));
    }
    let (dest, manifest_name, manifest) = if format == "curseforge" {
        (
            ensure_extension(dest, "zip"),
            "manifest.json",
            build_cf_export_manifest(meta),
        )
    } else {
        (
            ensure_extension(dest, "mrpack"),
            "modrinth.index.json",
            build_export_manifest(meta),
        )
    };
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("创建导出目录失败：{e}"))?;
    }
    // 防止把导出包写回实例内部，之后又被下一次导出当成内容打包。
    if path_is_inside(&dest, run_dir) {
        return Err("不能把整合包导出到实例自己的目录里，请换一个位置".into());
    }

    let files = {
        let categories = normalize_export_categories(categories, include_saves);
        collect_export_files(run_dir, &categories)?
    };
    let tmp = dest.with_extension(if format == "curseforge" {
        "zip.part"
    } else {
        "mrpack.part"
    });
    let result = (|| -> Result<(), String> {
        let file = fs::File::create(&tmp).map_err(|e| format!("创建整合包失败：{e}"))?;
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o644);
        zip.start_file(manifest_name, opts)
            .map_err(|e| format!("写入整合包清单失败：{e}"))?;
        let text = serde_json::to_string_pretty(&manifest)
            .map_err(|e| format!("生成整合包清单失败：{e}"))?;
        zip.write_all(text.as_bytes())
            .map_err(|e| format!("写入整合包清单失败：{e}"))?;
        for (src, relative) in &files {
            let name = format!("overrides/{relative}");
            zip.start_file(name, opts)
                .map_err(|e| format!("写入整合包条目 {relative} 失败：{e}"))?;
            let mut input =
                fs::File::open(src).map_err(|e| format!("读取 {} 失败：{e}", src.display()))?;
            std::io::copy(&mut input, &mut zip)
                .map_err(|e| format!("打包 {} 失败：{e}", src.display()))?;
        }
        zip.finish().map_err(|e| format!("完成整合包失败：{e}"))?;
        fs::rename(&tmp, &dest).map_err(|e| format!("保存整合包失败：{e}"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result?;
    let bytes = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        path: dest.to_string_lossy().to_string(),
        file_count: files.len(),
        bytes,
    })
}

fn ensure_extension(path: &Path, extension: &str) -> PathBuf {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ext == extension {
        path.to_path_buf()
    } else {
        path.with_extension(extension)
    }
}

fn path_is_inside(path: &Path, base: &Path) -> bool {
    // 目标文件通常还不存在，不能直接 canonicalize；用父目录 + 文件名判断。
    let resolved = if path.exists() {
        path.canonicalize().ok()
    } else {
        path.parent()
            .and_then(|p| p.canonicalize().ok())
            .map(|p| p.join(path.file_name().unwrap_or_default()))
    };
    let (Some(path), Ok(base)) = (resolved, base.canonicalize()) else {
        return false;
    };
    path.starts_with(base)
}

/// 生成 `.mrpack` 的 `modrinth.index.json`。`files` 留空，内容全部走 overrides。
fn build_export_manifest(meta: &LocalVersion) -> serde_json::Value {
    let mut dependencies = serde_json::Map::new();
    dependencies.insert(
        "minecraft".into(),
        serde_json::Value::String(meta.mc_version.clone()),
    );
    let key = match meta.loader.to_ascii_lowercase().as_str() {
        "forge" => Some("forge"),
        "neoforge" => Some("neoforge"),
        "fabric" => Some("fabric-loader"),
        "quilt" => Some("quilt-loader"),
        _ => None,
    };
    if let Some(key) = key
        && !meta.loader_version.trim().is_empty()
    {
        dependencies.insert(
            key.into(),
            serde_json::Value::String(meta.loader_version.clone()),
        );
    }
    serde_json::json!({
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": "1.0.0",
        "name": meta.name,
        "summary": format!("由 MC Weather Launcher 导出的整合包 · MC {}", meta.mc_version),
        "files": [],
        "dependencies": serde_json::Value::Object(dependencies),
    })
}

fn build_cf_export_manifest(meta: &LocalVersion) -> serde_json::Value {
    let loader_id = if meta.loader.eq_ignore_ascii_case("vanilla")
        || meta.loader.trim().is_empty()
        || meta.loader_version.trim().is_empty()
    {
        String::new()
    } else {
        format!(
            "{}-{}",
            meta.loader.to_ascii_lowercase(),
            meta.loader_version.trim()
        )
    };
    let mod_loaders = if loader_id.is_empty() {
        serde_json::json!([])
    } else {
        serde_json::json!([{ "id": loader_id, "primary": true }])
    };
    serde_json::json!({
        "minecraft": {
            "version": meta.mc_version,
            "modLoaders": mod_loaders
        },
        "manifestType": "minecraftModpack",
        "manifestVersion": 1,
        "name": meta.name,
        "version": "1.0.0",
        "author": "MC Weather Launcher",
        "files": [],
        "overrides": "overrides"
    })
}

fn collect_export_files(
    run_dir: &Path,
    categories: &[String],
) -> Result<Vec<(PathBuf, String)>, String> {
    let mut files = Vec::new();
    for dir in EXPORT_DIRS {
        if !export_file_allowed(dir, categories) {
            continue;
        }
        let root = run_dir.join(dir);
        if root.is_dir() {
            collect_dir(&root, dir, &mut files)?;
        }
    }
    for name in ["options.txt", "servers.dat"] {
        if !export_file_allowed(name, categories) {
            continue;
        }
        let path = run_dir.join(name);
        if path.is_file() {
            files.push((path, name.to_string()));
        }
    }
    files.sort_by(|a, b| a.1.cmp(&b.1));
    if files.len() > 50_000 {
        return Err("实例文件超过 50000 个，导出包可能过大，请先清理不需要的模组或资源包".into());
    }
    Ok(files)
}

fn collect_dir(dir: &Path, prefix: &str, out: &mut Vec<(PathBuf, String)>) -> Result<(), String> {
    let mut entries = fs::read_dir(dir)
        .map_err(|e| format!("读取目录 {} 失败：{e}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("读取目录 {} 失败：{e}", dir.display()))?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".DS_Store" || name == "Thumbs.db" || name.ends_with(".log") {
            continue;
        }
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
        let relative = format!("{prefix}/{name}");
        if file_type.is_dir() {
            collect_dir(&path, &relative, out)?;
        } else if file_type.is_file() {
            out.push((path, relative));
        }
    }
    Ok(())
}

/* ---------------- 实例命名 / 进度 ---------------- */

fn unique_instance_id(name: &str, key: &str) -> String {
    let base = crate::loaders::safe_instance_id(name, "modpack");
    let hash = short_hash(key);
    let mut candidate = format!("{base}-{hash}");
    if candidate.chars().count() > 88 {
        candidate = candidate.chars().take(88).collect::<String>();
        candidate = candidate.trim_matches('-').to_string();
    }
    if candidate.is_empty() {
        candidate = format!("modpack-{hash}");
    }
    if !crate::versions::instance_dir(&candidate).exists() {
        return candidate;
    }
    for n in 2..100 {
        let next = format!("{candidate}-{n}");
        if !crate::versions::instance_dir(&next).exists() {
            return next;
        }
    }
    format!(
        "{candidate}-{}",
        crate::versions::chrono_like_now_reexport()
    )
}

/// FNV-1a 64 位短哈希，仅用于生成稳定的实例 ID，不涉及安全用途。
fn short_hash(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}").chars().take(8).collect()
}

fn emit(app: Option<&tauri::AppHandle>, stage: &str, done: usize, total: usize, detail: &str) {
    use tauri::Emitter;
    if let Some(app) = app {
        let _ = app.emit(
            "modpack-progress",
            serde_json::json!({
                "stage": stage,
                "done": done,
                "total": total,
                "detail": detail,
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curseforge_reads_modloaders_inside_minecraft() {
        let text = serde_json::json!({
            "name": "Create Simple by Rdzin",
            "version": "5.4",
            "minecraft": {
                "version": "1.20.1",
                "modLoaders": [{"id": "forge-47.2.19", "primary": true}]
            },
            "files": [{"projectID": 546670, "fileID": 5346048, "required": true}]
        })
        .to_string();
        let plan = parse_curseforge(&text).expect("CurseForge 清单应能解析");
        assert_eq!(plan.mc_version, "1.20.1");
        assert_eq!(plan.loader, "Forge");
        assert_eq!(plan.loader_version, "47.2.19");
        assert_eq!(plan.files.len(), 1);
        assert_eq!(
            plan.files[0].cf,
            Some(("546670".to_string(), "5346048".to_string()))
        );
    }

    #[test]
    fn modrinth_reads_pack_dependencies() {
        let text = serde_json::json!({
            "name": "Test Pack",
            "versionId": "1.0.0",
            "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.0"},
            "files": [{
                "path": "mods/example.jar",
                "hashes": {"sha1": "abc"},
                "downloads": ["https://cdn.modrinth.com/data/x/example.jar"],
                "fileSize": 12
            }]
        })
        .to_string();
        let plan = parse_modrinth(&text).expect("Modrinth 清单应能解析");
        assert_eq!(plan.mc_version, "1.21.1");
        assert_eq!(plan.loader, "Fabric");
        assert_eq!(plan.loader_version, "0.16.0");
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].path, "mods/example.jar");
    }
    #[test]
    fn export_mrpack_writes_manifest_and_overrides() {
        let root = std::env::temp_dir().join(format!(
            "mc-export-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        let run = root.join("instance");
        std::fs::create_dir_all(run.join("mods")).unwrap();
        std::fs::create_dir_all(run.join("config")).unwrap();
        std::fs::create_dir_all(run.join("saves/world")).unwrap();
        std::fs::create_dir_all(run.join("logs")).unwrap();
        std::fs::write(run.join("mods/example.jar"), b"jar").unwrap();
        std::fs::write(run.join("config/example.toml"), b"cfg").unwrap();
        std::fs::write(run.join("saves/world/level.dat"), b"level").unwrap();
        std::fs::write(run.join("logs/latest.log"), b"log").unwrap();

        let meta = LocalVersion {
            name: "导出测试包".into(),
            mc_version: "1.20.1".into(),
            loader: "Forge".into(),
            loader_version: "47.4.5".into(),
            ..Default::default()
        };
        let dest = root.join("Test Pack.mrpack");
        let result =
            export_modpack_inner(&meta, &run, &dest, false, "mrpack", None).expect("导出应成功");
        assert_eq!(
            result.file_count, 2,
            "默认只导出 mods/config，不含存档与日志"
        );
        assert!(dest.is_file());

        let file = std::fs::File::open(&dest).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        let mut names = Vec::new();
        for i in 0..zip.len() {
            names.push(zip.by_index(i).unwrap().name().unwrap().to_string());
        }
        assert!(names.contains(&"modrinth.index.json".to_string()));
        assert!(names.contains(&"overrides/mods/example.jar".to_string()));
        assert!(!names.iter().any(|n| n.contains("saves/")));
        assert!(!names.iter().any(|n| n.contains("logs/")));

        let mut index = String::new();
        use std::io::Read as _;
        zip.by_name("modrinth.index.json")
            .unwrap()
            .read_to_string(&mut index)
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&index).unwrap();
        assert_eq!(json["dependencies"]["minecraft"], "1.20.1");
        assert_eq!(json["dependencies"]["forge"], "47.4.5");
        assert_eq!(json["formatVersion"], 1);
        assert_eq!(json["files"].as_array().unwrap().len(), 0);

        let with_saves = root.join("Test Pack with saves.mrpack");
        export_modpack_inner(&meta, &run, &with_saves, true, "mrpack", None)
            .expect("带存档导出应成功");
        let file = std::fs::File::open(&with_saves).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        assert!(zip.by_name("overrides/saves/world/level.dat").is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn export_rejects_destination_inside_instance() {
        let root = std::env::temp_dir().join(format!(
            "mc-export-inside-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        let run = root.join("instance");
        std::fs::create_dir_all(run.join("mods")).unwrap();
        std::fs::write(run.join("mods/example.jar"), b"jar").unwrap();
        let meta = LocalVersion {
            name: "导出测试包".into(),
            mc_version: "1.20.1".into(),
            loader: "Fabric".into(),
            loader_version: "0.16.0".into(),
            ..Default::default()
        };
        let dest = run.join("inside.mrpack");
        let err = export_modpack_inner(&meta, &run, &dest, false, "mrpack", None).unwrap_err();
        assert!(
            err.contains("实例自己的目录"),
            "应阻止导出到实例内部，实际：{err}"
        );
        assert!(!dest.exists());
    }

    #[test]
    fn export_adds_missing_mrpack_extension() {
        let root = std::env::temp_dir().join(format!(
            "mc-export-ext-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        let run = root.join("instance");
        std::fs::create_dir_all(run.join("mods")).unwrap();
        let meta = LocalVersion {
            name: "导出测试包".into(),
            mc_version: "1.20.1".into(),
            loader: "Vanilla".into(),
            ..Default::default()
        };
        let result = export_modpack_inner(
            &meta,
            &run,
            &root.join("no-extension"),
            false,
            "mrpack",
            None,
        )
        .expect("导出应成功");
        assert!(result.path.ends_with("no-extension.mrpack"));
        assert!(root.join("no-extension.mrpack").is_file());
    }

    #[test]
    fn export_manifest_maps_fabric_dependency() {
        let meta = LocalVersion {
            name: "Fabric Pack".into(),
            mc_version: "1.21.1".into(),
            loader: "Fabric".into(),
            loader_version: "0.16.0".into(),
            ..Default::default()
        };
        let manifest = build_export_manifest(&meta);
        assert_eq!(manifest["dependencies"]["minecraft"], "1.21.1");
        assert_eq!(manifest["dependencies"]["fabric-loader"], "0.16.0");
        assert!(manifest["dependencies"].get("forge").is_none());
    }

    #[test]
    fn cf_manifest_uses_curseforge_loader_id() {
        let meta = LocalVersion {
            name: "CF Pack".into(),
            mc_version: "1.20.1".into(),
            loader: "Forge".into(),
            loader_version: "47.4.5".into(),
            ..Default::default()
        };
        let manifest = build_cf_export_manifest(&meta);
        assert_eq!(manifest["manifestType"], "minecraftModpack");
        assert_eq!(manifest["minecraft"]["version"], "1.20.1");
        assert_eq!(manifest["minecraft"]["modLoaders"][0]["id"], "forge-47.4.5");
        assert_eq!(manifest["overrides"], "overrides");
    }

    #[test]
    fn export_curseforge_zip_writes_manifest_and_filters_categories() {
        let root = std::env::temp_dir().join(format!(
            "mc-export-cf-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        let run = root.join("instance");
        std::fs::create_dir_all(run.join("mods")).unwrap();
        std::fs::create_dir_all(run.join("config")).unwrap();
        std::fs::create_dir_all(run.join("saves/world")).unwrap();
        std::fs::write(run.join("mods/example.jar"), b"jar").unwrap();
        std::fs::write(run.join("config/example.toml"), b"cfg").unwrap();
        std::fs::write(run.join("saves/world/level.dat"), b"level").unwrap();
        let meta = LocalVersion {
            name: "CF 导出测试".into(),
            mc_version: "1.20.1".into(),
            loader: "Fabric".into(),
            loader_version: "0.15.11".into(),
            ..Default::default()
        };
        let dest = root.join("cf-pack");
        let categories = vec!["mods".to_string()];
        let result =
            export_modpack_inner(&meta, &run, &dest, false, "curseforge", Some(&categories))
                .expect("CurseForge 导出应成功");
        assert!(result.path.ends_with("cf-pack.zip"));
        assert_eq!(result.file_count, 1, "只勾选 mods 时不应带配置和存档");
        let file = std::fs::File::open(&result.path).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        let mut names = Vec::new();
        for i in 0..zip.len() {
            names.push(zip.by_index(i).unwrap().name().unwrap().to_string());
        }
        assert!(names.contains(&"manifest.json".to_string()));
        assert!(names.contains(&"overrides/mods/example.jar".to_string()));
        assert!(!names.iter().any(|n| n.contains("config/")));
        assert!(!names.iter().any(|n| n.contains("saves/")));
        let mut text = String::new();
        use std::io::Read as _;
        zip.by_name("manifest.json")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["minecraft"]["modLoaders"][0]["id"], "fabric-0.15.11");
    }

    fn make_test_zip(path: &Path, files: &[(&str, &str)]) {
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in files {
            use std::io::Write as _;
            zip.start_file(*name, opts).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn multimc_pack_reads_components_and_copies_minecraft_dir() {
        let root = std::env::temp_dir().join(format!(
            "mc-multimc-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let archive = root.join("MultiMC Pack.zip");
        make_test_zip(
            &archive,
            &[
                (
                    "mmc-pack.json",
                    r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.minecraftforge","version":"47.2.0"}]}"#,
                ),
                ("instance.cfg", "name=MultiMC 测试包\nInstanceType=OneSix\n"),
                (".minecraft/mods/example.jar", "jar"),
            ],
        );
        let plan = parse_pack(&archive).expect("MultiMC 包应能解析");
        assert_eq!(plan.name, "MultiMC 测试包");
        assert_eq!(plan.mc_version, "1.20.1");
        assert_eq!(plan.loader, "Forge");
        assert_eq!(plan.loader_version, "47.2.0");
        assert_eq!(plan.content_prefixes, vec![".minecraft/"]);

        let run = root.join("run");
        std::fs::create_dir_all(&run).unwrap();
        let copied =
            extract_pack_content(&archive, &run, &plan.content_prefixes, &plan.skip_content)
                .unwrap();
        assert_eq!(copied, 1);
        assert!(run.join("mods/example.jar").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hmcl_pack_reads_pack_json_and_skips_pack_manifest() {
        let root = std::env::temp_dir().join(format!(
            "mc-hmcl-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let archive = root.join("HMCL Pack.zip");
        make_test_zip(
            &archive,
            &[
                (
                    "modpack.json",
                    r#"{"name":"HMCL 测试包","version":"1.2.0","gameVersion":"1.20.1"}"#,
                ),
                (
                    "minecraft/pack.json",
                    r#"{"id":"1.20.1-forge-47.2.0","jar":"1.20.1","libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.2.0"}]}"#,
                ),
                ("minecraft/mods/example.jar", "jar"),
                ("minecraft/config/example.toml", "cfg"),
            ],
        );
        let plan = parse_pack(&archive).expect("HMCL 包应能解析");
        assert_eq!(plan.name, "HMCL 测试包");
        assert_eq!(plan.version, "1.2.0");
        assert_eq!(plan.mc_version, "1.20.1");
        assert_eq!(plan.loader, "Forge");
        assert_eq!(plan.loader_version, "47.2.0");
        assert_eq!(plan.content_prefixes, vec!["minecraft/"]);
        assert_eq!(plan.skip_content, vec!["pack.json"]);

        let run = root.join("run");
        std::fs::create_dir_all(&run).unwrap();
        let copied =
            extract_pack_content(&archive, &run, &plan.content_prefixes, &plan.skip_content)
                .unwrap();
        assert_eq!(
            copied, 2,
            "只复制 mods/config，pack.json 不应落到实例根目录"
        );
        assert!(run.join("mods/example.jar").is_file());
        assert!(run.join("config/example.toml").is_file());
        assert!(!run.join("pack.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn multimc_pack_accepts_forge_with_optifine() {
        let root = std::env::temp_dir().join(format!(
            "mc-multimc-optifine-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let archive = root.join("OptiFine.zip");
        make_test_zip(
            &archive,
            &[(
                "mmc-pack.json",
                r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.minecraftforge","version":"47.2.0"},{"uid":"net.optifine","version":"HD_U_I5"}]}"#,
            )],
        );
        let plan = parse_pack(&archive).expect("Forge + OptiFine 应能解析");
        assert_eq!(plan.loader, "Forge");
        assert_eq!(plan.optifine_version.as_deref(), Some("HD_U_I5"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hmcl_pack_accepts_optifine_only() {
        let meta = r#"{"name":"OptiFine Pack","gameVersion":"1.20.1"}"#;
        let pack =
            r#"{"id":"1.20.1","libraries":[{"name":"net.optifine:OptiFine:1.20.1_HD_U_I5"}]}"#;
        let plan = parse_hmcl(meta, pack, Path::new("OptiFine.zip")).expect("纯 OptiFine 应能解析");
        assert_eq!(plan.loader, "Vanilla");
        assert_eq!(plan.optifine_version.as_deref(), Some("HD_U_I5"));
    }

    #[test]
    fn multimc_pack_rejects_fabric_with_optifine() {
        let root = std::env::temp_dir().join(format!(
            "mc-multimc-optifine-fabric-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let archive = root.join("OptiFine-Fabric.zip");
        make_test_zip(
            &archive,
            &[(
                "mmc-pack.json",
                r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.15.11"},{"uid":"net.optifine","version":"1.20.1_HD_U_I5"}]}"#,
            )],
        );
        let err = parse_pack(&archive).unwrap_err();
        assert!(
            err.contains("OptiFabric"),
            "应明确说明 Fabric 需要 OptiFabric，实际：{err}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn optifine_version_strips_minecraft_prefix() {
        assert_eq!(
            normalize_optifine_version("1.20.1_HD_U_I5", "1.20.1"),
            "HD_U_I5"
        );
        assert_eq!(
            normalize_optifine_version("1.20.1-HD_U_I5_pre4", "1.20.1"),
            "HD_U_I5_pre4"
        );
        assert_eq!(normalize_optifine_version("HD_U_I5", "1.20.1"), "HD_U_I5");
    }

    #[test]
    fn custom_url_normalization() {
        assert_eq!(
            normalize_modpack_url("  https://cdn.example.com/pack.mrpack  ").unwrap(),
            "https://cdn.example.com/pack.mrpack"
        );
        // 缺少协议时自动补 https
        assert_eq!(
            normalize_modpack_url("example.com/files/pack.zip").unwrap(),
            "https://example.com/files/pack.zip"
        );
        // 允许 http（自建下载站 / 局域网）
        assert!(normalize_modpack_url("http://192.168.1.5/pack.zip").is_ok());
        for bad in [
            "",
            "   ",
            "ftp://example.com/pack.zip",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://",
        ] {
            assert!(
                normalize_modpack_url(bad).is_err(),
                "应拒绝无效网址：{bad:?}"
            );
        }
    }

    #[test]
    fn custom_url_pack_names() {
        assert_eq!(
            url_pack_names("https://cdn.example.com/files/Create%20Pack%20v1.2.mrpack?download=1"),
            ("Create Pack v1.2".to_string(), "mrpack".to_string())
        );
        assert_eq!(
            url_pack_names("https://example.com/a/b/MyPack.ZIP"),
            ("MyPack".to_string(), "zip".to_string())
        );
        assert_eq!(
            url_pack_names("https://example.com/download?id=123"),
            ("download".to_string(), "zip".to_string())
        );
        assert_eq!(
            url_pack_names("https://example.com/"),
            ("url-pack".to_string(), "zip".to_string())
        );
    }

    #[test]
    fn custom_url_zip_head_detection() {
        let dir = std::env::temp_dir().join(format!(
            "mc-url-ziphead-{}-{}",
            std::process::id(),
            crate::versions::chrono_like_now_reexport()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let zip_file = dir.join("good.zip");
        make_test_zip(&zip_file, &[("manifest.json", "{}")]);
        assert!(zip_head_ok(&zip_file), "真实 zip 应通过");
        let html_file = dir.join("bad.zip");
        std::fs::write(&html_file, "<!DOCTYPE html><html>404</html>").unwrap();
        assert!(!zip_head_ok(&html_file), "网页不应被当成整合包");
        assert!(!zip_head_ok(&dir.join("missing.zip")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
