//! 模组加载器：Fabric / Quilt / Forge / NeoForge / LiteLoader 版本查询与安装登记。

use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::model::{LoaderVersion, LocalVersion};
use crate::versions::{self, InstanceMeta};

const FORGE_META: &str =
    "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml";
// neoforged.net 在部分网络下不可达，使用其 forgecdn 镜像仓库。
const NEOFORGE_META: &str =
    "https://neoforged.forgecdn.net/releases/net/neoforged/neoforge/maven-metadata.xml";
const LITELOADER_JSON: &str = "https://dl.liteloader.com/versions/versions.json";

/// 加载器安装会同时写 libraries / versions，双击或并行安装必须串行，
/// 否则两个 installer 会互相覆盖同一个实例目录。
static INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 加载器安装阶段进度：前端后台任务列表据此显示“正在做什么 / 哪个文件”。
///
/// 安装过程没有逐字节进度，但阶段是固定的；用自增阶段号让进度条真正往前走，
/// 而不是从头到尾停在 6%。`install_loader_named` 每次安装前会重置计数。
static LOADER_STEP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn reset_loader_progress() {
    LOADER_STEP.store(0, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn emit_loader(app: Option<&tauri::AppHandle>, stage: &str, detail: &str) {
    if let Some(app) = app {
        use tauri::Emitter;
        let done = LOADER_STEP.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let _ = app.emit(
            "loader-progress",
            serde_json::json!({"stage": stage, "detail": detail, "done": done, "total": 8}),
        );
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FabricLoaderEntry {
    loader: FabricLoader,
    #[serde(default)]
    game_version: String,
}

#[derive(Debug, Deserialize)]
struct FabricLoader {
    version: String,
    #[serde(default)]
    stable: bool,
}

/// BMCLAPI 的 OptiFine 版本条目。
#[derive(Debug, Deserialize)]
struct OptiFineEntry {
    #[serde(default)]
    mcversion: String,
    #[serde(default)]
    patch: String,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    filename: String,
    #[serde(default)]
    #[allow(dead_code)]
    forge: String,
}

/// 把 `HD_U_I6` / `HD_U_I5_pre4` 拆成 BMCLAPI 需要的 type 与 patch。
fn optifine_parts(version: &str) -> Option<(String, String)> {
    if let Some((kind, patch)) = version.rsplit_once("_pre") {
        if kind.is_empty() || patch.is_empty() {
            return None;
        }
        return Some((kind.to_string(), format!("pre{patch}")));
    }
    let (kind, patch) = version.rsplit_once('_')?;
    if kind.is_empty() || patch.is_empty() {
        return None;
    }
    Some((kind.to_string(), patch.to_string()))
}

/// 从 maven-metadata.xml 文本中提取全部 `<version>` 条目。
fn maven_versions(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<version>") {
        let after = &rest[start + "<version>".len()..];
        match after.find("</version>") {
            Some(end) => {
                out.push(after[..end].to_string());
                rest = &after[end..];
            }
            None => break,
        }
    }
    out
}

/// 判断是否为预发布版本（alpha / beta / rc / snapshot）。
fn is_prerelease(v: &str) -> bool {
    let v = v.to_lowercase();
    v.contains("alpha") || v.contains("beta") || v.contains("rc") || v.contains("snapshot")
}

/// 查询某加载器在指定 MC 版本下的可用版本。
#[tauri::command]
pub async fn list_loader(loader: String, mc_version: String) -> Result<Vec<LoaderVersion>, String> {
    let client = reqwest::Client::new();
    match loader.to_lowercase().as_str() {
        "fabric" => {
            let url = format!("https://meta.fabricmc.net/v2/versions/loader/{mc_version}");
            let entries: Vec<FabricLoaderEntry> = client
                .get(&url)
                .send()
                .await
                .map_err(|e| format!("Fabric meta 请求失败：{e}"))?
                .json()
                .await
                .map_err(|e| format!("Fabric meta 解析失败：{e}"))?;
            Ok(entries
                .into_iter()
                .map(|e| LoaderVersion {
                    version: e.loader.version,
                    mc_version: e.game_version,
                    stable: e.loader.stable,
                })
                .collect())
        }
        "quilt" => {
            let url = format!("https://meta.quiltmc.org/v3/versions/loader/{mc_version}");
            let entries: Vec<FabricLoaderEntry> = client
                .get(&url)
                .send()
                .await
                .map_err(|e| format!("Quilt meta 请求失败：{e}"))?
                .json()
                .await
                .map_err(|e| format!("Quilt meta 解析失败：{e}"))?;
            Ok(entries
                .into_iter()
                .map(|e| LoaderVersion {
                    version: e.loader.version,
                    mc_version: e.game_version,
                    stable: e.loader.stable,
                })
                .collect())
        }
        "forge" => {
            let xml = client
                .get(FORGE_META)
                .send()
                .await
                .map_err(|e| format!("Forge meta 请求失败：{e}"))?
                .text()
                .await
                .map_err(|e| format!("Forge meta 读取失败：{e}"))?;
            // Forge 版本号格式：`<mc_version>-<forge_version>`，按 MC 版本前缀过滤。
            let prefix = format!("{mc_version}-");
            let versions = maven_versions(&xml)
                .into_iter()
                .filter(|v| v.starts_with(&prefix))
                .map(|v| LoaderVersion {
                    version: v.trim_start_matches(&prefix).to_string(),
                    mc_version: mc_version.clone(),
                    stable: !is_prerelease(&v),
                })
                .collect();
            Ok(versions)
        }
        "neoforge" => {
            // 1.20.1 的 NeoForge 仍发布在 net.neoforged:forge 下，
            // 其它版本在 net.neoforged:neoforge，版本号编码了 MC 版本（21.1.x）。
            let (url, prefix) = if mc_version == "1.20.1" {
                (
                    "https://neoforged.forgecdn.net/releases/net/neoforged/forge/maven-metadata.xml",
                    "1.20.1-".to_string(),
                )
            } else {
                let short = mc_version.trim_start_matches("1.");
                (NEOFORGE_META, format!("{short}."))
            };
            let xml = client
                .get(url)
                .send()
                .await
                .map_err(|e| format!("NeoForge meta 请求失败：{e}"))?
                .text()
                .await
                .map_err(|e| format!("NeoForge meta 读取失败：{e}"))?;
            let mut versions: Vec<LoaderVersion> = maven_versions(&xml)
                .into_iter()
                .filter(|v| v.starts_with(&prefix))
                .filter(|v| !is_prerelease(v))
                .map(|v| LoaderVersion {
                    version: v.trim_start_matches(&prefix).to_string(),
                    mc_version: mc_version.clone(),
                    stable: true,
                })
                .collect();
            versions.sort_by(|a, b| b.version.cmp(&a.version));
            Ok(versions)
        }
        "liteloader" => {
            let json: serde_json::Value = client
                .get(LITELOADER_JSON)
                .send()
                .await
                .map_err(|e| format!("LiteLoader 请求失败：{e}"))?
                .json()
                .await
                .map_err(|e| format!("LiteLoader 解析失败：{e}"))?;
            let versions = json["versions"].as_object().ok_or("LiteLoader 数据缺失")?;

            // 优先精确匹配 MC 版本，其次按 `1.12` 前缀匹配 `1.12.2`。
            let key = versions
                .keys()
                .find(|k| **k == mc_version)
                .or_else(|| {
                    versions
                        .keys()
                        .find(|k| k.starts_with(&format!("{mc_version}.")))
                })
                .cloned();

            let Some(key) = key else {
                return Ok(Vec::new());
            };

            // 取该 MC 版本下 LiteLoader 快照条目的版本号。
            let snap = versions[&key]["snapshots"]["com.mumfrey:liteloader"].as_object();
            let version = snap
                .and_then(|s| s.values().next())
                .and_then(|v| v["version"].as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| key.clone());

            Ok(vec![LoaderVersion {
                version,
                mc_version: key,
                stable: true,
            }])
        }
        "optifine" => {
            let url = format!("https://bmclapi2.bangbang93.com/optifine/{mc_version}");
            let entries: Vec<OptiFineEntry> = client
                .get(&url)
                .send()
                .await
                .map_err(|e| format!("OptiFine 版本请求失败：{e}"))?
                .error_for_status()
                .map_err(|e| format!("OptiFine 版本请求失败：{e}"))?
                .json()
                .await
                .map_err(|e| format!("OptiFine 版本解析失败：{e}"))?;
            let mut versions: Vec<LoaderVersion> = entries
                .into_iter()
                .filter(|e| !e.kind.is_empty() && !e.patch.is_empty())
                .map(|e| LoaderVersion {
                    version: format!("{}_{}", e.kind, e.patch),
                    mc_version: if e.mcversion.is_empty() {
                        mc_version.clone()
                    } else {
                        e.mcversion
                    },
                    stable: !e.filename.starts_with("preview_"),
                })
                .collect();
            versions.sort_by(|a, b| {
                b.stable
                    .cmp(&a.stable)
                    .then_with(|| b.version.cmp(&a.version))
            });
            Ok(versions)
        }
        other => Err(format!("加载器 {other} 的版本查询暂未接入")),
    }
}

/// 安装加载器实例（默认实例 ID / 显示名）。
#[tauri::command]
pub async fn install_loader(
    app: tauri::AppHandle,
    loader: String,
    mc_version: String,
    loader_version: String,
    instance_name: Option<String>,
) -> Result<LocalVersion, String> {
    let name = match instance_name {
        Some(raw) => Some(crate::versions::claim_instance_name(&raw)?),
        None => None,
    };
    install_loader_named(
        &loader,
        &mc_version,
        &loader_version,
        name.as_deref(),
        name.as_deref(),
        Some(&app),
    )
    .await
}

/// 安装实现本体（脱离 AppHandle，仅测试使用）。
#[allow(dead_code)]
pub async fn install_loader_inner(
    loader: &str,
    mc_version: &str,
    loader_version: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    install_loader_named(loader, mc_version, loader_version, None, None, app).await
}

/// 把加载器安装到指定实例 ID 与显示名。
///
/// 整合包安装需要自己创建实例（名字来自整合包），不能沿用默认的
/// `MC-加载器-版本` 命名，因此单独暴露这一层。传 None 时行为与旧版一致。
pub async fn install_loader_named(
    loader: &str,
    mc_version: &str,
    loader_version: &str,
    instance_id: Option<&str>,
    display_name: Option<&str>,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    let _install_guard = INSTALL_LOCK.lock().await;
    reset_loader_progress();
    let loader_key = loader.to_lowercase();
    if matches!(loader_key.as_str(), "forge" | "neoforge") {
        return install_forge_family(
            &loader_key,
            mc_version,
            loader_version,
            instance_id,
            display_name,
            app,
        )
        .await;
    }
    if loader_key == "liteloader" {
        return install_liteloader(mc_version, loader_version, instance_id, display_name, app)
            .await;
    }
    if loader_key == "optifine" {
        return install_optifine(mc_version, loader_version, instance_id, display_name, app).await;
    }

    let profile_url = match loader_key.as_str() {
        "fabric" => format!(
            "https://meta.fabricmc.net/v2/versions/loader/{mc_version}/{loader_version}/profile/json"
        ),
        "quilt" => format!(
            "https://meta.quiltmc.org/v3/versions/loader/{mc_version}/{loader_version}/profile/json"
        ),
        _ => return Err(format!("暂不支持加载器：{loader}")),
    };

    // 1. 确保原版元数据 + 客户端 jar 存在；随后安装加载器并一次性补齐依赖。
    let vanilla = crate::versions::ensure_vanilla_base(mc_version, app).await?;
    let vanilla_dir = versions::instance_dir(&vanilla.local.id);
    let vanilla_jar = vanilla_dir.join(&vanilla.jar);
    if !vanilla_jar.exists() {
        return Err(format!("原版 {mc_version} 客户端 jar 缺失，请重新下载"));
    }

    // 2. 拉加载器 profile JSON。
    emit_loader(
        app,
        "正在读取加载器元数据",
        &format!("{loader} {loader_version}"),
    );
    let client = reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.1")
        .build()
        .map_err(|e| e.to_string())?;
    let profile_text = client
        .get(&profile_url)
        .send()
        .await
        .map_err(|e| format!("加载器 profile 请求失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("加载器 profile 请求失败：{e}"))?
        .text()
        .await
        .map_err(|e| format!("加载器 profile 读取失败：{e}"))?;
    let profile: serde_json::Value =
        serde_json::from_str(&profile_text).map_err(|e| format!("加载器 profile 解析失败：{e}"))?;
    let main_class = profile["mainClass"].as_str().unwrap_or("").to_string();
    if main_class.is_empty() {
        return Err("加载器 profile 缺少 mainClass".into());
    }

    // 3. 登记实例并写入 profile 作为版本元数据。
    let instance_id = instance_id
        .map(custom_instance_id)
        .unwrap_or_else(|| format!("{mc_version}-{loader_key}-{loader_version}"));
    let display_name = display_name
        .map(|name| name.to_string())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| format!("{mc_version} {loader} {loader_version}"));
    let dir = versions::instance_dir(&instance_id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(dir.join("version.json"), &profile_text).map_err(|e| e.to_string())?;

    let jar_name = format!("{instance_id}.jar");
    fs::copy(&vanilla_jar, dir.join(&jar_name)).map_err(|e| format!("复制原版客户端失败：{e}"))?;

    let meta = InstanceMeta {
        local: LocalVersion {
            id: instance_id.clone(),
            name: display_name.clone(),
            version_type: "release".into(),
            mc_version: mc_version.to_string(),
            loader: loader.to_string(),
            loader_version: loader_version.to_string(),
            java: String::new(),
            installed_at: crate::versions::chrono_like_now_reexport(),
            ..Default::default()
        },
        version_url: profile_url,
        jar: jar_name,
        main_class,
        shared: !crate::config::load().version_isolation,
        ..Default::default()
    };
    versions::save_instance(&meta)?;
    // HMCL 的安装向导会在安装阶段把 libraries / assets 一起下载完，
    // 而不是拖到第一次启动。这里保持同样的行为：安装成功即可直接启动。
    finish_loader_provision(&meta.local.id, app).await?;
    emit_loader(app, "加载器安装完成", &display_name);

    Ok(meta.local)
}

/// 用户手动命名的实例：已是合法名字时原样使用，否则回落到安全化处理。
fn custom_instance_id(raw: &str) -> String {
    match crate::versions::validate_instance_name(raw) {
        Ok(name) => name,
        Err(_) => safe_instance_id(raw, "loader"),
    }
}

/// 生成可安全用作实例目录名的字符串。
pub(crate) fn safe_instance_id(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_alphanumeric() || matches!(ch, '-' | '_') {
            out.push(ch);
        } else if (ch.is_whitespace()
            || matches!(
                ch,
                '.' | '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
            ))
            && !out.ends_with('-')
        {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    let mut result = if out.is_empty() {
        fallback.to_string()
    } else {
        out
    };
    if result.chars().count() > 88 {
        result = result.chars().take(88).collect::<String>();
        result = result.trim_matches('-').to_string();
    }
    if result.is_empty() {
        fallback.to_string()
    } else {
        result
    }
}

/// 安装独立 OptiFine 实例。
///
/// OptiFine 安装器自带 `optifine.Patcher`：用原版客户端 jar 做输入，
/// 输出一个包含补丁类与 OptiFine 类的库 jar。启动时走 launchwrapper +
/// `--tweakClass optifine.OptiFineTweaker`，与官方安装器的结果一致。
pub(crate) async fn install_optifine(
    mc_version: &str,
    optifine_version: &str,
    instance_id: Option<&str>,
    display_name: Option<&str>,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    let staging = crate::paths::root_dir()
        .join("cache")
        .join(format!("optifine-install-{}", unique_suffix()));
    let result = install_optifine_into_staging(
        mc_version,
        optifine_version,
        instance_id,
        display_name,
        app,
        &staging,
    )
    .await;
    let _ = fs::remove_dir_all(&staging);
    result
}

/// BMCLAPI 的 OptiFine 下载对短时间并发很敏感，统一单线程并在 429 时退避。
async fn download_optifine_installer(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
) -> Result<(), String> {
    let mut last = String::new();
    for attempt in 1..=5u64 {
        match crate::download::fetch_to_file(client, url, dest, "", 0, 1).await {
            Ok(()) => return Ok(()),
            Err(e) if e.contains("429") || e.to_lowercase().contains("too many") => {
                last = e;
                if attempt < 5 {
                    tokio::time::sleep(Duration::from_secs(8 * attempt)).await;
                }
            }
            Err(e) => return Err(format!("OptiFine 安装器下载失败：{e}")),
        }
    }
    Err(format!(
        "OptiFine 安装器下载失败（BMCLAPI 限流，已重试 5 次）：{last}"
    ))
}

struct OptifinePatch {
    patched_path: PathBuf,
    installer_path: PathBuf,
    lib_version: String,
    vanilla_id: String,
    vanilla_jar: PathBuf,
    installer_url: String,
}

/// 下载 OptiFine 安装器并运行 `optifine.Patcher`，产出可供 Forge 当模组、
/// 或供原版 launchwrapper 使用的补丁 jar。
async fn prepare_optifine_patch(
    mc_version: &str,
    optifine_version: &str,
    app: Option<&tauri::AppHandle>,
    staging: &Path,
) -> Result<OptifinePatch, String> {
    let (kind, patch) = optifine_parts(optifine_version)
        .ok_or_else(|| format!("OptiFine 版本格式不正确：{optifine_version}"))?;
    let required = crate::java::required_major(mc_version).unwrap_or(17);
    emit_loader(app, "正在准备 Java", &format!("Java {required}"));
    let java = ensure_java(required).await?;

    emit_loader(
        app,
        "正在准备原版客户端",
        &format!("Minecraft {mc_version}"),
    );
    let vanilla = crate::versions::ensure_vanilla_base(mc_version, app).await?;
    let vanilla_dir = versions::instance_dir(&vanilla.local.id);
    let vanilla_jar = vanilla_dir.join(format!("{}.jar", vanilla.local.id));
    if !vanilla_jar.is_file() {
        return Err(format!("原版 {mc_version} 客户端 jar 缺失，请重新下载"));
    }

    fs::create_dir_all(staging).map_err(|e| format!("创建安装临时目录失败：{e}"))?;
    let installer_url =
        format!("https://bmclapi2.bangbang93.com/optifine/{mc_version}/{kind}/{patch}");
    let installer_path = staging.join("installer.jar");
    emit_loader(
        app,
        "正在下载 OptiFine 安装器",
        &format!("OptiFine {optifine_version}"),
    );
    let client = crate::content::content_client()?;
    download_optifine_installer(&client, &installer_url, &installer_path).await?;

    // 安装器输出的是“补丁库”，不是完整客户端；启动时由 launchwrapper 加载。
    let lib_version = format!("{mc_version}_{optifine_version}");
    let lib_rel = format!("optifine/OptiFine/{lib_version}/OptiFine-{lib_version}.jar");
    let lib_root = crate::paths::libraries_dir();
    let patched_path = lib_root.join(&lib_rel);
    if let Some(parent) = patched_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 OptiFine 库目录失败：{e}"))?;
    }
    let _ = fs::remove_file(&patched_path);

    emit_loader(
        app,
        "正在应用 OptiFine 补丁",
        &format!("Minecraft {mc_version}"),
    );
    let log_path = staging.join("patcher.log");
    let log_file = fs::File::create(&log_path).map_err(|e| format!("创建补丁日志失败：{e}"))?;
    let mut child = Command::new(&java)
        .arg("-cp")
        .arg(&installer_path)
        .arg("optifine.Patcher")
        .arg(&vanilla_jar)
        .arg(&installer_path)
        .arg(&patched_path)
        .current_dir(staging)
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            log_file
                .try_clone()
                .map_err(|e| format!("创建补丁日志失败：{e}"))?,
        ))
        .stderr(Stdio::from(log_file))
        .spawn()
        .map_err(|e| format!("启动 OptiFine 补丁器失败：{e}"))?;
    let deadline = Instant::now() + Duration::from_secs(10 * 60);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("OptiFine 补丁器超时（10 分钟），请检查 Java 与网络".into());
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e) => return Err(format!("等待 OptiFine 补丁器失败：{e}")),
        }
    };
    if !status.success() || !patched_path.is_file() {
        let _ = fs::remove_file(&patched_path);
        return Err(format!(
            "OptiFine 补丁器执行失败：\n{}",
            read_tail(&log_path, 1800)
        ));
    }
    Ok(OptifinePatch {
        patched_path,
        installer_path,
        lib_version,
        vanilla_id: vanilla.local.id,
        vanilla_jar,
        installer_url,
    })
}

