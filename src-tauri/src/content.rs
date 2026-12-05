//! 内容平台：Modrinth / CurseForge(MCIM 镜像) 搜索、版本查询、本地安装登记与扫描。

use base64::Engine as _;
use serde::Deserialize;
use std::fs;

use crate::model::{ContentEntry, ContentVersion};
use crate::paths;

const MODRINTH_SEARCH: &str = "https://api.modrinth.com/v2/search";
// CurseForge 官方 API 需要 x-api-key；这里走 MCIM 免 key 镜像，接口结构与官方一致。
const CF_BASE: &str = "https://mod.mcimirror.top/curseforge/v1";
const CF_GAME_ID: &str = "432";

/// 前端分类名 → Modrinth project_type。
fn project_type(kind: &str) -> &str {
    match kind {
        "mod" => "mod",
        "modpack" => "modpack",
        "shader" => "shader",
        "resourcepack" => "resourcepack",
        "world" => "world",
        _ => "mod",
    }
}

/// 前端分类名 → CurseForge classId；返回 None 表示该分类在 CF 上不按类别过滤。
fn cf_class_id(kind: &str) -> Option<&str> {
    match kind {
        "mod" => Some("6"),
        "modpack" => Some("4471"),
        "shader" => Some("6552"),
        "resourcepack" => Some("12"),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    hits: Vec<Hit>,
}

#[derive(Debug, Deserialize)]
struct Hit {
    project_id: String,
    title: String,
    #[serde(default)]
    author: String,
    downloads: u64,
    #[serde(default)]
    icon_url: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    project_type: String,
    #[serde(default)]
    categories: Vec<String>,
}

// ---------------- CurseForge（MCIM 镜像）响应结构 ----------------

#[derive(Debug, Deserialize)]
struct CfResponse {
    #[serde(default)]
    data: Vec<CfHit>,
}

#[derive(Debug, Deserialize)]
struct CfHit {
    id: i64,
    name: String,
    #[serde(default)]
    summary: String,
    #[serde(rename = "downloadCount", default)]
    download_count: u64,
    #[serde(default)]
    authors: Vec<CfAuthor>,
    #[serde(default)]
    logo: Option<CfLogo>,
}

#[derive(Debug, Deserialize)]
struct CfAuthor {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct CfLogo {
    #[serde(default)]
    url: String,
}

/// 按分类 / 关键词 / 来源搜索内容。
#[tauri::command]
pub async fn search_content(
    kind: String,
    query: String,
    loader: String,
    source: String,
) -> Result<Vec<ContentEntry>, String> {
    let source = if source.is_empty() {
        "modrinth".to_string()
    } else {
        source.to_lowercase()
    };

    match source.as_str() {
        "curseforge" | "cf" => search_curseforge(kind, query).await,
        _ => search_modrinth(kind, query, loader).await,
    }
}

/// Modrinth 搜索。
async fn search_modrinth(
    kind: String,
    query: String,
    loader: String,
) -> Result<Vec<ContentEntry>, String> {
    let client = reqwest::Client::new();
    let facets = format!(r#"[["project_type:{}"]]"#, project_type(&kind));
    let resp = client
        .get(MODRINTH_SEARCH)
        .query(&[
            ("query", query.as_str()),
            ("facets", facets.as_str()),
            ("limit", "30"),
        ])
        .send()
        .await
        .map_err(|e| format!("搜索请求失败：{e}"))?;
    let body: SearchResponse = resp
        .json()
        .await
        .map_err(|e| format!("搜索结果解析失败：{e}"))?;

    let lf = loader;
    Ok(body
        .hits
        .into_iter()
        .filter(|h| lf.is_empty() || h.categories.iter().any(|c| c == &lf))
        .map(|h| ContentEntry {
            project_id: h.project_id,
            title: h.title,
            author: h.author,
            downloads: h.downloads,
            icon_url: h.icon_url,
            summary: h.summary,
            kind: h.project_type,
            loader: lf.clone(),
        })
        .collect())
}

/// CurseForge 搜索（经 MCIM 镜像）。
async fn search_curseforge(kind: String, query: String) -> Result<Vec<ContentEntry>, String> {
    let client = reqwest::Client::new();
    let mut queries: Vec<(&str, &str)> = vec![("gameId", CF_GAME_ID), ("pageSize", "30")];
    if let Some(cid) = cf_class_id(&kind) {
        queries.push(("classId", cid));
    }
    if !query.is_empty() {
        queries.push(("searchFilter", query.as_str()));
    }

    let resp = client
        .get(format!("{CF_BASE}/mods/search"))
        .query(&queries)
        .send()
        .await
        .map_err(|e| format!("CurseForge 请求失败：{e}"))?;
    let body: CfResponse = resp
        .json()
        .await
        .map_err(|e| format!("CurseForge 结果解析失败：{e}"))?;

    Ok(body
        .data
        .into_iter()
        .map(|h| ContentEntry {
            project_id: h.id.to_string(),
            title: h.name,
            author: h.authors.first().map(|a| a.name.clone()).unwrap_or_default(),
            downloads: h.download_count,
            icon_url: h.logo.map(|l| l.url).unwrap_or_default(),
            summary: h.summary,
            kind: kind.clone(),
            loader: String::new(),
        })
        .collect())
}

#[derive(Debug, Deserialize)]
struct VersionHit {
    version_id: String,
    name: String,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    downloads: u64,
    #[serde(default)]
    date_published: String,
}

/// 查询某个项目的可选版本（当前仅 Modrinth）。
#[tauri::command]
pub async fn project_versions(
    project_id: String,
) -> Result<Vec<ContentVersion>, String> {
    let client = reqwest::Client::new();
    let url = format!("https://api.modrinth.com/v2/project/{project_id}/version");
    let hits: Vec<VersionHit> = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("版本请求失败：{e}"))?
        .json()
        .await
        .map_err(|e| format!("版本解析失败：{e}"))?;

    Ok(hits
        .into_iter()
        .map(|v| ContentVersion {
            version_id: v.version_id,
            name: v.name,
            mc_version: v.game_versions.join(", "),
            loader: v.loaders.join(", "),
            downloads: v.downloads,
            date: v.date_published,
        })
        .collect())
}

/// 分类对应的本地目录。
fn install_dir(kind: &str) -> std::path::PathBuf {
    match kind {
        "mod" => paths::mods_dir(),
        "shader" => paths::shaderpacks_dir(),
        "resourcepack" => paths::resourcepacks_dir(),
        "world" => paths::worlds_dir(),
        "modpack" => paths::integrations_dir(),
        _ => paths::mods_dir(),
    }
}

/// 列出本地已安装内容（按目录扫描文件名）。
#[tauri::command]
pub fn list_installed(kind: String) -> Vec<ContentEntry> {
    let dir = install_dir(&kind);
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == "instance.json" {
                continue;
            }
            out.push(ContentEntry {
                project_id: String::new(),
                title: name,
                author: String::new(),
                downloads: 0,
                icon_url: String::new(),
                summary: String::new(),
                kind: kind.clone(),
                loader: String::new(),
            });
        }
    }
    out
}

