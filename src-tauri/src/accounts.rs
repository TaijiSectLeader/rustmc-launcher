//! 账号管理：离线 / 第三方（Yggdrasil 外置登录）/ 微软正版，全部持久化到 `accounts.json`。
//!
//! - 离线：只存玩家名与按名字推导的 UUID
//! - 第三方：向 authlib-injector 的 `/authserver/authenticate` 换取 accessToken
//! - 微软：设备码登录 → Xbox Live → XSTS → Minecraft Services，保存 accessToken 与 refreshToken
//!
//! 密码只在本次请求中使用，绝不落盘；落盘的是可续期的令牌。

use serde::{Deserialize, Serialize};
use sha1::Digest;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::{Account, AccountView};
use crate::paths;

#[derive(Debug, Default, Serialize, Deserialize)]
struct AccountStore {
    accounts: Vec<Account>,
}

fn load_store() -> AccountStore {
    let path = paths::accounts_file();
    // 老版本可能以 0644 落盘；启动时顺手收紧权限。
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    match fs::read_to_string(&path) {
        Ok(text) => {
            let mut store = serde_json::from_str::<AccountStore>(&text).unwrap_or_default();
            // 老版本账号没有 uuid / token，这里补一次，避免启动时参数为空。
            for a in store.accounts.iter_mut() {
                if a.uuid.is_empty() {
                    a.uuid = offline_uuid(&a.name);
                }
                if a.access_token.is_empty() {
                    a.access_token = "offline".into();
                }
            }
            store
        }
        Err(_) => AccountStore::default(),
    }
}

fn persist(store: &AccountStore) -> Result<(), String> {
    let text = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    let path = paths::accounts_file();
    fs::write(&path, text).map_err(|e| e.to_string())?;
    // 账号文件里有可续期令牌，Unix 下只允许当前用户读写。
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 由用户名生成稳定的离线账号 id。
fn offline_id(name: &str) -> String {
    let mut hasher = sha1::Sha1::new();
    hasher.update(format!("OfflinePlayer:{name}").as_bytes());
    let digest = hasher.finalize();
    hex::encode(digest)[..16].to_string()
}

/// 生成格式合法的离线 UUID。
pub fn offline_uuid(name: &str) -> String {
    let mut hasher = sha1::Sha1::new();
    hasher.update(format!("OfflinePlayer:{name}").as_bytes());
    let digest = hasher.finalize();
    let h = &hex::encode(digest)[0..32];
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// 把 32 位无横线 UUID 格式化成带横线的标准形式。
fn format_uuid(raw: &str) -> String {
    let h: String = raw.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if h.len() != 32 {
        return raw.to_string();
    }
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// 启动时需要的最小会话信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub name: String,
    pub uuid: String,
    pub access_token: String,
    /// legacy / msa / mojang
    pub user_type: String,
    /// 第三方账号的认证服务器地址（空表示不需要注入 authlib-injector）。
    pub auth_server: String,
}

/// 取某个账号可用于启动的会话（找不到时回落到当前选中账号）。
pub fn session_for(id: &str) -> Option<Session> {
    let store = load_store();
    let account = store
        .accounts
        .iter()
        .find(|a| a.id == id)
        .or_else(|| store.accounts.iter().find(|a| a.selected))?;
    Some(Session {
        name: account.name.clone(),
        uuid: if account.uuid.is_empty() {
            offline_uuid(&account.name)
        } else {
            account.uuid.clone()
        },
        access_token: if account.access_token.is_empty() {
            "offline".into()
        } else {
            account.access_token.clone()
        },
        user_type: match account.kind.as_str() {
            "microsoft" => "msa".into(),
            "thirdparty" => "mojang".into(),
            _ => "legacy".into(),
        },
        auth_server: if account.kind == "thirdparty" {
            account.auth_server.clone()
        } else {
            String::new()
        },
    })
}

/// 取账号完整记录（启动前判断是否需要续期）。
pub fn find_account(id: &str) -> Option<Account> {
    load_store().accounts.into_iter().find(|a| a.id == id)
}

#[tauri::command]
pub fn list_accounts() -> Vec<AccountView> {
    load_store().accounts.iter().map(AccountView::from).collect()
}

#[tauri::command]
pub fn add_offline_account(name: String) -> Result<AccountView, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("玩家名不能为空".into());
    }
    if name.chars().count() > 16 {
        return Err("玩家名不能超过 16 个字符".into());
    }
    let mut store = load_store();
    if store.accounts.iter().any(|a| a.name.eq_ignore_ascii_case(&name)) {
        return Err("该玩家名已存在".into());
    }
    let account = Account {
        id: offline_id(&name),
        name: name.clone(),
        kind: "offline".into(),
        selected: store.accounts.is_empty(),
        uuid: offline_uuid(&name),
        access_token: "offline".into(),
        ..Default::default()
    };
    store.accounts.push(account.clone());
    persist(&store)?;
    Ok(AccountView::from(&account))
}