/// 把 OptiFine 补丁 jar 作为普通模组装进 Forge 实例的 mods 目录。
///
/// Forge 版 OptiFine 的补丁 jar 本身带 `META-INF/mods.toml` 和
/// `OptiFineForgeTweaker`，放进 mods 后由 Forge 加载，不能再叠加
/// launchwrapper tweaker，否则会和 Forge 的启动链冲突。
pub(crate) async fn install_optifine_mod(
    mc_version: &str,
    optifine_version: &str,
    instance_id: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<(), String> {
    let staging = crate::paths::root_dir()
        .join("cache")
        .join(format!("optifine-mod-{}", unique_suffix()));
    let result = async {
        let patch = prepare_optifine_patch(mc_version, optifine_version, app, &staging).await?;
        let mods = versions::instance_dir(instance_id).join("mods");
        fs::create_dir_all(&mods).map_err(|e| format!("创建模组目录失败：{e}"))?;
        // 只清掉同名前缀的旧 OptiFine，避免升级后两个版本同时被 Forge 加载。
        if let Ok(entries) = fs::read_dir(&mods) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.to_ascii_lowercase().starts_with("optifine-")
                    && name.to_ascii_lowercase().ends_with(".jar")
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let dest = mods.join(format!("OptiFine-{}.jar", patch.lib_version));
        fs::copy(&patch.patched_path, &dest)
            .map_err(|e| format!("复制 OptiFine 到 mods 失败：{e}"))?;
        emit_loader(
            app,
            "OptiFine 模组已加入整合包",
            &format!("OptiFine {optifine_version}"),
        );
        Ok(())
    }
    .await;
    let _ = fs::remove_dir_all(&staging);
    result
}

async fn install_optifine_into_staging(
    mc_version: &str,
    optifine_version: &str,
    instance_id: Option<&str>,
    display_name: Option<&str>,
    app: Option<&tauri::AppHandle>,
    staging: &Path,
) -> Result<LocalVersion, String> {
    let OptifinePatch {
        patched_path,
        installer_path,
        lib_version,
        vanilla_id,
        vanilla_jar,
        installer_url,
    } = prepare_optifine_patch(mc_version, optifine_version, app, staging).await?;
    let lib_rel = format!("optifine/OptiFine/{lib_version}/OptiFine-{lib_version}.jar");
    let lib_root = crate::paths::libraries_dir();

    let mut libraries = vec![optifine_local_library(
        &format!("optifine:OptiFine:{lib_version}"),
        &lib_rel,
        &patched_path,
    )?];

    emit_loader(app, "正在提取 launchwrapper", "OptiFine");
    match extract_optifine_launchwrapper(&installer_path, &lib_root)? {
        Some((name, rel, path)) => {
            libraries.push(optifine_local_library(&name, &rel, &path)?);
        }
        None => {
            libraries.push(serde_json::json!({
                "name": "net.minecraft:launchwrapper:1.12",
                "downloads": {
                    "artifact": {
                        "path": "net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar",
                        "url": "https://libraries.minecraft.net/net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar",
                        "sha1": "",
                        "size": 0
                    }
                }
            }));
        }
    }

    let instance_id = instance_id
        .map(|id| safe_instance_id(id, "optifine"))
        .unwrap_or_else(|| {
            format!(
                "{}-optifine-{}",
                mc_version,
                safe_instance_id(optifine_version, "optifine")
            )
        });
    let display_name = display_name
        .map(|name| name.to_string())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| format!("{mc_version} OptiFine {optifine_version}"));
    let dir = versions::instance_dir(&instance_id);
    fs::create_dir_all(&dir).map_err(|e| format!("创建实例目录失败：{e}"))?;

    let profile = serde_json::json!({
        "id": instance_id,
        "inheritsFrom": mc_version,
        "type": "release",
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "libraries": libraries,
        "arguments": {
            "game": ["--tweakClass", "optifine.OptiFineTweaker"],
            "jvm": []
        }
    });
    fs::write(
        dir.join("version.json"),
        serde_json::to_vec_pretty(&profile)
            .map_err(|e| format!("生成 OptiFine 版本 JSON 失败：{e}"))?,
    )
    .map_err(|e| format!("写入 OptiFine 版本 JSON 失败：{e}"))?;

    let jar_name = format!("{vanilla_id}.jar");
    fs::copy(&vanilla_jar, dir.join(&jar_name)).map_err(|e| format!("复制原版客户端失败：{e}"))?;

    let meta = InstanceMeta {
        local: LocalVersion {
            id: instance_id.clone(),
            name: display_name.clone(),
            version_type: "release".into(),
            mc_version: mc_version.to_string(),
            loader: "OptiFine".into(),
            loader_version: optifine_version.to_string(),
            java: String::new(),
            installed_at: crate::versions::chrono_like_now_reexport(),
            ..Default::default()
        },
        version_url: installer_url,
        jar: jar_name,
        main_class: "net.minecraft.launchwrapper.Launch".into(),
        shared: !crate::config::load().version_isolation,
        ..Default::default()
    };
    versions::save_instance(&meta)?;
    finish_loader_provision(&meta.local.id, app).await?;
    emit_loader(app, "OptiFine 安装完成", &display_name);
    Ok(meta.local)
}

