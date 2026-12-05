//! 模组加载器：Fabric / Quilt / Forge / NeoForge / LiteLoader 版本查询与安装登记。

use serde::Deserialize;

use crate::model::{LoaderVersion, LocalVersion};
use crate::versions::{self, InstanceMeta};

const FORGE_META: &str =
    "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml";
// neoforged.net 在部分网络下不可达，使用其 forgecdn 镜像仓库。
const NEOFORGE_META: &str =
    "https://neoforged.forgecdn.net/releases/net/neoforged/neoforge/maven-metadata.xml";
const LITELOADER_JSON: &str = "https://dl.liteloader.com/versions/versions.json";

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
pub async fn list_loader(
    loader: String,
    mc_version: String,
) -> Result<Vec<LoaderVersion>, String> {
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
            let xml = client
                .get(NEOFORGE_META)
                .send()
                .await
                .map_err(|e| format!("NeoForge meta 请求失败：{e}"))?
                .text()
                .await
                .map_err(|e| format!("NeoForge meta 读取失败：{e}"))?;
            // NeoForge maven 元数据不含 MC 版本号，这里列出稳定版（排除预发布）。
            let versions = maven_versions(&xml)
                .into_iter()
                .filter(|v| !is_prerelease(v))
                .map(|v| LoaderVersion {
                    version: v,
                    mc_version: mc_version.clone(),
                    stable: true,
                })
                .collect();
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
        other => Err(format!("加载器 {other} 的版本查询暂未接入")),
    }
}

/// 安装加载器实例。
///
/// Fabric / Quilt 走官方 profile JSON（`inheritsFrom` 继承原版），本轮已打通：
/// 拉 profile → 登记实例 → 复用原版客户端 jar → 下载加载器库。
/// Forge / NeoForge / LiteLoader 依赖安装器的处理器链，暂未接入。
#[tauri::command]
pub async fn install_loader(
    app: tauri::AppHandle,
    loader: String,
    mc_version: String,
    loader_version: String,
) -> Result<LocalVersion, String> {
    install_loader_inner(&loader, &mc_version, &loader_version, Some(&app)).await
}

/// 安装实现本体（脱离 AppHandle，便于测试与复用）。
pub async fn install_loader_inner(
    loader: &str,
    mc_version: &str,
    loader_version: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    let loader_key = loader.to_lowercase();
    let profile_url = match loader_key.as_str() {
        "fabric" => format!(
            "https://meta.fabricmc.net/v2/versions/loader/{mc_version}/{loader_version}/profile/json"
        ),
        "quilt" => format!(
            "https://meta.quiltmc.org/v3/versions/loader/{mc_version}/{loader_version}/profile/json"
        ),
        _ => {
            return Err(format!(
                "{loader} 的安装器链路尚未接入，当前版本支持 Fabric / Quilt；原版可直接下载启动"
            ))
        }
    };

    // 1. 先确保原版版本已安装（加载器实例复用原版客户端 jar）。
    let vanilla = crate::versions::download_version_inner(mc_version, app).await?;
    let vanilla_dir = versions::instance_dir(&vanilla.id);
    let vanilla_jar = vanilla_dir.join(format!("{}.jar", vanilla.id));
    if !vanilla_jar.exists() {
        return Err(format!("原版 {mc_version} 客户端 jar 缺失，请重新下载"));
    }

    // 2. 拉加载器 profile JSON。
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
    let instance_id = format!("{mc_version}-{loader_key}-{loader_version}");
    let dir = versions::instance_dir(&instance_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("version.json"), &profile_text).map_err(|e| e.to_string())?;

    let jar_name = format!("{instance_id}.jar");
    std::fs::copy(&vanilla_jar, dir.join(&jar_name))
        .map_err(|e| format!("复制原版客户端失败：{e}"))?;

    let meta = InstanceMeta {
        local: LocalVersion {
            id: instance_id.clone(),
            name: format!("{mc_version} {loader} {loader_version}"),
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
        ..Default::default()
    };
    versions::save_instance(&meta)?;

    // 4. 下载加载器依赖库（复用通用供给链路）。
    let uuid = crate::accounts::offline_uuid("Player");
    crate::provision::provision(&instance_id, "Player", &uuid, app)
        .await
        .map_err(|e| format!("实例已登记，但加载器依赖未下载完整：{e}"))?;
    let _ = std::fs::write(dir.join(".provisioned"), b"ok");

    Ok(meta.local)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    use std::process::Stdio;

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

            let java = crate::java::download_jre_inner(17).await.expect("JRE 17 下载失败");
            let uuid = crate::accounts::offline_uuid("Steve");
            let prov = crate::provision::provision(&target.id, "Steve", &uuid, None)
                .await
                .expect("依赖供给失败");

            let dir = crate::versions::instance_dir(&target.id);
            let mut cmd = crate::launch::build_command(&java, &prov, 1024, 2048, "", None);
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
            assert!(!log.contains("ClassNotFoundException"), "Fabric classpath 不完整");
            assert!(
                log.contains("Fabric Loader") || log.contains("fabric"),
                "日志里没有 Fabric Loader，加载器未接管"
            );
            assert!(running, "Fabric 实例启动后立即退出");
        });
    }
}