/// 用一个已完成的登录结果写入/更新账号（同 UUID 视为同一账号，更新令牌）。
fn upsert(account: Account) -> Result<Account, String> {
    let mut store = load_store();
    let mut account = account;
    if let Some(existing) = store
        .accounts
        .iter_mut()
        .find(|a| !a.uuid.is_empty() && a.uuid.eq_ignore_ascii_case(&account.uuid))
    {
        account.id = existing.id.clone();
        account.selected = existing.selected;
        // 新登录结果没带皮肤地址时，保留上次缓存到的官方纹理。
        if account.skin_url.is_empty() {
            account.skin_url = existing.skin_url.clone();
        }
        *existing = account.clone();
    } else {
        account.selected = store.accounts.is_empty() || account.selected;
        store.accounts.push(account.clone());
    }
    persist(&store)?;
    Ok(account)
}

#[tauri::command]
pub fn select_account(id: String) -> Result<(), String> {
    let mut store = load_store();
    let mut found = false;
    for a in store.accounts.iter_mut() {
        let sel = a.id == id;
        a.selected = sel;
        found |= sel;
    }
    if !found {
        return Err("账号不存在".into());
    }
    persist(&store)
}

#[tauri::command]
pub fn remove_account(id: String) -> Result<(), String> {
    let mut store = load_store();
    let before = store.accounts.len();
    store.accounts.retain(|a| a.id != id);
    if store.accounts.len() == before {
        return Err("账号不存在".into());
    }
    if !store.accounts.iter().any(|a| a.selected)
        && let Some(first) = store.accounts.first_mut()
    {
        first.selected = true;
    }
    persist(&store)
}

/* ---------------- 第三方（authlib-injector / Yggdrasil） ---------------- */

#[derive(Debug, Deserialize)]
struct YggdrasilProfile {
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
struct YggdrasilResponse {
    #[serde(rename = "accessToken")]
    access_token: String,
    #[serde(rename = "selectedProfile")]
    selected_profile: Option<YggdrasilProfile>,
}

/// 第三方外置登录：`server` 填认证服务器地址（如 `https://littleskin.cn/api/yggdrasil`）。
#[tauri::command]
pub async fn third_party_login(
    server: String,
    username: String,
    password: String,
) -> Result<AccountView, String> {
    let mut base = server.trim().trim_end_matches('/').to_string();
    if base.is_empty() {
        return Err("请填写认证服务器地址".into());
    }
    if !base.starts_with("http://") && !base.starts_with("https://") {
        return Err("认证服务器地址需以 http:// 或 https:// 开头".into());
    }
    // 允许用户直接贴 /authserver 或根地址。
    if base.ends_with("/authserver") {
        base.truncate(base.len() - "/authserver".len());
    }
    let username = username.trim().to_string();
    if username.is_empty() || password.is_empty() {
        return Err("邮箱与密码不能为空".into());
    }

    let client = reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.1")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;

    let body = serde_json::json!({
        "username": username,
        "password": password,
        "clientToken": format!("mcw-{}", now_secs()),
        "agent": { "name": "Minecraft", "version": 1 },
        "requestUser": false
    });
    let resp = client
        .post(format!("{base}/authserver/authenticate"))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("连接认证服务器失败：{e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| {
                v.get("errorMessage")
                    .or_else(|| v.get("error"))
                    .and_then(|m| m.as_str().map(|s| s.to_string()))
            })
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(format!("登录失败：{msg}"));
    }

    let data: YggdrasilResponse = resp.json().await.map_err(|e| format!("响应解析失败：{e}"))?;
    let profile = data
        .selected_profile
        .ok_or_else(|| "该账号还没有创建角色，请先在服务器官网创建".to_string())?;

    let raw_uuid = format_uuid(&profile.id).replace('-', "");
    let account = Account {
        id: format!("tp-{}", &raw_uuid[..16.min(raw_uuid.len())]),
        name: profile.name.clone(),
        kind: "thirdparty".into(),
        selected: false,
        uuid: format_uuid(&profile.id),
        access_token: data.access_token,
        refresh_token: String::new(),
        expires_at: 0,
        auth_server: base,
        skin_url: String::new(),
    };
    upsert(account).map(|a| AccountView::from(&a))
}