/// 删除本地已安装条目。
#[tauri::command]
pub fn delete_installed(kind: String, title: String) -> Result<(), String> {
    let dir = install_dir(&kind);
    let target = dir.join(&title);
    if target.exists() {
        if target.is_dir() {
            fs::remove_dir_all(&target).map_err(|e| e.to_string())
        } else {
            fs::remove_file(&target).map_err(|e| e.to_string())
        }
    } else {
        Err("条目不存在".into())
    }
}

/// 导入本地内容文件 / 压缩包到对应目录。
#[tauri::command]
pub fn import_local(kind: String, path: String) -> Result<String, String> {
    let src = std::path::PathBuf::from(&path);
    if !src.exists() {
        return Err("源文件不存在".into());
    }
    let dir = install_dir(&kind);
    let dest = dir.join(src.file_name().ok_or("文件名无效")?);
    fs::copy(&src, &dest).map_err(|e| e.to_string())?;
    Ok(dest.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "需要联网访问 CurseForge 镜像"]
    async fn cf_search_parses() {
        let entries = search_curseforge("mod".into(), "".into())
            .await
            .expect("CF 搜索应成功");
        assert!(!entries.is_empty(), "CF 应返回模组条目");
        let e = &entries[0];
        assert!(!e.project_id.is_empty());
        assert!(!e.title.is_empty());
    }
}

/// 把远程图标转成 data URI 返回给前端。
///
/// 直接用 `<img src>` 加载时，部分 CDN 会因 Referer / TLS 策略拒绝，
/// 这里由后端代取并缓存到内存，保证图标稳定显示。
#[tauri::command]
pub async fn fetch_icon(url: String) -> Result<String, String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));

    if !url.starts_with("https://") {
        return Err("仅允许 https 图片地址".into());
    }
    if let Some(hit) = cache.lock().ok().and_then(|c| c.get(&url).cloned()) {
        return Ok(hit);
    }

    let client = reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.1")
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("图标下载失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("图标下载失败：{e}"))?;

    let mime = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/png")
        .split(';')
        .next()
        .unwrap_or("image/png")
        .to_string();
    if !mime.starts_with("image/") {
        return Err(format!("不是图片：{mime}"));
    }

    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("图标过大".into());
    }
    let data = format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    );
    if let Ok(mut c) = cache.lock() {
        c.insert(url, data.clone());
    }
    Ok(data)
}
