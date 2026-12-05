//! 游戏版本：在线清单拉取、本地实例扫描、版本下载框架。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

use crate::model::{LocalVersion, VersionEntry};
use crate::paths;

const MANIFEST_URL: &str =
    "https://launchermeta.mojang.com/mc/game/version_manifest_v2.json";

/// 本地实例元数据（落盘到实例目录的 `instance.json`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstanceMeta {
    #[serde(flatten)]
    pub local: LocalVersion,
    /// 版本 JSON 地址（在线版本才有）。
    pub version_url: String,
    /// 客户端 jar 文件名。
    pub jar: String,
    /// 主类名（下载时从版本 JSON 缓存，避免每次启动联网拉取）。
    #[serde(default)]
    pub main_class: String,
}

#[derive(Debug, Deserialize)]
struct ManifestResponse {
    versions: Vec<ManifestItem>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestItem {
    id: String,
    #[serde(rename = "type")]
    item_type: String,
    #[serde(default)]
    release_time: String,
    url: String,
}

/// 拉取 Mojang 在线版本清单。
#[tauri::command]
pub async fn get_manifest() -> Result<Vec<VersionEntry>, String> {
    let client = reqwest::Client::new();
    let resp = client
        .get(MANIFEST_URL)
        .send()
        .await
        .map_err(|e| format!("清单请求失败：{e}"))?;
    let manifest: ManifestResponse = resp
        .json()
        .await
        .map_err(|e| format!("清单解析失败：{e}"))?;

    Ok(manifest
        .versions
        .into_iter()
        .map(|v| VersionEntry {
            id: v.id.clone(),
            version_type: v.item_type,
            name: v.id,
            release_time: v.release_time,
        })
        .collect())
}

/// 扫描本地已安装实例。
#[tauri::command]
pub fn list_local_versions() -> Vec<LocalVersion> {
    let mut out = Vec::new();
    let root = paths::versions_dir();
    let Ok(entries) = fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let meta_path = dir.join("instance.json");
        if let Ok(text) = fs::read_to_string(meta_path)
            && let Ok(meta) = serde_json::from_str::<InstanceMeta>(&text) {
                out.push(meta.local);
            }
    }
    out.sort_by(|a, b| b.installed_at.cmp(&a.installed_at));
    out
}

/// 实例目录路径。
pub fn instance_dir(version_id: &str) -> PathBuf {
    paths::versions_dir().join(version_id)
}

/// 保存实例元数据。
pub fn save_instance(meta: &InstanceMeta) -> Result<(), String> {
    let dir = instance_dir(&meta.local.id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?;
    fs::write(dir.join("instance.json"), text).map_err(|e| e.to_string())
}

/// 读取实例元数据。
pub fn load_instance(version_id: &str) -> Option<InstanceMeta> {
    let path = instance_dir(version_id).join("instance.json");
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str::<InstanceMeta>(&text).ok()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionJson {
    #[serde(default)]
    downloads: std::collections::HashMap<String, DownloadArtifact>,
    #[serde(default, rename = "mainClass")]
    main_class: String,
}

#[derive(Debug, Deserialize)]
struct DownloadArtifact {
    url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    sha1: String,
}

/// 下载指定版本：拉版本 JSON → 下载客户端 jar → 下载依赖库与资源 → 登记本地实例。
#[tauri::command]
pub async fn download_version(
    app: tauri::AppHandle,
    version_id: String,
) -> Result<LocalVersion, String> {
    download_version_inner(&version_id, Some(&app)).await
}

/// 下载实现本体（脱离 AppHandle，便于测试与复用）。
pub async fn download_version_inner(
    version_id: &str,
    app: Option<&tauri::AppHandle>,
) -> Result<LocalVersion, String> {
    let client = reqwest::Client::new();
    let version_id = version_id.to_string();

    // 0. 本地已完整安装（jar + 版本 JSON + 依赖完成标记）时直接返回，避免重复下载。
    //    只有 jar 存在但依赖没下完时继续走供给流程，支持断点续传。
    let dir = instance_dir(&version_id);
    let provisioned = dir.join(".provisioned");
    if dir.join(format!("{version_id}.jar")).exists()
        && dir.join("version.json").exists()
        && provisioned.exists()
        && let Some(meta) = load_instance(&version_id)
    {
        return Ok(meta.local);
    }

    // 1. 从清单找到该版本的 JSON 地址。
    let manifest = client
        .get(MANIFEST_URL)
        .send()
        .await
        .map_err(|e| format!("清单请求失败：{e}"))?;
    let manifest: ManifestResponse = manifest
        .json()
        .await
        .map_err(|e| format!("清单解析失败：{e}"))?;
    let item = manifest
        .versions
        .into_iter()
        .find(|v| v.id == version_id)
        .ok_or_else(|| "清单中未找到该版本".to_string())?;

    // 2. 拉版本 JSON。
    let body_text = client
        .get(&item.url)
        .send()
        .await
        .map_err(|e| format!("版本 JSON 请求失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("版本 JSON 请求失败：{e}"))?
        .text()
        .await
        .map_err(|e| format!("版本 JSON 读取失败：{e}"))?;
    let vjson: VersionJson = serde_json::from_str(&body_text)
        .map_err(|e| format!("版本 JSON 解析失败：{e}"))?;

    let client_jar = vjson
        .downloads
        .get("client")
        .ok_or_else(|| "版本 JSON 中缺少 client 下载项".to_string())?;

    // 3. 下载客户端 jar。
    let dir = instance_dir(&version_id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let jar_name = format!("{version_id}.jar");
    // 客户端 jar 体积较大，走多线程分片下载（线程数取自设置）。
    let threads = crate::config::load().threads();
    crate::download::fetch_to_file(
        &client,
        &client_jar.url,
        &dir.join(&jar_name),
        &client_jar.sha1,
        client_jar.size,
        threads,
    )
    .await?;
    // 缓存完整版本 JSON，启动与依赖供给都以此为准，避免再次联网。
    fs::write(dir.join("version.json"), &body_text).map_err(|e| e.to_string())?;

    let now = chrono_like_now();
    let meta = InstanceMeta {
        local: LocalVersion {
            id: version_id.clone(),
            name: version_id.clone(),
            version_type: item.item_type,
            mc_version: version_id.clone(),
            loader: "Vanilla".into(),
            loader_version: String::new(),
            java: String::new(),
            installed_at: now,
        },
        version_url: item.url,
        jar: jar_name,
        main_class: vjson.main_class.clone(),
    };
    save_instance(&meta)?;

    // 4. 下载依赖库与资源文件；失败时保留已下载部分，重试可续传。
    let uuid = crate::accounts::offline_uuid("Player");
    crate::provision::provision(&version_id, "Player", &uuid, app)
        .await
        .map_err(|e| format!("版本已登记，但依赖下载未完成：{e}"))?;
    let _ = fs::write(provisioned, b"ok");

    Ok(meta.local)
}

/// 简易本地时间戳（避免引入 chrono 依赖）。
fn chrono_like_now() -> String {
    chrono_like_now_reexport()
}

/// 供其他模块复用的时间戳导出。
pub fn chrono_like_now_reexport() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}