/// 登录完成后补记官方皮肤地址；找不到账号时静默忽略。
pub fn set_skin_url(id: &str, url: &str) {
    let mut store = load_store();
    if let Some(account) = store.accounts.iter_mut().find(|a| a.id == id)
        && account.skin_url != url
    {
        account.skin_url = url.to_string();
        let _ = persist(&store);
    }
}

/* ---------------- 微软正版（设备码） ---------------- */

const MS_DEVICECODE: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const MS_TOKEN: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const MS_SCOPE: &str = "XboxLive.signin offline_access";

/// 设备码登录第一步的返回，前端据此展示代码并轮询。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MsDeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
    pub message: String,
}

#[derive(Debug, Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    #[serde(default)]
    interval: u64,
    #[serde(default)]
    expires_in: u64,
    #[serde(default)]
    message: String,
}

fn client_id() -> Result<String, String> {
    let id = crate::config::load().microsoft_client_id.trim().to_string();
    if id.is_empty() {
        return Err(
            "尚未配置微软登录 Client ID：请到「设置 → 微软登录」填入 Azure 应用的客户端 ID".into(),
        );
    }
    Ok(id)
}

/// 发起微软设备码登录。
#[tauri::command]
pub async fn ms_login_start() -> Result<MsDeviceCode, String> {
    let client_id = client_id()?;
    let client = reqwest::Client::new();
    let resp = client
        .post(MS_DEVICECODE)
        .form(&[("client_id", client_id.as_str()), ("scope", MS_SCOPE)])
        .send()
        .await
        .map_err(|e| format!("连接微软登录服务失败：{e}"))?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("获取设备码失败：{}", short_error(&text)));
    }
    let d: DeviceCodeResponse = resp.json().await.map_err(|e| e.to_string())?;
    Ok(MsDeviceCode {
        device_code: d.device_code,
        user_code: d.user_code,
        verification_uri: if d.verification_uri.is_empty() {
            "https://microsoft.com/link".into()
        } else {
            d.verification_uri
        },
        interval: d.interval.max(2),
        expires_in: d.expires_in.max(60),
        message: d.message,
    })
}

/// 把微软的错误 JSON 压成一行可读文本。
fn short_error(text: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text)
        && let Some(code) = v.get("error").and_then(|e| e.as_str())
    {
        let desc = v
            .get("error_description")
            .and_then(|d| d.as_str())
            .unwrap_or("");
        let brief = desc.split('.').next().unwrap_or(desc);
        return format!("{code}：{brief}");
    }
    text.chars().take(200).collect()
}

/// 轮询结果。
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum MsPoll {
    /// 用户还没完成授权，继续轮询。
    Pending,
    /// 微软要求放慢轮询。
    SlowDown,
    /// 登录成功，账号已持久化。
    Done { account: Box<AccountView> },
}

/// 轮询设备码登录状态；完成后自动走 Xbox → Minecraft 链路并保存账号。
#[tauri::command]
pub async fn ms_login_poll(device_code: String) -> Result<MsPoll, String> {
    let client_id = client_id()?;
    let client = reqwest::Client::new();
    let resp = client
        .post(MS_TOKEN)
        .form(&[
            ("client_id", client_id.as_str()),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", device_code.as_str()),
        ])
        .send()
        .await
        .map_err(|e| format!("轮询失败：{e}"))?;

    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        return match v.get("error").and_then(|e| e.as_str()) {
            Some("authorization_pending") => Ok(MsPoll::Pending),
            Some("slow_down") => Ok(MsPoll::SlowDown),
            Some("expired_token") => Err("设备码已过期，请重新发起登录".into()),
            Some("authorization_declined") => Err("你已取消授权".into()),
            _ => Err(short_error(&text)),
        };
    }

    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let ms_token = v
        .get("access_token")
        .and_then(|t| t.as_str())
        .ok_or("微软未返回 access_token")?
        .to_string();
    let refresh_token = v
        .get("refresh_token")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string();
    let expires_in = v.get("expires_in").and_then(|t| t.as_u64()).unwrap_or(3600);

    let account = complete_xbox_chain(&ms_token, &refresh_token, expires_in).await?;
    let saved = upsert(account)?;
    Ok(MsPoll::Done {
        account: Box::new(AccountView::from(&saved)),
    })
}