/// 生成本地库在版本 JSON 中的条目；没有 URL，供给时按磁盘文件直接进 classpath。
fn optifine_local_library(name: &str, rel: &str, path: &Path) -> Result<serde_json::Value, String> {
    let sha1 = crate::download::file_sha1(path)
        .ok_or_else(|| format!("计算 OptiFine 库校验失败：{}", path.display()))?;
    let size = fs::metadata(path)
        .map_err(|e| format!("读取 OptiFine 库大小失败：{e}"))?
        .len();
    Ok(serde_json::json!({
        "name": name,
        "downloads": {
            "artifact": {
                "path": rel,
                "url": "",
                "sha1": sha1,
                "size": size
            }
        }
    }))
}

/// 从 OptiFine 安装器中取出它自带的 launchwrapper。
///
/// 1.20.1 是 `launchwrapper-of-2.3.jar`；旧版本可能是 `launchwrapper-2.0.jar`。
fn extract_optifine_launchwrapper(
    installer_path: &Path,
    lib_root: &Path,
) -> Result<Option<(String, String, PathBuf)>, String> {
    let file =
        fs::File::open(installer_path).map_err(|e| format!("读取 OptiFine 安装器失败：{e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("解析 OptiFine 安装器失败：{e}"))?;
    let names: Vec<String> = (0..archive.len())
        .filter_map(|i| {
            archive
                .by_index(i)
                .ok()
                .and_then(|f| f.name().ok().map(|name| name.to_string()))
        })
        .collect();

    let mut wrapper_version = String::new();
    if let Ok(mut entry) = archive.by_name("launchwrapper-of.txt") {
        use std::io::Read;
        let mut text = String::new();
        let _ = entry.read_to_string(&mut text);
        wrapper_version = text.trim().to_string();
    }

    let preferred = if wrapper_version.is_empty() {
        None
    } else {
        Some(format!("launchwrapper-of-{wrapper_version}.jar"))
    };
    let (entry_name, name, rel) =
        if let Some(name) = preferred.filter(|n| names.iter().any(|x| x == n)) {
            let version = name
                .trim_start_matches("launchwrapper-of-")
                .trim_end_matches(".jar")
                .to_string();
            (
                name.clone(),
                format!("optifine:launchwrapper-of:{version}"),
                format!("optifine/launchwrapper-of/{version}/launchwrapper-of-{version}.jar"),
            )
        } else if let Some(name) = names
            .iter()
            .find(|n| n.starts_with("launchwrapper-of-") && n.ends_with(".jar"))
        {
            let version = name
                .trim_start_matches("launchwrapper-of-")
                .trim_end_matches(".jar")
                .to_string();
            (
                name.clone(),
                format!("optifine:launchwrapper-of:{version}"),
                format!("optifine/launchwrapper-of/{version}/launchwrapper-of-{version}.jar"),
            )
        } else if names.iter().any(|n| n == "launchwrapper-2.0.jar") {
            (
                "launchwrapper-2.0.jar".to_string(),
                "optifine:launchwrapper:2.0".to_string(),
                "optifine/launchwrapper/2.0/launchwrapper-2.0.jar".to_string(),
            )
        } else {
            return Ok(None);
        };

    let dest = lib_root.join(&rel);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 launchwrapper 目录失败：{e}"))?;
    }
    let mut entry = archive
        .by_name(&entry_name)
        .map_err(|e| format!("读取 {entry_name} 失败：{e}"))?;
    let mut out = fs::File::create(&dest).map_err(|e| format!("写入 launchwrapper 失败：{e}"))?;
    std::io::copy(&mut entry, &mut out).map_err(|e| format!("解压 launchwrapper 失败：{e}"))?;
    Ok(Some((name, rel, dest)))
}

/// 从 Forge / NeoForge installer 的 zip 中读取 JSON 条目。
fn read_installer_json(
    archive: &mut zip::ZipArchive<fs::File>,
    name: &str,
) -> Result<Option<serde_json::Value>, String> {
    use std::io::Read;
    let mut entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(format!("读取安装器 {name} 失败：{e}")),
    };
    let mut text = String::new();
    entry
        .read_to_string(&mut text)
        .map_err(|e| format!("读取安装器 {name} 失败：{e}"))?;
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| format!("解析安装器 {name} 失败：{e}"))
}

