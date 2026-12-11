//! 微软账号的皮肤与披风管理。
//!
//! 官方接口：
//! - `GET  /minecraft/profile`：读取当前皮肤、披风和拥有的披风列表
//! - `POST /minecraft/profile/skins`：multipart 上传 PNG 皮肤（classic / slim）
//! - `DELETE /minecraft/profile/skins/active`：恢复默认皮肤
//! - `PUT  /minecraft/profile/capes/active`：装备披风
//! - `DELETE /minecraft/profile/capes/active`：卸下披风
//!
//! 第三方外置登录的皮肤由认证服务器管理，这里不冒充官方接口。

use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::multipart::{Form, Part};
use std::time::Duration;

use crate::accounts;
use crate::model::{Account, AccountProfile, CapeInfo};

const PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";
const SKIN_URL: &str = "https://api.minecraftservices.com/minecraft/profile/skins";
const ACTIVE_SKIN_URL: &str = "https://api.minecraftservices.com/minecraft/profile/skins/active";
const ACTIVE_CAPE_URL: &str = "https://api.minecraftservices.com/minecraft/profile/capes/active";
const MAX_SKIN_BYTES: usize = 24 * 1024;

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("MCWeatherLauncher/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("创建网络客户端失败：{e}"))
}

fn microsoft_account(account_id: &str) -> Result<Account, String> {
    let account = accounts::find_account(account_id).ok_or("账号不存在")?;
    if account.kind != "microsoft" {
        return Err("皮肤与披风管理只支持微软正版账号；外置登录账号请在认证服务器管理".into());
    }
    Ok(account)
}

/// 读取微软档案并同步本地缓存的皮肤 / 披风信息。
async fn fetch_profile(
    client: &reqwest::Client,
    token: &str,
) -> Result<AccountProfile, String> {
    let resp = client
        .get(PROFILE_URL)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("获取玩家档案失败：{e}"))?;
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("UNAUTHORIZED".into());
    }
    if !resp.status().is_success() {
        return Err(api_error(resp).await);
    }
    let value: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("玩家档案解析失败：{e}"))?;
    Ok(parse_profile(&value))
}