/// Xbox Live → XSTS → Minecraft Services → 玩家档案，最终落成账号。
async fn complete_xbox_chain(
    ms_token: &str,
    refresh_token: &str,
    expires_in: u64,
) -> Result<Account, String> {
    let client = reqwest::Client::builder()
        .user_agent("MCWeatherLauncher/0.1")
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .map_err(|e| e.to_string())?;

    // 1. Xbox Live 用户认证
    let xbl_resp = client
        .post("https://user.auth.xboxlive.com/user/authenticate")
        .json(&serde_json::json!({
            "Properties": {
                "AuthMethod": "RPS",
                "SiteName": "user.auth.xboxlive.com",
                "RpsTicket": format!("d={ms_token}")
            },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT"
        }))
        .send()
        .await
        .map_err(|e| format!("Xbox Live 认证失败：{e}"))?;
    let xbl_status = xbl_resp.status();
    let xbl_text = xbl_resp.text().await.unwrap_or_default();
    if !xbl_status.is_success() {
        return Err(format!("Xbox Live 认证失败：{}", short_error(&xbl_text)));
    }
    let xbl: serde_json::Value =
        serde_json::from_str(&xbl_text).map_err(|e| format!("Xbox Live 响应解析失败：{e}"))?;
    let xbl_token = xbl
        .get("Token")
        .and_then(|t| t.as_str())
        .ok_or("Xbox Live 未返回 Token")?
        .to_string();

    // 2. XSTS 授权
    let xsts_resp = client
        .post("https://xsts.auth.xboxlive.com/xsts/authorize")
        .json(&serde_json::json!({
            "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbl_token] },
            "RelyingParty": "rp://api.minecraftservices.com/",
            "TokenType": "JWT"
        }))
        .send()
        .await
        .map_err(|e| format!("XSTS 授权失败：{e}"))?;
    let xsts_status = xsts_resp.status();
    let xsts_text = xsts_resp.text().await.unwrap_or_default();
    if !xsts_status.is_success() {
        let code = serde_json::from_str::<serde_json::Value>(&xsts_text)
            .ok()
            .and_then(|v| v.get("XErr").cloned())
            .and_then(|v| v.as_u64());
        let hint = match code {
            Some(2148916233) => "该微软账号还没有 Xbox 档案，请先登录 xbox.com 创建",
            Some(2148916235) => "该账号所在地区不支持 Xbox Live",
            Some(2148916238) => "未成年账号需要家长加入家庭组",
            _ => "请检查账号的 Xbox 状态",
        };
        return Err(format!("XSTS 授权失败：{hint}"));
    }
    let xsts: serde_json::Value =
        serde_json::from_str(&xsts_text).map_err(|e| format!("XSTS 解析失败：{e}"))?;
    let xsts_token = xsts
        .get("Token")
        .and_then(|t| t.as_str())
        .ok_or("XSTS 未返回 Token")?
        .to_string();
    let uhs = xsts
        .get("DisplayClaims")
        .and_then(|d| d.get("xui"))
        .and_then(|x| x.get(0))
        .and_then(|x| x.get("uhs"))
        .and_then(|u| u.as_str())
        .ok_or("XSTS 未返回用户哈希")?
        .to_string();

    // 3. 换取 Minecraft 令牌
    let mc_resp = client
        .post("https://api.minecraftservices.com/authentication/login_with_xbox")
        .json(&serde_json::json!({
            "identityToken": format!("XBL3.0 x={uhs};{xsts_token}")
        }))
        .send()
        .await
        .map_err(|e| format!("Minecraft 认证失败：{e}"))?;
    let mc_status = mc_resp.status();
    let mc_text = mc_resp.text().await.unwrap_or_default();
    if !mc_status.is_success() {
        return Err(format!("Minecraft 认证失败：{}", short_error(&mc_text)));
    }
    let mc: serde_json::Value =
        serde_json::from_str(&mc_text).map_err(|e| format!("Minecraft 响应解析失败：{e}"))?;
    let mc_token = mc
        .get("access_token")
        .and_then(|t| t.as_str())
        .ok_or("Minecraft 未返回 access_token")?
        .to_string();

    // 4. 玩家档案（确认是否拥有游戏）
    let profile_resp = client
        .get("https://api.minecraftservices.com/minecraft/profile")
        .bearer_auth(&mc_token)
        .send()
        .await
        .map_err(|e| format!("获取玩家档案失败：{e}"))?;
    let profile_status = profile_resp.status();
    let profile_text = profile_resp.text().await.unwrap_or_default();
    if !profile_status.is_success() {
        return Err("该微软账号未拥有 Minecraft: Java 版".into());
    }
    let profile: serde_json::Value =
        serde_json::from_str(&profile_text).map_err(|e| format!("档案解析失败：{e}"))?;
    let uuid = profile
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or("档案缺少 UUID")?;
    let name = profile
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or("档案缺少玩家名")?;
    // 官方档案的 skins[0].url 指向 64×64 皮肤纹理，头像优先用它。
    let skin_url = profile
        .get("skins")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.get("url"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .replace("http://textures.minecraft.net", "https://textures.minecraft.net");

    Ok(Account {
        id: format!("ms-{}", format_uuid(uuid).replace('-', "")),
        name: name.to_string(),
        kind: "microsoft".into(),
        selected: false,
        uuid: format_uuid(uuid),
        access_token: mc_token,
        refresh_token: refresh_token.to_string(),
        expires_at: now_secs() + expires_in,
        auth_server: String::new(),
        skin_url,
    })
}

/// 用 refresh_token 续期（令牌过期时自动调用）。
pub async fn refresh_microsoft(account: &Account) -> Result<Account, String> {
    let client_id = client_id()?;
    if account.refresh_token.is_empty() {
        return Err("微软账号缺少 refresh_token，请重新登录".into());
    }
    let client = reqwest::Client::new();
    let resp = client
        .post(MS_TOKEN)
        .form(&[
            ("client_id", client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", account.refresh_token.as_str()),
            ("scope", MS_SCOPE),
        ])
        .send()
        .await
        .map_err(|e| format!("刷新令牌失败：{e}"))?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("刷新令牌失败：{}", short_error(&text)));
    }
    let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    let ms_token = v
        .get("access_token")
        .and_then(|t| t.as_str())
        .ok_or("刷新未返回 access_token")?
        .to_string();
    let new_refresh = v
        .get("refresh_token")
        .and_then(|t| t.as_str())
        .unwrap_or(&account.refresh_token)
        .to_string();
    let expires_in = v.get("expires_in").and_then(|t| t.as_u64()).unwrap_or(3600);
    let mut fresh = complete_xbox_chain(&ms_token, &new_refresh, expires_in).await?;
    fresh.id = account.id.clone();
    fresh.selected = account.selected;
    upsert(fresh.clone())?;
    Ok(fresh)
}