/// 把 installer 内置的 `maven/` 库直接解压到安装临时目录。
///
/// Forge installer 自带 Forge universal / fmlcore 等文件；HMCL 也会先复制
/// 这些内置库，避免再走网络。这里保持同样行为。
fn extract_embedded_maven(
    archive: &mut zip::ZipArchive<fs::File>,
    lib_root: &Path,
) -> Result<usize, String> {
    let names: Vec<String> = (0..archive.len())
        .filter_map(|i| {
            archive
                .by_index(i)
                .ok()
                .and_then(|f| f.name().ok().map(|name| name.to_string()))
        })
        .collect();
    let mut count = 0;
    for name in names {
        let Some(rel) = name.strip_prefix("maven/") else {
            continue;
        };
        if rel.is_empty() || rel.ends_with('/') {
            continue;
        }
        let mut rel_path = PathBuf::new();
        let mut unsafe_path = false;
        for part in rel.split('/') {
            if part.is_empty() || part == "." || part == ".." {
                unsafe_path = true;
                break;
            }
            rel_path.push(part);
        }
        if unsafe_path {
            continue;
        }
        let dest = lib_root.join(rel_path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建内置库目录失败：{e}"))?;
        }
        let mut entry = match archive.by_name(&name) {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let mut out =
            fs::File::create(&dest).map_err(|e| format!("解压内置库 {name} 失败：{e}"))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| format!("解压内置库 {name} 失败：{e}"))?;
        count += 1;
    }
    Ok(count)
}

