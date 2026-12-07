//! 整合包安装：解析 Modrinth `.mrpack` / CurseForge `manifest.json`，
//! 自动创建实例、安装真实加载器、下载模组与覆盖文件。
//!
//! 与旧 `download_content(kind=modpack)` 的区别：旧逻辑只把压缩包丢进
//! 实例的 `modpacks/` 目录；这里按 HMCL 一类启动器的做法，把整合包当成
//! “创建一个新实例”的完整流程，不需要用户先选实例。

use futures::stream::{self, StreamExt};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::model::LocalVersion;

#[derive(Debug, Clone)]
struct PackPlan {
    name: String,
    version: String,
    mc_version: String,
    loader: String,
    loader_version: String,
    files: Vec<PackFile>,
    /// 需要解压到实例根目录的前缀（Modrinth: overrides/ + client-overrides/）。
    override_prefixes: Vec<&'static str>,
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
) -> Result<LocalVersion, String> {
    install_modpack_inner(&project_id, &version_id, &source, Some(&app)).await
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

/// 从本地文件安装整合包。支持 Modrinth `.mrpack` 与 CurseForge `.zip`。
#[tauri::command]
pub async fn install_local_modpack(
    app: tauri::AppHandle,
    path: String,
) -> Result<LocalVersion, String> {
    install_local_modpack_inner(&path, Some(&app)).await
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
        return Err("只支持 Modrinth .mrpack 或 CurseForge .zip 整合包".into());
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
        // 与 HMCL 一致：整合包需要的 Java 也由启动器准备，避免安装完成后
        // 因缺少 Java 21/25 而无法直接启动。已有精确版本时不会重复下载。
        if let Some(major) = crate::java::required_major(&plan.mc_version) {
            emit(app, "正在检查 Java 运行时", 0, 1, &format!("Java {major}"));
            crate::loaders::ensure_java(major).await?;
        }
        emit(
            app,
            &format!("正在安装 {} {}", plan.mc_version, plan.loader),
            0,
            1,
            &plan.name,
        );
        install_loader_for_plan(&plan, &instance_id, app).await?;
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
                let label = result?;
                done += 1;
                emit(app, "正在下载整合包文件", done, total, &label);
            }
        }

        // 5. 解压 overrides / client-overrides（配置、资源包、默认按键等）。
        emit(app, "正在应用整合包覆盖文件", 0, 1, "");
        extract_overrides(archive, &run_dir, &plan.override_prefixes)?;

        // 6. 把实例显示名改成整合包名，并写一份整合包元信息，便于以后识别。
        let mut meta = crate::versions::load_instance(&instance_id)
            .ok_or_else(|| "整合包实例登记失败：找不到 instance.json".to_string())?;
        meta.local.name = plan.name.clone();
        meta.local.version_type = "release".into();
        meta.local.loader = plan.loader.clone();
        meta.local.loader_version = plan.loader_version.clone();
        crate::versions::save_instance(&meta)?;
        let info = serde_json::json!({
            "name": plan.name,
            "version": plan.version,
            "project_id": project_id,
            "version_id": version_id,
            "source": source,
            "minecraft": plan.mc_version,
            "loader": plan.loader,
            "loader_version": plan.loader_version,
            "files": plan.files.len(),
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
        return install_vanilla_instance(plan, instance_id, app).await;
    }
    crate::loaders::install_loader_named(
        &plan.loader,
        &plan.mc_version,
        &plan.loader_version,
        Some(instance_id),
        Some(&plan.name),
        app,
    )
    .await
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
    if names.iter().any(|n| n == "manifest.json") {
        let text = read_zip_text(&mut zip, "manifest.json", 8 * 1024 * 1024)?;
        return parse_curseforge(&text);
    }
    if names.iter().any(|n| n == "modpack.json") {
        return Err("这是 HMCL 自建整合包格式，缺少标准的 Minecraft 版本 / 下载文件清单；暂不能自动安装。请先用 HMCL 导入，或在下载页选择 Modrinth / CurseForge 整合包。".into());
    }
    Err("压缩包里没有 modrinth.index.json / manifest.json，无法识别整合包格式".into())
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
        files,
        override_prefixes: vec!["overrides/", "client-overrides/"],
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
        files,
        override_prefixes: vec!["overrides/"],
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

fn extract_overrides(archive: &Path, run_dir: &Path, prefixes: &[&str]) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|e| format!("打开整合包失败：{e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("解析整合包失败：{e}"))?;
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
        let dest = safe_join(run_dir, relative)?;
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建覆盖文件目录失败：{e}"))?;
        }
        let mut out =
            fs::File::create(&dest).map_err(|e| format!("写入 {} 失败：{e}", dest.display()))?;
        std::io::copy(&mut entry, &mut out)
            .map_err(|e| format!("解压 {} 失败：{e}", dest.display()))?;
    }
    Ok(())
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
}