fn parse_profile(value: &serde_json::Value) -> AccountProfile {
    let skins = value
        .get("skins")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let skin = skins
        .iter()
        .find(|s| s.get("state").and_then(|v| v.as_str()) == Some("ACTIVE"))
        .or_else(|| skins.first());
    let skin_url = skin
        .and_then(|s| s.get("url"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .replace(
            "http://textures.minecraft.net",
            "https://textures.minecraft.net",
        );
    let skin_variant = skin
        .and_then(|s| s.get("variant"))
        .and_then(|v| v.as_str())
        .unwrap_or("classic")
        .trim()
        .to_ascii_lowercase();

    let capes = value
        .get("capes")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|c| {
                    let id = c.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    if id.is_empty() {
                        return None;
                    }
                    Some(CapeInfo {
                        id: id.to_string(),
                        alias: c
                            .get("alias")
                            .and_then(|v| v.as_str())
                            .unwrap_or("披风")
                            .to_string(),
                        url: c
                            .get("url")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .replace(
                                "http://textures.minecraft.net",
                                "https://textures.minecraft.net",
                            ),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let cape_id = value
        .get("capes")
        .and_then(|v| v.as_array())
        .and_then(|items| {
            items.iter().find(|item| {
                item.get("state").and_then(|v| v.as_str()) == Some("ACTIVE")
            })
        })
        .and_then(|item| item.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    AccountProfile {
        name: value
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        skin_url,
        skin_variant,
        cape_id,
        capes,
    }
}

async fn api_error(resp: reqwest::Response) -> String {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let message = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("errorMessage")
                .or_else(|| v.get("error"))
                .and_then(|m| m.as_str().map(|s| s.to_string()))
        })
        .unwrap_or_else(|| text.chars().take(300).collect());
    if message.trim().is_empty() {
        format!("Minecraft 档案接口返回 HTTP {status}")
    } else {
        format!("Minecraft 档案接口返回 HTTP {status}：{message}")
    }
}

async fn fetch_with_retry(
    account: &Account,
    client: &reqwest::Client,
) -> Result<AccountProfile, String> {
    let token = accounts::ensure_fresh_token(account).await?;
    match fetch_profile(client, &token).await {
        Err(e) if e == "UNAUTHORIZED" => {
            let fresh = accounts::refresh_microsoft(account).await?;
            fetch_profile(client, &fresh.access_token).await
        }
        other => other,
    }
}

fn decode_png(png_base64: &str) -> Result<Vec<u8>, String> {
    let raw = png_base64.trim();
    let payload = raw
        .rsplit_once(',')
        .map(|(_, value)| value.trim())
        .unwrap_or(raw);
    if payload.is_empty() {
        return Err("没有收到皮肤文件".into());
    }
    // 先按编码长度拦截，避免超大 Base64 在解码时先占一大块内存。
    if payload.len() > MAX_SKIN_BYTES * 4 / 3 + 16 {
        return Err("皮肤文件不能超过 24 KB".into());
    }
    let bytes = STANDARD
        .decode(payload.as_bytes())
        .map_err(|e| format!("皮肤 Base64 解码失败：{e}"))?;
    if bytes.len() > MAX_SKIN_BYTES {
        return Err("皮肤文件不能超过 24 KB".into());
    }
    Ok(bytes)
}

fn png_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("皮肤必须是 PNG 文件".into());
    }
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return Err("皮肤 PNG 缺少 IHDR 头".into());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    Ok((width, height))
}

fn validate_skin(bytes: &[u8]) -> Result<(), String> {
    let (width, height) = png_size(bytes)?;
    if !matches!((width, height), (64, 64) | (64, 32)) {
        return Err(format!(
            "皮肤尺寸必须是 64×64 或 64×32，当前是 {width}×{height}"
        ));
    }
    Ok(())
}

fn normalize_variant(variant: &str) -> Result<&'static str, String> {
    match variant.trim().to_ascii_lowercase().as_str() {
        "slim" => Ok("slim"),
        "classic" | "" => Ok("classic"),
        other => Err(format!("不支持的皮肤模型：{other}（只能是 classic 或 slim）")),
    }
}

async fn post_skin(
    client: &reqwest::Client,
    token: &str,
    bytes: Vec<u8>,
    variant: &'static str,
) -> Result<(), String> {
    let part = Part::bytes(bytes)
        .file_name("skin.png")
        .mime_str("image/png")
        .map_err(|e| format!("构造皮肤上传请求失败：{e}"))?;
    let form = Form::new().text("variant", variant).part("file", part);
    let resp = client
        .post(SKIN_URL)
        .bearer_auth(token)
        .multipart(form)
        .send()
        .await
        .map_err(|e| format!("上传皮肤失败：{e}"))?;
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("UNAUTHORIZED".into());
    }
    if !resp.status().is_success() {
        return Err(api_error(resp).await);
    }
    Ok(())
}

#[tauri::command]
pub async fn get_account_profile(account_id: String) -> Result<AccountProfile, String> {
    let account = microsoft_account(&account_id)?;
    let client = client()?;
    let profile = fetch_with_retry(&account, &client).await?;
    accounts::set_skin_url(&account.id, &profile.skin_url);
    accounts::set_cape_id(&account.id, &profile.cape_id);
    Ok(profile)
}

#[tauri::command]
pub async fn upload_account_skin(
    account_id: String,
    png_base64: String,
    variant: String,
) -> Result<AccountProfile, String> {
    let account = microsoft_account(&account_id)?;
    let bytes = decode_png(&png_base64)?;
    validate_skin(&bytes)?;
    let variant = normalize_variant(&variant)?;
    let client = client()?;
    let token = accounts::ensure_fresh_token(&account).await?;
    match post_skin(&client, &token, bytes.clone(), variant).await {
        Err(e) if e == "UNAUTHORIZED" => {
            let fresh = accounts::refresh_microsoft(&account).await?;
            post_skin(&client, &fresh.access_token, bytes, variant).await?;
        }
        other => other?,
    }
    crate::avatar::clear_cache(&account);
    let profile = fetch_with_retry(&account, &client).await?;
    accounts::set_skin_url(&account.id, &profile.skin_url);
    accounts::set_cape_id(&account.id, &profile.cape_id);
    Ok(profile)
}