/// 读取 installer 声明的全部 libraries，并解压内置 maven 库。
///
/// 只处理 processor 格式（`spec`）的现代安装器；旧版 Forge 安装器没有
/// `install_profile.libraries`，仍交给 installer 自己处理。
fn forge_installer_libraries(
    installer: &Path,
    lib_root: &Path,
) -> Result<(Vec<crate::provision::Library>, usize), String> {
    let file = fs::File::open(installer).map_err(|e| format!("打开安装器失败：{e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("解析加载器安装器失败：{e}"))?;
    let Some(profile) = read_installer_json(&mut archive, "install_profile.json")? else {
        return Ok((Vec::new(), 0));
    };
    if profile.get("spec").is_none() {
        return Ok((Vec::new(), 0));
    }
    let embedded = extract_embedded_maven(&mut archive, lib_root)?;
    let version_name = profile
        .get("json")
        .and_then(|v| v.as_str())
        .unwrap_or("version.json")
        .trim_start_matches('/');
    let version = read_installer_json(&mut archive, version_name)?;

    let mut libs = Vec::new();
    for source in [Some(&profile), version.as_ref()] {
        if let Some(value) = source.and_then(|v| v.get("libraries")) {
            let parsed: Vec<crate::provision::Library> =
                serde_json::from_value(value.clone()).unwrap_or_default();
            libs.extend(parsed);
        }
    }
    Ok((libs, embedded))
}

/// Forge / NeoForge 的安装器链路。
///
/// HMCL 的做法是自己解析 installer，先用启动器下载器并发拉齐 libraries，
/// 再顺序执行 installer 的 processors。这里保留官方 installer 负责处理器链，
/// 但在启动 installer 前按同样的思路预取全部 libraries，避免 installer
/// 自己串行下载 Maven 库；内置的 maven 文件也会先解压，省掉重复下载。
async fn install_forge_family(
    loader: &str,
    mc_version: &str,
    loader_version: &str,
    instance_id: Option<&str>,
    display_name: Option<&str>,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    let staging = crate::paths::root_dir()
        .join("cache")
        .join(format!("{loader}-install-{}", unique_suffix()));
    let result = install_forge_into_staging(
        loader,
        mc_version,
        loader_version,
        instance_id,
        display_name,
        app,
        &staging,
    )
    .await;
    if std::env::var_os("MCW_KEEP_STAGING").is_none() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

async fn install_forge_into_staging(
    loader: &str,
    mc_version: &str,
    loader_version: &str,
    instance_id: Option<&str>,
    display_name: Option<&str>,
    app: Option<&tauri::AppHandle>,
    staging: &Path,
) -> Result<LocalVersion, String> {
    let debug_install = std::env::var_os("MCW_DEBUG_INSTALL").is_some();
    let started = Instant::now();
    let required = crate::java::required_major(mc_version).unwrap_or(17);
    emit_loader(app, "正在准备 Java", &format!("Java {required}"));
    let java = ensure_java(required).await?;

    // 安装器需要一个包含原版版本 JSON / jar 的 `.minecraft` 根目录。
    // 只下载最小原版文件，不在这里下载资源与依赖库。
    emit_loader(
        app,
        "正在准备原版客户端",
        &format!("Minecraft {mc_version}"),
    );
    let vanilla = crate::versions::ensure_vanilla_base(mc_version, app).await?;
    let vanilla_dir = versions::instance_dir(&vanilla.local.id);
    let vanilla_jar = vanilla_dir.join(format!("{}.jar", vanilla.local.id));
    let vanilla_json = vanilla_dir.join("version.json");
    if !vanilla_jar.exists() || !vanilla_json.exists() {
        return Err(format!("原版 {mc_version} 文件不完整，请重新下载"));
    }
    let stage_version = staging.join("versions").join(mc_version);
    fs::create_dir_all(&stage_version).map_err(|e| format!("创建安装临时目录失败：{e}"))?;
    fs::copy(
        &vanilla_json,
        stage_version.join(format!("{mc_version}.json")),
    )
    .map_err(|e| format!("复制原版版本 JSON 失败：{e}"))?;
    fs::copy(
        &vanilla_jar,
        stage_version.join(format!("{mc_version}.jar")),
    )
    .map_err(|e| format!("复制原版客户端失败：{e}"))?;
    fs::write(
        staging.join("launcher_profiles.json"),
        br#"{"profiles":{},"settings":{},"version":3}"#,
    )
    .map_err(|e| format!("写入 launcher_profiles.json 失败：{e}"))?;
    if debug_install {
        eprintln!(
            "[forge-install] 准备原版完成 {:.2}s",
            started.elapsed().as_secs_f64()
        );
    }

    // 下载官方 installer。
    let installer_url = forge_installer_url(loader, mc_version, loader_version);
    let installer_path = staging.join("installer.jar");
    emit_loader(
        app,
        "正在下载加载器安装器",
        installer_url.rsplit('/').next().unwrap_or("installer.jar"),
    );
    let client = crate::download::http_client()?;
    // 安装器本身也走镜像：BMCLAPI 的 /maven/ 同时镜像了 Forge 与 NeoForge
    // 的 Maven，国内网络下比直连 maven.minecraftforge.net 稳定。
    let installer_urls = crate::mirror::resource_urls(&installer_url);
    crate::download::fetch_to_file_any(
        &client,
        &installer_urls,
        &installer_path,
        "",
        0,
        crate::config::load().file_threads(),
    )
    .await
    .map_err(|e| format!("{loader} 安装器下载失败：{e}"))?;
    if debug_install {
        eprintln!(
            "[forge-install] 安装器下载完成 {:.2}s",
            started.elapsed().as_secs_f64()
        );
    }

    // 先把 installer 需要的 libraries 全部并发下载好，再运行 installer。
    // installer 发现 staging/libraries 里已有通过校验的文件，就不会再逐个
    // 串行下载；这正是 HMCL 安装 Forge 明显更快的关键。
    let lib_root = staging.join("libraries");
    fs::create_dir_all(&lib_root).map_err(|e| format!("创建安装器依赖目录失败：{e}"))?;
    let (installer_libs, embedded) = forge_installer_libraries(&installer_path, &lib_root)?;
    if !installer_libs.is_empty() {
        emit_loader(
            app,
            "正在并行下载加载器依赖",
            &format!("{} 个库（内置 {embedded} 个）", installer_libs.len()),
        );
        let count = crate::provision::prefetch_libraries(
            &lib_root,
            &installer_libs,
            app,
            "正在下载加载器依赖库",
        )
        .await?;
        emit_loader(app, "加载器依赖已就绪", &format!("已检查 {count} 个库"));
        if debug_install {
            eprintln!(
                "[forge-install] 依赖预取完成 {:.2}s（{count} 个）",
                started.elapsed().as_secs_f64()
            );
        }
    }

    // 运行 `--installClient`，输出写入日志，超时 15 分钟。
    emit_loader(
        app,
        "正在运行加载器安装器",
        &format!("{loader} {loader_version}"),
    );
    let log_path = staging.join("installer.log");
    let log_file = fs::File::create(&log_path).map_err(|e| format!("创建安装日志失败：{e}"))?;
    let mut child = Command::new(&java)
        .arg("-jar")
        .arg(&installer_path)
        .arg("--installClient")
        .arg(staging)
        .current_dir(staging)
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            log_file
                .try_clone()
                .map_err(|e| format!("创建安装日志失败：{e}"))?,
        ))
        .stderr(Stdio::from(log_file))
        .spawn()
        .map_err(|e| format!("启动 {loader} 安装器失败：{e}"))?;
    let deadline = Instant::now() + Duration::from_secs(15 * 60);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{loader} 安装器超时（15 分钟），请检查网络"));
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e) => return Err(format!("等待 {loader} 安装器失败：{e}")),
        }
    };
    if !status.success() {
        let tail = read_tail(&log_path, 1800);
        return Err(format!("{loader} 安装器执行失败：\n{tail}"));
    }
    if debug_install {
        eprintln!(
            "[forge-install] 官方安装器执行完成 {:.2}s",
            started.elapsed().as_secs_f64()
        );
    }

    // 找到安装器生成的版本目录（跳过原版目录）。
    let generated = find_generated_version(staging, mc_version).ok_or_else(|| {
        format!(
            "{loader} 安装器没有生成版本文件，日志：\n{}",
            read_tail(&log_path, 1200)
        )
    })?;
    let generated_json = generated.join(format!(
        "{}.json",
        generated
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let profile_text = fs::read_to_string(&generated_json)
        .map_err(|e| format!("读取 {loader} 版本 profile 失败：{e}"))?;
    let profile: serde_json::Value = serde_json::from_str(&profile_text)
        .map_err(|e| format!("解析 {loader} 版本 profile 失败：{e}"))?;
    let main_class = profile["mainClass"].as_str().unwrap_or("").to_string();
    if main_class.is_empty() {
        return Err(format!("{loader} 版本 profile 缺少 mainClass"));
    }

    // 合并安装器下载的 libraries（profile 里引用的 Forge 补丁库都在这里）。
    copy_dir_merge(
        &staging.join("libraries"),
        &crate::paths::root_dir().join("libraries"),
    )?;

    // 登记自定义实例：profile 存为 version.json，客户端 jar 复用原版。
    let instance_id = instance_id
        .map(|id| safe_instance_id(id, "modpack"))
        .unwrap_or_else(|| format!("{mc_version}-{loader}-{loader_version}"));
    let display_name = display_name
        .map(|name| name.to_string())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| format!("{mc_version} {loader} {loader_version}"));
    let dir = versions::instance_dir(&instance_id);
    fs::create_dir_all(&dir).map_err(|e| format!("创建实例目录失败：{e}"))?;
    fs::write(dir.join("version.json"), profile_text).map_err(|e| e.to_string())?;
    // Forge / NeoForge 的 profile 用 ${version_name}.jar 作为 ignoreList 里的
    // 客户端 jar 名。实例 jar 必须和安装器生成的版本目录同名，否则原版 jar
    // 不会被忽略，Forge 启动时会因类冲突在初始化阶段直接退出。
    let generated_name = generated
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("{mc_version}-{loader}-{loader_version}"));
    let jar_name = format!("{generated_name}.jar");
    fs::copy(&vanilla_jar, dir.join(&jar_name)).map_err(|e| format!("复制原版客户端失败：{e}"))?;

    let meta = InstanceMeta {
        local: LocalVersion {
            id: instance_id.clone(),
            name: display_name.clone(),
            version_type: "release".into(),
            mc_version: mc_version.to_string(),
            loader: if loader == "neoforge" {
                "NeoForge"
            } else {
                "Forge"
            }
            .into(),
            loader_version: loader_version.to_string(),
            java: String::new(),
            installed_at: crate::versions::chrono_like_now_reexport(),
            ..Default::default()
        },
        version_url: installer_url,
        jar: jar_name,
        main_class,
        shared: !crate::config::load().version_isolation,
        ..Default::default()
    };
    versions::save_instance(&meta)?;
    // HMCL 的安装向导会在安装阶段把 libraries / assets 一起下载完，
    // 而不是拖到第一次启动。这里保持同样的行为：安装成功即可直接启动。
    finish_loader_provision(&meta.local.id, app).await?;
    if debug_install {
        eprintln!(
            "[forge-install] 依赖供给完成 {:.2}s",
            started.elapsed().as_secs_f64()
        );
    }
    emit_loader(app, "加载器安装完成", &display_name);

    Ok(meta.local)
}

