//! 玩家头像：优先官方档案里的皮肤纹理，失败再回落到公开头像 CDN。
//!
//! 主流启动器（HMCL / Prism / PCL2）都不是直接请求头像图片，而是拿玩家
//! 64×64 的皮肤纹理，在本地裁出 8×8 的脸和帽子层；这样换肤、默认皮肤、
//! 透明帽子层的表现都和游戏内一致。这里沿用同一思路：
//! 1. 微软账号：`/minecraft/profile` 的 `skins[0].url`（登录时已缓存到账号）；
//! 2. 第三方账号：Yggdrasil 的 `sessionserver/.../profile` 里的 textures 属性；
//! 3. 都拿不到时退回 MCHeads 按 UUID 取皮肤；
//! 4. 皮肤文件落盘缓存，前端用 CSS 从 64×64 纹理里裁头像。

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crate::accounts;
use crate::model::Account;
use crate::paths;

/// 皮肤缓存有效期：期间换肤需要手动点「刷新头像」。
const CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// 皮肤文件最大 4MB，防止异常响应把内存撑爆。
const MAX_SKIN_BYTES: usize = 4 * 1024 * 1024;

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.1")
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())
}

fn safe_name(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "account".into()
    } else {
        cleaned
    }
}

fn cache_paths(account: &Account) -> (PathBuf, PathBuf) {
    let key = if account.uuid.is_empty() {
        safe_name(&account.id)
    } else {
        safe_name(&account.uuid)
    };
    let dir = paths::skins_dir();
    (
        dir.join(format!("{key}.png")),
        dir.join(format!("{key}.url")),
    )
}

fn cache_is_fresh(path: &PathBuf) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .map(|age| age < CACHE_TTL)
        .unwrap_or(false)
}

fn read_data_url(path: &PathBuf) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取头像缓存失败：{e}"))?;
    if bytes.is_empty() {
        return Err("头像缓存为空".into());
    }
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

/// 下载并校验 PNG 皮肤；只接受 PNG 魔数，避免把错误页当图片。
async fn download_skin(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("下载皮肤失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("下载皮肤失败：HTTP {}", resp.status()));
    }
    if let Some(len) = resp.content_length()
        && len > MAX_SKIN_BYTES as u64
    {
        return Err("皮肤文件过大".into());
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取皮肤失败：{e}"))?;
    if bytes.len() > MAX_SKIN_BYTES {
        return Err("皮肤文件过大".into());
    }
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("皮肤不是有效的 PNG".into());
    }
    Ok(bytes.to_vec())
}

async fn save_skin(account: &Account, url: &str, bytes: &[u8]) -> Result<(), String> {
    let (png, sidecar) = cache_paths(account);
    fs::write(&png, bytes).map_err(|e| format!("写入头像缓存失败：{e}"))?;
    fs::write(&sidecar, url).map_err(|e| format!("写入头像索引失败：{e}"))?;
    Ok(())
}

fn cached_url_matches(sidecar: &PathBuf, expected: &str) -> bool {
    fs::read_to_string(sidecar)
        .map(|s| s.trim() == expected)
        .unwrap_or(false)
}

/// 从微软 `/minecraft/profile` 的 `skins` 数组里取皮肤地址。
async fn microsoft_skin_url(account: &Account) -> Result<String, String> {
    if !account.skin_url.is_empty() {
        return Ok(account.skin_url.clone());
    }

    let client = http_client()?;
    let token = accounts::ensure_fresh_token(account).await?;
    let mut result = fetch_profile_skin(&client, &token).await;

    // 令牌可能被提前吊销：刷新一次再重试。
    if matches!(&result, Err(e) if e == "UNAUTHORIZED") {
        let fresh = accounts::refresh_microsoft(account).await?;
        result = fetch_profile_skin(&client, &fresh.access_token).await;
    }

    let url = result?;
    if !url.is_empty() {
        accounts::set_skin_url(&account.id, &url);
    }
    Ok(url)
}

async fn fetch_profile_skin(client: &reqwest::Client, token: &str) -> Result<String, String> {
    let resp = client
        .get("https://api.minecraftservices.com/minecraft/profile")
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("获取玩家档案失败：{e}"))?;
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("UNAUTHORIZED".into());
    }
    if !resp.status().is_success() {
        return Err(format!("获取玩家档案失败：HTTP {}", resp.status()));
    }
    let profile: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("玩家档案解析失败：{e}"))?;
    Ok(profile
        .get("skins")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.get("url"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .replace(
            "http://textures.minecraft.net",
            "https://textures.minecraft.net",
        ))
}