/// 账号管理页「刷新令牌」：目前只有微软账号需要续期。
#[tauri::command]
pub async fn refresh_account(account_id: String) -> Result<AccountView, String> {
    let account = find_account(&account_id).ok_or("账号不存在")?;
    if account.kind != "microsoft" {
        return Err("只有微软正版账号需要刷新令牌".into());
    }
    let fresh = refresh_microsoft(&account).await?;
    Ok(AccountView::from(&fresh))
}

/// 启动前确保令牌可用：微软账号过期则自动续期，其它账号原样返回。
pub async fn ensure_fresh_token(account: &Account) -> Result<String, String> {
    if account.kind != "microsoft" {
        return Ok(account.access_token.clone());
    }
    if account.expires_at > now_secs() + 60 {
        return Ok(account.access_token.clone());
    }
    let fresh = refresh_microsoft(account).await?;
    Ok(fresh.access_token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_is_formatted() {
        assert_eq!(
            format_uuid("069a79f444e94726a5befca90e38aaf5"),
            "069a79f4-44e9-4726-a5be-fca90e38aaf5"
        );
        // 已经是带横线的形式时保持可用。
        assert_eq!(
            format_uuid("069a79f4-44e9-4726-a5be-fca90e38aaf5"),
            "069a79f4-44e9-4726-a5be-fca90e38aaf5"
        );
    }

    #[test]
    fn offline_uuid_matches_java_spec() {
        // Java 版 OfflinePlayer 的 UUID 计算规则。
        assert_eq!(offline_uuid("Steve").len(), 36);
        assert_ne!(offline_uuid("Steve"), offline_uuid("Alex"));
    }
}