/// 加载器实例安装后的完整依赖供给。
///
/// 原版 jar、加载器 profile、libraries 和 assets 都是实例可启动的必要条件；
/// 安装阶段全部补齐后写 `.provisioned`，首次启动不再出现“边启动边下载”。
async fn finish_loader_provision(
    version_id: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<(), String> {
    emit_loader(app, "正在下载依赖库与资源", version_id);
    let uuid = crate::accounts::offline_uuid("Player");
    crate::provision::provision(version_id, "Player", &uuid, app).await?;
    let marker = versions::instance_dir(version_id).join(".provisioned");
    fs::write(&marker, b"ok").map_err(|e| format!("写入安装完成标记失败：{e}"))?;
    Ok(())
}

/// LiteLoader：官方 meta 只提供 profile 片段，没有 Forge 那样的安装器。
/// 这里按 HMCL 的做法组装 launchwrapper profile，并直接下载 liteloader jar。
async fn install_liteloader(
    mc_version: &str,
    loader_version: &str,
    instance_id: Option<&str>,
    display_name: Option<&str>,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    emit_loader(app, "正在读取 LiteLoader 元数据", mc_version);
    let client = reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.2.0")
        .build()
        .map_err(|e| e.to_string())?;
    let json: serde_json::Value = client
        .get(LITELOADER_JSON)
        .send()
        .await
        .map_err(|e| format!("LiteLoader 元数据请求失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("LiteLoader 元数据解析失败：{e}"))?;
    let versions = json["versions"]
        .as_object()
        .ok_or_else(|| "LiteLoader 元数据缺少 versions".to_string())?;
    let key = versions
        .keys()
        .find(|k| *k == mc_version)
        .or_else(|| {
            versions
                .keys()
                .find(|k| k.starts_with(&format!("{mc_version}.")))
        })
        .cloned()
        .ok_or_else(|| format!("LiteLoader 不支持 Minecraft {mc_version}"))?;
    let snaps = versions[&key]["snapshots"]["com.mumfrey:liteloader"]
        .as_object()
        .ok_or_else(|| "LiteLoader 元数据缺少 liteloader 快照".to_string())?;
    let chosen = snaps
        .values()
        .find(|v| v["version"].as_str() == Some(loader_version))
        .or_else(|| snaps.get("latest"))
        .ok_or_else(|| "LiteLoader 元数据缺少可用版本".to_string())?;
    let version = chosen["version"]
        .as_str()
        .unwrap_or(loader_version)
        .to_string();
    let file = chosen["file"]
        .as_str()
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("liteloader-{version}.jar"));
    let tweak = chosen["tweakClass"]
        .as_str()
        .unwrap_or("com.mumfrey.liteloader.launch.LiteLoaderTweaker")
        .to_string();
    let jar_url =
        format!("https://dl.liteloader.com/versions/com/mumfrey/liteloader/{version}/{file}");

    emit_loader(
        app,
        "正在准备原版客户端",
        &format!("Minecraft {mc_version}"),
    );
    let vanilla = crate::versions::ensure_vanilla_base(mc_version, app).await?;
    let vanilla_dir = versions::instance_dir(&vanilla.local.id);
    let vanilla_jar = vanilla_dir.join(format!("{}.jar", vanilla.local.id));
    if !vanilla_jar.exists() {
        return Err(format!("原版 {mc_version} 客户端 jar 缺失，请重新下载"));
    }

    let instance_id = instance_id
        .map(|id| safe_instance_id(id, "liteloader"))
        .unwrap_or_else(|| format!("{mc_version}-liteloader-{version}"));
    let display_name = display_name
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{mc_version} LiteLoader {version}"));
    let dir = versions::instance_dir(&instance_id);
    fs::create_dir_all(&dir).map_err(|e| format!("创建实例目录失败：{e}"))?;

    let path = format!("com/mumfrey/liteloader/{version}/{file}");
    let profile = serde_json::json!({
        "id": instance_id,
        "inheritsFrom": mc_version,
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "launchwrapper": { "tweakClass": tweak },
        "libraries": [
            {
                "name": format!("com.mumfrey:liteloader:{version}"),
                "downloads": {"artifact": {"path": path, "url": jar_url, "sha1": "", "size": 0}}
            },
            {
                "name": "net.minecraft:launchwrapper:1.12",
                "downloads": {"artifact": {"path": "net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar", "url": "https://libraries.minecraft.net/net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar", "sha1": "", "size": 0}}
            },
            {
                "name": "org.ow2.asm:asm-all:5.2",
                "downloads": {"artifact": {"path": "org/ow2/asm/asm-all/5.2/asm-all-5.2.jar", "url": "https://repo1.maven.org/maven2/org/ow2/asm/asm-all/5.2/asm-all-5.2.jar", "sha1": "", "size": 0}}
            }
        ]
    });
    let profile_text = serde_json::to_string_pretty(&profile).map_err(|e| e.to_string())?;
    fs::write(dir.join("version.json"), &profile_text).map_err(|e| e.to_string())?;
    let jar_name = format!("{instance_id}.jar");
    fs::copy(&vanilla_jar, dir.join(&jar_name)).map_err(|e| format!("复制原版客户端失败：{e}"))?;

    let meta = InstanceMeta {
        local: LocalVersion {
            id: instance_id.clone(),
            name: display_name.clone(),
            version_type: "release".into(),
            mc_version: mc_version.to_string(),
            loader: "LiteLoader".into(),
            loader_version: version.clone(),
            java: String::new(),
            installed_at: crate::versions::chrono_like_now_reexport(),
            ..Default::default()
        },
        version_url: LITELOADER_JSON.into(),
        jar: jar_name,
        main_class: "net.minecraft.launchwrapper.Launch".into(),
        shared: !crate::config::load().version_isolation,
        ..Default::default()
    };
    versions::save_instance(&meta)?;
    finish_loader_provision(&meta.local.id, app).await?;
    emit_loader(app, "加载器安装完成", &display_name);
    Ok(meta.local)
}

/// 官方 Forge / NeoForge installer 地址。
fn forge_installer_url(loader: &str, mc_version: &str, loader_version: &str) -> String {
    if loader == "neoforge" {
        if mc_version == "1.20.1" {
            format!(
                "https://neoforged.forgecdn.net/releases/net/neoforged/forge/{mc_version}-{loader_version}/forge-{mc_version}-{loader_version}-installer.jar"
            )
        } else {
            format!(
                "https://neoforged.forgecdn.net/releases/net/neoforged/neoforge/{loader_version}/neoforge-{loader_version}-installer.jar"
            )
        }
    } else {
        format!(
            "https://maven.minecraftforge.net/net/minecraftforge/forge/{mc_version}-{loader_version}/forge-{mc_version}-{loader_version}-installer.jar"
        )
    }
}

/// 选择安装器所需 Java；缺少时自动下载便携 JRE（与 HMCL 的自动 Java 行为一致）。
pub(crate) async fn ensure_java(major: u32) -> Result<String, String> {
    let detected = crate::java::detect_java();
    if let Some(java) = detected.iter().find(|j| j.major == major) {
        return Ok(java.path.clone());
    }
    if major > 8
        && let Some(java) = detected
            .iter()
            .filter(|j| j.major >= major)
            .min_by_key(|j| j.major)
    {
        return Ok(java.path.clone());
    }
    crate::java::download_jre_inner(major).await
}

/// 在安装器临时目录中查找它生成的版本目录。
fn find_generated_version(staging: &Path, mc_version: &str) -> Option<PathBuf> {
    let versions_dir = staging.join("versions");
    let entries = fs::read_dir(versions_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == mc_version {
            continue;
        }
        if path.join(format!("{name}.json")).is_file() {
            return Some(path);
        }
    }
    None
}

/// 递归合并目录：同名文件覆盖，保留双方独有文件。
fn copy_dir_merge(src: &Path, dest: &Path) -> Result<(), String> {
    if !src.exists() {
        return Ok(());
    }
    fs::create_dir_all(dest).map_err(|e| format!("创建目录失败：{e}"))?;
    for entry in fs::read_dir(src).map_err(|e| format!("读取安装器目录失败：{e}"))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        if from.is_dir() {
            copy_dir_merge(&from, &to)?;
        } else if from.is_file() {
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::copy(&from, &to).map_err(|e| format!("复制安装器文件失败：{e}"))?;
        }
    }
    Ok(())
}

/// 读取日志末尾，错误提示只带关键部分，避免刷屏。
fn read_tail(path: &Path, max: usize) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut tail = text.chars().rev().take(max).collect::<String>();
    tail = tail.chars().rev().collect();
    tail
}