#[derive(Debug, Deserialize)]
struct ProfileProperty {
    name: String,
    value: String,
}

#[derive(Debug, Deserialize)]
struct SessionProfile {
    #[serde(default)]
    properties: Vec<ProfileProperty>,
}

/// 第三方外置登录：从 Yggdrasil 档案的 textures 属性里取皮肤地址。
async fn third_party_skin_url(account: &Account) -> Result<String, String> {
    if !account.skin_url.is_empty() {
        return Ok(account.skin_url.clone());
    }
    if account.auth_server.trim().is_empty() {
        return Ok(String::new());
    }
    let base = account.auth_server.trim().trim_end_matches('/');
    let uuid = account.uuid.replace('-', "");
    let url = format!("{base}/sessionserver/session/minecraft/profile/{uuid}");
    let client = http_client()?;
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("获取外置登录档案失败：{e}"))?;
    if !resp.status().is_success() {
        return Ok(String::new());
    }
    let profile: SessionProfile = resp
        .json()
        .await
        .map_err(|e| format!("外置登录档案解析失败：{e}"))?;
    let Some(textures) = profile.properties.iter().find(|p| p.name == "textures") else {
        return Ok(String::new());
    };
    let decoded = STANDARD
        .decode(textures.value.as_bytes())
        .map_err(|e| format!("皮肤属性解码失败：{e}"))?;
    let json: serde_json::Value =
        serde_json::from_slice(&decoded).map_err(|e| format!("皮肤属性解析失败：{e}"))?;
    let url = json
        .get("textures")
        .and_then(|t| t.get("SKIN"))
        .and_then(|s| s.get("url"))
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .replace(
            "http://textures.minecraft.net",
            "https://textures.minecraft.net",
        );
    if !url.is_empty() {
        accounts::set_skin_url(&account.id, &url);
    }
    Ok(url)
}

/// 清除某账号的头像缓存；换肤后调用，避免继续显示旧皮肤。
pub fn clear_cache(account: &Account) {
    let (png, sidecar) = cache_paths(account);
    let _ = fs::remove_file(png);
    let _ = fs::remove_file(sidecar);
}

/// 获取账号头像，返回 `data:image/png;base64,...` 形式的 64×64 皮肤。
///
/// `force = true` 时忽略本地缓存（账号管理页的「刷新头像」）。
#[tauri::command]
pub async fn get_account_avatar(account_id: String, force: Option<bool>) -> Result<String, String> {
    let account = accounts::find_account(&account_id).ok_or("账号不存在")?;
    if account.kind == "offline" {
        // 离线账号没有官方皮肤，前端使用内置 Steve/Alex，避免无谓的网络请求。
        return Err("离线账号使用默认头像".into());
    }

    let force = force.unwrap_or(false);
    let uuid = if account.uuid.is_empty() {
        account.id.clone()
    } else {
        account.uuid.clone()
    };
    let (png, sidecar) = cache_paths(&account);

    // 先拿首选地址；拿不到就退回 MCHeads。
    let preferred = match account.kind.as_str() {
        "microsoft" => microsoft_skin_url(&account).await.unwrap_or_default(),
        "thirdparty" => third_party_skin_url(&account).await.unwrap_or_default(),
        _ => String::new(),
    };
    let mut candidates = Vec::new();
    if !preferred.is_empty() {
        candidates.push(preferred);
    }
    candidates.push(format!("https://mc-heads.net/skin/{uuid}"));

    if !force
        && png.is_file()
        && cache_is_fresh(&png)
        && candidates
            .first()
            .map(|url| cached_url_matches(&sidecar, url))
            .unwrap_or(false)
    {
        return read_data_url(&png);
    }

    let client = http_client()?;
    let mut last_error = String::from("没有可用的皮肤地址");
    for url in candidates {
        match download_skin(&client, &url).await {
            Ok(bytes) => {
                save_skin(&account, &url, &bytes).await?;
                return read_data_url(&png);
            }
            Err(e) => last_error = e,
        }
    }
    Err(format!("获取头像失败：{last_error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_key_rejects_path_characters() {
        assert_eq!(safe_name("../../etc/passwd"), "______etc_passwd");
        assert_eq!(
            safe_name("069a79f4-44e9-4726-a5be-fca90e38aaf5"),
            "069a79f4-44e9-4726-a5be-fca90e38aaf5"
        );
        assert_eq!(safe_name(""), "account");
    }
}