#[tauri::command]
pub async fn reset_account_skin(account_id: String) -> Result<AccountProfile, String> {
    let account = microsoft_account(&account_id)?;
    let client = client()?;
    let token = accounts::ensure_fresh_token(&account).await?;
    let mut resp = client
        .delete(ACTIVE_SKIN_URL)
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|e| format!("恢复默认皮肤失败：{e}"))?;
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        let fresh = accounts::refresh_microsoft(&account).await?;
        resp = client
            .delete(ACTIVE_SKIN_URL)
            .bearer_auth(&fresh.access_token)
            .send()
            .await
            .map_err(|e| format!("恢复默认皮肤失败：{e}"))?;
    }
    if !resp.status().is_success() {
        return Err(api_error(resp).await);
    }
    crate::avatar::clear_cache(&account);
    let profile = fetch_with_retry(&account, &client).await?;
    accounts::set_skin_url(&account.id, &profile.skin_url);
    accounts::set_cape_id(&account.id, &profile.cape_id);
    Ok(profile)
}

#[tauri::command]
pub async fn set_account_cape(
    account_id: String,
    cape_id: Option<String>,
) -> Result<AccountProfile, String> {
    let account = microsoft_account(&account_id)?;
    let cape_id = cape_id.unwrap_or_default();
    let client = client()?;
    let token = accounts::ensure_fresh_token(&account).await?;
    let send = |token: String| {
        let client = client.clone();
        let cape_id = cape_id.clone();
        async move {
            let request = if cape_id.trim().is_empty() {
                client.delete(ACTIVE_CAPE_URL)
            } else {
                client
                    .put(ACTIVE_CAPE_URL)
                    .json(&serde_json::json!({ "capeId": cape_id }))
            };
            let resp = request
                .bearer_auth(token)
                .send()
                .await
                .map_err(|e| format!("设置披风失败：{e}"))?;
            if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
                return Err("UNAUTHORIZED".to_string());
            }
            if !resp.status().is_success() {
                return Err(api_error(resp).await);
            }
            Ok(())
        }
    };
    match send(token).await {
        Err(e) if e == "UNAUTHORIZED" => {
            let fresh = accounts::refresh_microsoft(&account).await?;
            send(fresh.access_token).await?;
        }
        other => other?,
    }
    let profile = fetch_with_retry(&account, &client).await?;
    accounts::set_skin_url(&account.id, &profile.skin_url);
    accounts::set_cape_id(&account.id, &profile.cape_id);
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes.extend_from_slice(&[0, 0, 0, 13]);
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes
    }

    #[test]
    fn accepts_modern_and_legacy_skin_sizes() {
        assert!(validate_skin(&png_header(64, 64)).is_ok());
        assert!(validate_skin(&png_header(64, 32)).is_ok());
    }

    #[test]
    fn rejects_wrong_size_and_non_png() {
        assert!(validate_skin(&png_header(128, 128)).is_err());
        assert!(validate_skin(b"not a png").is_err());
    }

    #[test]
    fn decodes_data_url_prefix() {
        let data = STANDARD.encode(png_header(64, 64));
        let decoded = decode_png(&format!("data:image/png;base64,{data}")).unwrap();
        assert_eq!(&decoded[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn parses_active_skin_and_cape() {
        let value = serde_json::json!({
            "name": "Steve",
            "skins": [
                {"state": "INACTIVE", "url": "http://textures.minecraft.net/skin/old", "variant": "classic"},
                {"state": "ACTIVE", "url": "http://textures.minecraft.net/skin/new", "variant": "SLIM"}
            ],
            "capes": [
                {"id": "cape-1", "state": "INACTIVE", "alias": "Migrator", "url": "http://textures.minecraft.net/cape/1"},
                {"id": "cape-2", "state": "ACTIVE", "alias": "Vanilla", "url": "http://textures.minecraft.net/cape/2"}
            ]
        });
        let profile = parse_profile(&value);
        assert_eq!(profile.skin_variant, "slim");
        assert!(profile.skin_url.starts_with("https://textures.minecraft.net/skin/new"));
        assert_eq!(profile.cape_id, "cape-2");
        assert_eq!(profile.capes.len(), 2);
        assert_eq!(profile.capes[1].alias, "Vanilla");
    }

    #[test]
    fn normalizes_variants() {
        assert_eq!(normalize_variant("slim").unwrap(), "slim");
        assert_eq!(normalize_variant("classic").unwrap(), "classic");
        assert!(normalize_variant("wide").is_err());
    }
}