/// 安装临时目录后缀：时间戳 + 进程号，避免并发安装互相覆盖。
fn unique_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{}", std::process::id(), nanos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optifine_version_parts_split_stable_and_preview() {
        assert_eq!(
            optifine_parts("HD_U_I6"),
            Some(("HD_U".to_string(), "I6".to_string()))
        );
        assert_eq!(
            optifine_parts("HD_U_I5_pre4"),
            Some(("HD_U_I5".to_string(), "pre4".to_string()))
        );
        assert_eq!(optifine_parts("I6"), None);
    }

    /// 端到端安装 OptiFine：查版本 → 打补丁 → 供给 → 校验 classpath。
    ///
    /// 需要联网下载安装器与资源，默认忽略。
    #[test]
    #[ignore = "需要联网下载 OptiFine 安装器"]
    fn e2e_install_optifine() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let mc = "1.20.1";
            let versions = list_loader("optifine".to_string(), mc.to_string())
                .await
                .expect("查询 OptiFine 版本失败");
            assert!(!versions.is_empty(), "没有可用的 OptiFine 版本");
            let version = versions
                .iter()
                .find(|v| v.stable)
                .map(|v| v.version.clone())
                .unwrap_or_else(|| versions[0].version.clone());

            let local = install_loader_inner("optifine", mc, &version, None)
                .await
                .expect("OptiFine 安装失败");
            assert_eq!(local.loader.to_lowercase(), "optifine");

            let meta = crate::versions::load_instance(&local.id).expect("实例未登记");
            assert!(
                meta.main_class.contains("launchwrapper"),
                "mainClass 不是 launchwrapper：{}",
                meta.main_class
            );

            let uuid = crate::accounts::offline_uuid("Steve");
            let prov = crate::provision::provision(&local.id, "Steve", &uuid, None)
                .await
                .expect("OptiFine 依赖供给失败");
            assert!(
                prov.classpath.to_lowercase().contains("optifine"),
                "classpath 缺少 OptiFine：{}",
                prov.classpath
            );
            assert!(
                prov.game_args
                    .windows(2)
                    .any(|w| w[0] == "--tweakClass" && w[1] == "optifine.OptiFineTweaker"),
                "游戏参数缺少 OptiFine tweaker：{:?}",
                prov.game_args
            );
            for entry in prov
                .classpath
                .split(crate::provision::classpath_separator())
            {
                assert!(std::path::Path::new(entry).exists(), "缺少依赖：{entry}");
            }
            println!("OptiFine {version} 安装完成，classpath 正常");
        });
    }

    /// 端到端安装 Forge + OptiFine：Forge 实例 + mods 里的 OptiFine 补丁 jar，
    /// 并实际启动一次，确认 Forge 能加载 OptiFine。
    #[test]
    #[ignore = "需要联网安装 Forge 与 OptiFine，并需要图形环境启动游戏"]
    fn e2e_install_forge_with_optifine() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let id = format!("e2e-forge-optifine-{}", unique_suffix());
            install_loader_named(
                "forge",
                "1.20.1",
                "47.2.19",
                Some(&id),
                Some("E2E Forge OptiFine"),
                None,
            )
            .await
            .expect("Forge 安装失败");
            install_optifine_mod("1.20.1", "HD_U_I6", &id, None)
                .await
                .expect("OptiFine 模组安装失败");

            let jar = versions::instance_dir(&id)
                .join("mods")
                .join("OptiFine-1.20.1_HD_U_I6.jar");
            assert!(jar.is_file(), "mods 里没有 OptiFine jar：{}", jar.display());
            let file = fs::File::open(&jar).unwrap();
            let mut archive = zip::ZipArchive::new(file).unwrap();
            assert!(
                archive.by_name("META-INF/mods.toml").is_ok(),
                "OptiFine jar 没有 Forge mods.toml"
            );

            let uuid = crate::accounts::offline_uuid("Steve");
            let prov = crate::provision::provision(&id, "Steve", &uuid, None)
                .await
                .expect("Forge + OptiFine 依赖供给失败");
            let java = crate::java::download_jre_inner(17)
                .await
                .expect("JRE 17 下载失败");
            let dir = versions::instance_dir(&id);
            let mut cmd = crate::launch::build_command(&java, &prov, 1024, 2048, &[], "", None);
            cmd.current_dir(&dir)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn().expect("启动进程失败");
            std::thread::sleep(std::time::Duration::from_secs(75));
            let running = child.try_wait().ok().flatten().is_none();
            let _ = child.kill();
            let _ = child.wait();

            let log = std::fs::read_to_string(dir.join("logs/latest.log")).unwrap_or_default();
            println!("进程仍在运行：{running}");
            for line in log.lines().take(40) {
                println!("[log] {line}");
            }
            assert!(running, "Forge + OptiFine 实例启动后立即退出");
            assert!(
                log.to_lowercase().contains("optifine"),
                "日志里没有 OptiFine，Forge 未加载 mods 中的补丁 jar"
            );
        });
    }

    /// 端到端安装 Fabric：查版本 → 安装 → 校验 mainClass 与 classpath。
    ///
    /// 需要联网，默认忽略。
    #[test]
    #[ignore = "需要联网下载 Fabric 依赖"]
    fn e2e_install_fabric() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let mc = "1.20.4";
            let versions = list_loader("fabric".to_string(), mc.to_string())
                .await
                .expect("查询 Fabric 版本失败");
            assert!(!versions.is_empty(), "没有可用的 Fabric 版本");
            let loader_version = versions[0].version.clone();

            let local = install_loader_inner("fabric", mc, &loader_version, None)
                .await
                .expect("Fabric 安装失败");
            assert_eq!(local.loader.to_lowercase(), "fabric");

            let meta = crate::versions::load_instance(&local.id).expect("实例未登记");
            assert!(
                meta.main_class.contains("fabric"),
                "mainClass 不是 Fabric：{}",
                meta.main_class
            );

            let uuid = crate::accounts::offline_uuid("Steve");
            let prov = crate::provision::provision(&local.id, "Steve", &uuid, None)
                .await
                .expect("Fabric 依赖供给失败");
            assert!(
                prov.classpath.to_lowercase().contains("fabric-loader"),
                "classpath 缺少 Fabric Loader"
            );
            for entry in prov
                .classpath
                .split(crate::provision::classpath_separator())
            {
                assert!(std::path::Path::new(entry).exists(), "缺少依赖：{entry}");
            }
            assert!(
                prov.game_args.iter().any(|a| a == "--version"),
                "游戏参数缺少 --version"
            );
            println!("Fabric {loader_version} 安装完成，classpath 正常");
        });
    }
}

#[cfg(test)]
mod launch_tests {
    use super::install_loader_inner;
    use crate::versions;
    use std::process::Stdio;
    use std::time::Instant;

    /// 端到端启动 Fabric 实例，确认加载器真正接管了启动流程。
    #[test]
    #[ignore = "需要联网与图形环境"]
    fn e2e_launch_fabric() {
        if std::env::var("DISPLAY")
            .map(|v| v.is_empty())
            .unwrap_or(true)
        {
            eprintln!("跳过：未设置 DISPLAY");
            return;
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let target = crate::versions::list_local_versions()
                .into_iter()
                .find(|v| v.loader.eq_ignore_ascii_case("fabric"))
                .expect("没有 Fabric 实例，请先运行 e2e_install_fabric");
            println!("目标实例：{} ({})", target.name, target.id);

            let java = crate::java::download_jre_inner(17)
                .await
                .expect("JRE 17 下载失败");
            let uuid = crate::accounts::offline_uuid("Steve");
            let prov = crate::provision::provision(&target.id, "Steve", &uuid, None)
                .await
                .expect("依赖供给失败");

            let dir = crate::versions::instance_dir(&target.id);
            let mut cmd = crate::launch::build_command(&java, &prov, 1024, 2048, &[], "", None);
            cmd.current_dir(&dir)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn().expect("启动进程失败");
            std::thread::sleep(std::time::Duration::from_secs(45));
            let running = child.try_wait().ok().flatten().is_none();
            let _ = child.kill();
            let _ = child.wait();

            let log = std::fs::read_to_string(dir.join("logs/latest.log")).unwrap_or_default();
            println!("进程仍在运行：{running}");
            for line in log.lines().take(20) {
                println!("[log] {line}");
            }
            assert!(
                !log.contains("ClassNotFoundException"),
                "Fabric classpath 不完整"
            );
            assert!(
                log.contains("Fabric Loader") || log.contains("fabric"),
                "日志里没有 Fabric Loader，加载器未接管"
            );
            assert!(running, "Fabric 实例启动后立即退出");
        });
    }

    /// 端到端启动 OptiFine 实例，确认 launchwrapper / tweaker 真正接管。
    #[test]
    #[ignore = "需要联网与图形环境"]
    fn e2e_launch_optifine() {
        if std::env::var("DISPLAY")
            .map(|v| v.is_empty())
            .unwrap_or(true)
        {
            eprintln!("跳过：未设置 DISPLAY");
            return;
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let target = crate::versions::list_local_versions()
                .into_iter()
                .find(|v| v.loader.eq_ignore_ascii_case("optifine"))
                .expect("没有 OptiFine 实例，请先运行 e2e_install_optifine");
            println!("目标实例：{} ({})", target.name, target.id);

            let java = crate::java::download_jre_inner(17)
                .await
                .expect("JRE 17 下载失败");
            let uuid = crate::accounts::offline_uuid("Steve");
            let prov = crate::provision::provision(&target.id, "Steve", &uuid, None)
                .await
                .expect("依赖供给失败");

            let dir = crate::versions::instance_dir(&target.id);
            let mut cmd = crate::launch::build_command(&java, &prov, 1024, 2048, &[], "", None);
            cmd.current_dir(&dir)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn().expect("启动进程失败");
            std::thread::sleep(std::time::Duration::from_secs(60));
            let running = child.try_wait().ok().flatten().is_none();
            let _ = child.kill();
            let _ = child.wait();

            let log = std::fs::read_to_string(dir.join("logs/latest.log")).unwrap_or_default();
            println!("进程仍在运行：{running}");
            for line in log.lines().take(30) {
                println!("[log] {line}");
            }
            let fatal_classpath_error = log.lines().any(|line| {
                (line.contains("ClassNotFoundException") || line.contains("NoClassDefFoundError"))
                    && !line.contains("sun.misc")
                    && !line.contains("jdk.internal")
            });
            assert!(!fatal_classpath_error, "OptiFine classpath 不完整");
            assert!(
                log.to_lowercase().contains("optifine"),
                "日志里没有 OptiFine，tweaker 未接管"
            );
            assert!(running, "OptiFine 实例启动后立即退出");
        });
    }

    /// 端到端安装 Forge 并记录耗时，用于对比安装器串行下载与预取并发下载。
    ///
    /// 复用本机已有的 1.20.1 原版与资源，只测加载器安装链路；默认忽略。
    #[test]
    #[ignore = "需要联网安装 Forge，耗时较长"]
    fn e2e_install_forge_speed() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let start = Instant::now();
            let local = install_loader_inner("forge", "1.20.1", "47.4.29", None)
                .await
                .expect("Forge 安装失败");
            println!(
                "FORGE_INSTALL_ELAPSED={:.2}s id={}",
                start.elapsed().as_secs_f64(),
                local.id
            );
            let meta = versions::load_instance(&local.id).expect("Forge 实例未登记");
            assert!(!meta.main_class.is_empty(), "Forge mainClass 为空");
            assert!(
                versions::instance_dir(&local.id)
                    .join(".provisioned")
                    .is_file(),
                "Forge 依赖供给未完成"
            );
        });
    }
}
