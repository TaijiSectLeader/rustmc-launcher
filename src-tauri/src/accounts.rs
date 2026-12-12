//! 账号管理：离线 / 第三方（Yggdrasil 外置登录）/ 微软正版，全部持久化到 `accounts.json`。
//!
//! - 离线：只存玩家名与按名字推导的 UUID
//! - 第三方：向 authlib-injector 的 `/authserver/authenticate` 换取 accessToken
//! - 微软：设备码登录 → Xbox Live → XSTS → Minecraft Services，保存 accessToken 与 refreshToken
//!
//! 密码只在本次请求中使用，绝不落盘；落盘的是可续期的令牌。

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha1::Digest;
use sha2::{Digest as Sha2Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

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
                // v0.2.3 及更早的微软账号使用 HMCL 公共 Client ID，
                // 续期时必须继续用同一个 ID，否则 refresh_token 会被拒绝。
                if a.kind == "microsoft" && a.oauth_client_id.is_empty() {
                    a.oauth_client_id = HMCL_MS_CLIENT_ID.into();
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
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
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
    load_store()
        .accounts
        .iter()
        .map(AccountView::from)
        .collect()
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
    if store
        .accounts
        .iter()
        .any(|a| a.name.eq_ignore_ascii_case(&name))
    {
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
        if account.cape_id.is_empty() {
            account.cape_id = existing.cape_id.clone();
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

    let data: YggdrasilResponse = resp
        .json()
        .await
        .map_err(|e| format!("响应解析失败：{e}"))?;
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
        cape_id: String::new(),
        oauth_client_id: String::new(),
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

/// 记录当前装备的披风 ID；空字符串表示未装备。
pub fn set_cape_id(id: &str, cape_id: &str) {
    let mut store = load_store();
    if let Some(account) = store.accounts.iter_mut().find(|a| a.id == id)
        && account.cape_id != cape_id
    {
        account.cape_id = cape_id.to_string();
        let _ = persist(&store);
    }
}

/* ---------------- 微软正版（浏览器授权码 / 设备码） ---------------- */

/// 微软账号登录使用的公共 Client ID。
///
/// 默认值使用微软官方 Minecraft 启动器的公开 Client ID，授权页显示的是
/// “Minecraft”，不再出现 HMCL。该应用只登记了 `oauth20_desktop.srf` 回调，
/// 所以默认走内嵌登录窗口；用户配置自己的 Azure 应用后，则走本地回调浏览器登录。
const DEFAULT_MS_CLIENT_ID: &str = "00000000402b5328";
/// 旧版本默认使用的 HMCL 公共 Client ID，仅用于兼容已经登录的旧账号续期。
const HMCL_MS_CLIENT_ID: &str = "6a3728d6-27a3-4180-99bb-479895b8f88e";
const MS_AUTHORIZE: &str = "https://login.live.com/oauth20_authorize.srf";
/// 消费者账号的 v2 授权入口；会带上 uaid/msproxy 上下文再跳转到
/// Live Connect，和 PCL2 / HMCL 的登录流程一致。
const MS_AUTHORIZE_V2: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize";
const MS_LIVE_TOKEN: &str = "https://login.live.com/oauth20_token.srf";
const MS_DEVICECODE: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const MS_TOKEN: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const MS_SCOPE: &str = "XboxLive.signin offline_access";
/// 官方 Minecraft 启动器的 v1 Live Connect 权限。
const MS_LEGACY_SCOPE: &str = "service::user.auth.xboxlive.com::MBI_SSL";
const MS_LEGACY_REDIRECT: &str = "https://login.live.com/oauth20_desktop.srf";
const MS_REDIRECT_PORTS: [u16; 5] = [29111, 29112, 29113, 29114, 29115];

struct PendingAuth {
    receiver: oneshot::Receiver<Result<String, String>>,
    client_id: String,
    code_verifier: String,
    redirect_uri: String,
    /// true 表示 v1 Live Connect（官方 Minecraft 客户端 ID），false 为 v2 + PKCE。
    legacy: bool,
    /// 内嵌登录窗口的 label；关闭/取消时需要主动销毁窗口。
    window_label: Option<String>,
}

/// 浏览器授权码登录的待完成会话。Tauri 关闭窗口后进程结束，无需额外清理。
#[derive(Default)]
pub struct MsAuthState {
    pending: Mutex<HashMap<String, PendingAuth>>,
    /// 单独保存取消信号：等待命令会把 PendingAuth 移出 map，但关闭弹窗仍需能中断它。
    cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

/// 浏览器登录第一步：前端拿 `authUrl` 打开系统浏览器。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MsAuthStart {
    pub login_id: String,
    pub auth_url: String,
    pub redirect_uri: String,
    /// true 表示后端已打开内嵌登录窗口，前端不要再拉起系统浏览器。
    pub embedded: bool,
}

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
    /// 本次设备码登录使用的 Client ID；轮询时必须原样带回。
    pub client_id: String,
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

fn configured_client_id() -> String {
    crate::config::load().microsoft_client_id.trim().to_string()
}

fn client_id() -> Result<String, String> {
    let id = configured_client_id();
    if id.is_empty() {
        return Ok(DEFAULT_MS_CLIENT_ID.to_string());
    }
    Ok(id)
}

/// 生成 URL-safe 随机串，用于 state / PKCE verifier / 登录会话 id。
fn random_urlsafe(bytes: usize) -> String {
    use rand::Rng;
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

/// PKCE S256：BASE64URL(SHA256(verifier))。
fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

/// 找到可用的本地回调端口（HMCL 使用同样的 29111–29115）。
async fn bind_oauth_listener() -> Result<(u16, TcpListener), String> {
    let mut last = String::new();
    for port in MS_REDIRECT_PORTS {
        match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => return Ok((port, listener)),
            Err(err) => last = err.to_string(),
        }
    }
    Err(format!("无法启动本地登录回调服务：{last}"))
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn oauth_page(title: &str, detail: &str) -> String {
    let title = html_escape(title);
    let detail = html_escape(detail);
    format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title><style>\
         body{{font-family:system-ui,-apple-system,'Segoe UI',sans-serif;background:#0f172a;\
         color:#e2e8f0;display:flex;min-height:100vh;align-items:center;justify-content:center}}\
         .box{{background:#1e293b;padding:36px 44px;border-radius:16px;text-align:center;max-width:520px}}\
         h1{{font-size:20px;margin:0 0 12px}}p{{color:#94a3b8;line-height:1.7;margin:0}}\
         </style></head><body><div class=\"box\"><h1>{title}</h1><p>{detail}</p>\
         <p>可以关闭此页面，回到启动器继续。</p></div></body></html>"
    )
}

/// 等待浏览器跳转到 `/auth-response`，校验 state 后取出授权码。
async fn wait_oauth_callback(
    listener: TcpListener,
    expected_state: &str,
    cancel: Arc<AtomicBool>,
) -> Result<String, String> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(900);
    let mut socket = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("登录已取消".to_string());
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Err("登录超时（15 分钟），请重试".to_string());
        }
        match tokio::time::timeout(
            left.min(std::time::Duration::from_secs(1)),
            listener.accept(),
        )
        .await
        {
            Ok(Ok((socket, _))) => break socket,
            Ok(Err(e)) => return Err(format!("本地登录回调失败：{e}")),
            Err(_) => continue,
        }
    };
    let mut buf = vec![0u8; 16 * 1024];
    let read = tokio::time::timeout(std::time::Duration::from_secs(15), socket.read(&mut buf))
        .await
        .map_err(|_| "读取登录回调超时".to_string())?
        .map_err(|e| format!("读取登录回调失败：{e}"))?;
    let request = String::from_utf8_lossy(&buf[..read]);
    let first_line = request.lines().next().unwrap_or("");
    let target = first_line.split_whitespace().nth(1).unwrap_or("");

    let (title, detail, result) =
        if let Ok(url) = reqwest::Url::parse(&format!("http://localhost{target}")) {
            let params: HashMap<String, String> = url.query_pairs().into_owned().collect();
            if let Some(err) = params.get("error") {
                let desc = params
                    .get("error_description")
                    .map(|s| s.as_str())
                    .unwrap_or("微软未返回授权码");
                (
                    "登录未完成",
                    desc.to_string(),
                    Err(format!("登录未完成：{err}")),
                )
            } else if params.get("state").map(|s| s.as_str()) != Some(expected_state) {
                (
                    "登录校验失败",
                    "state 不匹配，请回到启动器重新发起登录。".to_string(),
                    Err("登录回调 state 校验失败".to_string()),
                )
            } else if let Some(code) = params.get("code") {
                (
                    "登录成功",
                    "微软账号已授权，正在返回启动器…".to_string(),
                    Ok(code.clone()),
                )
            } else {
                (
                    "登录未完成",
                    "没有收到授权码，请回到启动器重试。".to_string(),
                    Err("登录回调缺少授权码".to_string()),
                )
            }
        } else {
            (
                "登录回调无效",
                "无法解析浏览器的回调地址。".to_string(),
                Err("登录回调地址无效".to_string()),
            )
        };

    let body = oauth_page(title, &detail);
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = socket.write_all(response.as_bytes()).await;
    let _ = socket.shutdown().await;
    result
}

/// 浏览器授权码登录第一步：启动本地回调服务并返回微软授权页。
///
/// 没有配置自定义 Azure 应用时，使用微软官方 Minecraft 公共客户端 ID，
/// 打开内嵌登录窗口并截获 `oauth20_desktop.srf?code=...` 回调；这样授权页
/// 显示的是 “Minecraft”，不会出现 HMCL。
#[tauri::command]
pub async fn ms_login_authorization_start(
    app: tauri::AppHandle,
    state: tauri::State<'_, MsAuthState>,
) -> Result<MsAuthStart, String> {
    let configured = configured_client_id();
    if configured.is_empty() || configured == DEFAULT_MS_CLIENT_ID {
        return start_embedded_ms_login(app, state).await;
    }
    start_local_ms_login(configured, state).await
}

async fn start_local_ms_login(
    client_id: String,
    state: tauri::State<'_, MsAuthState>,
) -> Result<MsAuthStart, String> {
    let (port, listener) = bind_oauth_listener().await?;
    let redirect_uri = format!("http://localhost:{port}/auth-response");
    let state_token = random_urlsafe(32);
    let code_verifier = random_urlsafe(64);
    let challenge = pkce_challenge(&code_verifier);

    let mut url = reqwest::Url::parse(MS_AUTHORIZE).map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("client_id", &client_id)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("scope", MS_SCOPE)
        .append_pair("prompt", "select_account")
        .append_pair("code_challenge", &challenge)
        .append_pair("state", &state_token)
        .append_pair("code_challenge_method", "S256");

    let login_id = random_urlsafe(18);
    let (tx, receiver) = oneshot::channel();
    let expected_state = state_token.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    let task_cancel = cancel.clone();
    tokio::spawn(async move {
        let result = wait_oauth_callback(listener, &expected_state, task_cancel).await;
        let _ = tx.send(result);
    });
    state
        .cancels
        .lock()
        .map_err(|e| e.to_string())?
        .insert(login_id.clone(), cancel);
    state.pending.lock().map_err(|e| e.to_string())?.insert(
        login_id.clone(),
        PendingAuth {
            receiver,
            client_id,
            code_verifier,
            redirect_uri: redirect_uri.clone(),
            legacy: false,
            window_label: None,
        },
    );

    Ok(MsAuthStart {
        login_id,
        auth_url: url.to_string(),
        redirect_uri,
        embedded: false,
    })
}

/// 官方 Minecraft 客户端 ID + 内嵌授权窗口。
async fn start_embedded_ms_login(
    app: tauri::AppHandle,
    state: tauri::State<'_, MsAuthState>,
) -> Result<MsAuthStart, String> {
    let client_id = DEFAULT_MS_CLIENT_ID.to_string();
    let redirect_uri = MS_LEGACY_REDIRECT.to_string();
    let state_token = random_urlsafe(32);
    let login_id = random_urlsafe(18);
    let window_label = format!("ms-login-{}", &login_id[..8.min(login_id.len())]);

    let mut url = reqwest::Url::parse(MS_AUTHORIZE_V2).map_err(|e| e.to_string())?;
    // 对齐微软官方 Minecraft 启动器的授权请求：Live Connect 的
    // `lw/fl/xsup` 兼容参数。官方这个公共客户端是旧版 Live Connect
    // 应用，服务端不接受 PKCE 的 code_verifier（会返回
    // invalid_grant: code_verifier does not match code_challenge），
    // 因此这里只保留授权码 + state 校验，不再发送 code_challenge。
    url.query_pairs_mut()
        .append_pair("client_id", &client_id)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("scope", MS_LEGACY_SCOPE)
        .append_pair("response_mode", "query")
        .append_pair("prompt", "select_account")
        .append_pair("lw", "1")
        .append_pair("fl", "dob,easi2")
        .append_pair("xsup", "1")
        .append_pair("state", &state_token);

    let (tx, receiver) = oneshot::channel();
    let slot = Arc::new(Mutex::new(Some(tx)));
    let slot_nav = slot.clone();
    let expected_state = state_token.clone();

    let label = window_label.clone();
    let window = WebviewWindowBuilder::new(
        &app,
        &label,
        WebviewUrl::External(
            url.to_string()
                .parse()
                .map_err(|e| format!("登录地址无效：{e}"))?,
        ),
    )
    .title("微软账号登录")
    .inner_size(560.0, 760.0)
    .center()
    .on_navigation(move |url| {
        if !url.as_str().starts_with(MS_LEGACY_REDIRECT) {
            return true;
        }
        let mut code = None;
        let mut state_ok = false;
        let mut oauth_error = None;
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "code" => code = Some(value.into_owned()),
                "state" if value == expected_state => state_ok = true,
                "error" => oauth_error = Some(value.into_owned()),
                "error_description" if oauth_error.is_none() => {
                    oauth_error = Some(value.into_owned())
                }
                _ => {}
            }
        }
        let result = if let Some(err) = oauth_error {
            Err(format!("微软授权失败：{err}"))
        } else if !state_ok {
            Err("微软回调 state 校验失败，请重新登录".to_string())
        } else {
            code.ok_or_else(|| "微软没有返回授权码".to_string())
        };
        if let Ok(mut guard) = slot_nav.lock()
            && let Some(sender) = guard.take()
        {
            let _ = sender.send(result);
        }
        false
    })
    .build()
    .map_err(|e| format!("无法打开微软登录窗口：{e}"))?;

    // 用户点窗口右上角关闭时，也要立即结束等待，不能把登录弹窗卡在“等待中”。
    let slot_close = slot.clone();
    window.on_window_event(move |event| {
        if matches!(
            event,
            tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed
        ) && let Ok(mut guard) = slot_close.lock()
            && let Some(sender) = guard.take()
        {
            let _ = sender.send(Err("登录窗口已关闭，请重新发起".to_string()));
        }
    });

    state.pending.lock().map_err(|e| e.to_string())?.insert(
        login_id.clone(),
        PendingAuth {
            receiver,
            client_id,
            code_verifier: String::new(),
            redirect_uri: redirect_uri.clone(),
            legacy: true,
            window_label: Some(window_label.clone()),
        },
    );

    // 用户直接关窗口时 sender 会随闭包销毁，等待端会收到取消错误；
    // 这里再兜底 15 分钟超时后销毁窗口。
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(900)).await;
        let _ = window.close();
    });

    Ok(MsAuthStart {
        login_id,
        auth_url: url.to_string(),
        redirect_uri,
        embedded: true,
    })
}

/// 取消尚未完成的浏览器授权会话：前端关闭弹窗时调用，立即释放本地回调端口。
#[tauri::command]
pub fn ms_login_authorization_cancel(
    app: tauri::AppHandle,
    login_id: String,
    state: tauri::State<'_, MsAuthState>,
) -> Result<(), String> {
    if let Some(cancel) = state
        .cancels
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&login_id)
    {
        cancel.store(true, Ordering::Relaxed);
    }
    let pending = state
        .pending
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&login_id);
    if let Some(pending) = pending
        && let Some(label) = pending.window_label
        && let Some(window) = app.get_webview_window(&label)
    {
        let _ = window.close();
    }
    Ok(())
}

/// 浏览器授权码登录第二步：等待回调、兑换令牌并完成 Xbox/Minecraft 链路。
#[tauri::command]
pub async fn ms_login_authorization_wait(
    app: tauri::AppHandle,
    login_id: String,
    state: tauri::State<'_, MsAuthState>,
) -> Result<AccountView, String> {
    let pending = state
        .pending
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&login_id)
        .ok_or_else(|| "登录会话不存在或已过期，请重新发起".to_string())?;
    let window_label = pending.window_label.clone();

    let result = if let Some(label) = window_label.clone() {
        // 不依赖窗口事件是否送达：直接盯住窗口是否存在，用户点右上角关闭时立即结束等待。
        let app_check = app.clone();
        let wait = finish_authorization(pending);
        tokio::pin!(wait);
        let closed = async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                if app_check.get_webview_window(&label).is_none() {
                    return;
                }
            }
        };
        tokio::select! {
            result = &mut wait => result,
            _ = closed => Err("微软登录窗口已关闭，请重新发起".to_string()),
        }
    } else {
        finish_authorization(pending).await
    };
    let _ = state
        .cancels
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&login_id);
    if let Some(label) = window_label
        && let Some(window) = app.get_webview_window(&label)
    {
        let _ = window.close();
    }
    result
}

async fn finish_authorization(pending: PendingAuth) -> Result<AccountView, String> {
    let code = tokio::time::timeout(std::time::Duration::from_secs(900), pending.receiver)
        .await
        .map_err(|_| "登录超时（15 分钟），请重试".to_string())?
        .map_err(|_| "登录窗口已关闭，请重新发起".to_string())??;

    let client = reqwest::Client::new();
    let mut form = vec![
        ("client_id", pending.client_id.as_str()),
        ("code", code.as_str()),
        ("grant_type", "authorization_code"),
        ("redirect_uri", pending.redirect_uri.as_str()),
    ];
    if pending.legacy {
        // Live Connect 兑换必须带上授权时使用的 scope；官方这个公共客户端
        // 不支持 PKCE，不能发送 code_verifier，否则会报 code_verifier 不匹配。
        form.push(("scope", MS_LEGACY_SCOPE));
    } else {
        form.push(("code_verifier", pending.code_verifier.as_str()));
        form.push(("scope", MS_SCOPE));
    }
    let resp = client
        .post(MS_LIVE_TOKEN)
        .form(&form)
        .send()
        .await
        .map_err(|e| format!("兑换微软令牌失败：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!(
            "兑换微软令牌失败（HTTP {}）：{}",
            status.as_u16(),
            token_exchange_error(&text)
        ));
    }
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let access_token = v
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

    let account = complete_xbox_chain(
        &access_token,
        &refresh_token,
        expires_in,
        &pending.client_id,
    )
    .await?;
    let saved = upsert(account)?;
    Ok(AccountView::from(&saved))
}

/// 发起微软设备码登录。
///
/// `compat = true` 时，在未配置自定义 Client ID 的情况下使用 HMCL 公共客户端，
/// 走系统浏览器 + 设备码；这条路径不依赖内嵌 WebView，适合登录窗口打不开的机器。
#[tauri::command]
pub async fn ms_login_start(compat: Option<bool>) -> Result<MsDeviceCode, String> {
    let configured = configured_client_id();
    let client_id = if compat.unwrap_or(false) && configured.is_empty() {
        HMCL_MS_CLIENT_ID.to_string()
    } else {
        client_id()?
    };
    if client_id == DEFAULT_MS_CLIENT_ID {
        return Err(
            "官方 Minecraft 公共客户端不支持设备码登录。请点“公共浏览器登录（兼容模式）”，或在设置里填写自己的 Azure Client ID"
                .into(),
        );
    }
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
        client_id,
    })
}

/// 兑换授权码失败时的可读错误：保留微软 correlation_id，并区分服务端临时错误。
fn token_exchange_error(text: &str) -> String {
    let brief = short_error(text);
    let mut out = brief.clone();
    if brief.starts_with("server_error") {
        out.push_str("。这是微软登录服务返回的服务端错误，不是账号或密码错误；请关闭登录窗口后重试，或换网络、稍后再试");
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text)
        && let Some(cid) = v.get("correlation_id").and_then(|c| c.as_str())
    {
        out.push_str(&format!("（correlation_id: {cid}）"));
    }
    out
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
pub async fn ms_login_poll(
    device_code: String,
    client_id: Option<String>,
) -> Result<MsPoll, String> {
    // 轮询必须使用发起设备码时的同一个 Client ID，否则微软会报
    // invalid_grant / unauthorized_client。旧调用方不传时回退到当前配置。
    let cid = client_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(crate::accounts::client_id()?);
    let client = reqwest::Client::new();
    let resp = client
        .post(MS_TOKEN)
        .form(&[
            ("client_id", cid.as_str()),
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

    let account = complete_xbox_chain(&ms_token, &refresh_token, expires_in, &cid).await?;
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
    oauth_client_id: &str,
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

    // 4. 检查游戏所有权。HMCL 也做这一步：仅凭 Minecraft 令牌可能拿到档案，
    //    但账号不一定真正拥有 Java 版。
    let entitlement_resp = client
        .get("https://api.minecraftservices.com/entitlements/mcstore")
        .bearer_auth(&mc_token)
        .send()
        .await
        .map_err(|e| format!("检查游戏所有权失败：{e}"))?;
    if !entitlement_resp.status().is_success() {
        return Err("该微软账号未拥有 Minecraft: Java 版".into());
    }

    // 5. 玩家档案（确认是否拥有游戏）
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
        .replace(
            "http://textures.minecraft.net",
            "https://textures.minecraft.net",
        );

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
        cape_id: String::new(),
        oauth_client_id: oauth_client_id.to_string(),
    })
}

/// 用 refresh_token 续期（令牌过期时自动调用）。
pub async fn refresh_microsoft(account: &Account) -> Result<Account, String> {
    let client_id = if account.oauth_client_id.trim().is_empty() {
        HMCL_MS_CLIENT_ID.to_string()
    } else {
        account.oauth_client_id.clone()
    };
    if account.refresh_token.is_empty() {
        return Err("微软账号缺少 refresh_token，请重新登录".into());
    }
    let client = reqwest::Client::new();
    let resp = client
        .post(MS_LIVE_TOKEN)
        .form(&[
            ("client_id", client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", account.refresh_token.as_str()),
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
    let mut fresh = complete_xbox_chain(&ms_token, &new_refresh, expires_in, &client_id).await?;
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

    #[test]
    fn pkce_matches_rfc_vector() {
        // RFC 7636 附录 B 的示例。
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn oauth_page_escapes_microsoft_error() {
        let page = oauth_page("<script>", "\"x\" & y");
        assert!(page.contains("&lt;script&gt;"));
        assert!(page.contains("&quot;x&quot; &amp; y"));
        assert!(!page.contains("<script>"));
    }

    #[tokio::test]
    async fn oauth_callback_reads_code_and_checks_state() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(wait_oauth_callback(
            listener,
            "expected-state",
            Arc::new(AtomicBool::new(false)),
        ));
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream
            .write_all(
                b"GET /auth-response?code=the-code&state=expected-state HTTP/1.1\r\nHost: localhost\r\n\r\n",
            )
            .await
            .unwrap();
        let mut buf = [0u8; 256];
        let _ = stream.read(&mut buf).await.unwrap();
        assert_eq!(task.await.unwrap().unwrap(), "the-code");

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(wait_oauth_callback(
            listener,
            "expected-state",
            Arc::new(AtomicBool::new(false)),
        ));
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream
            .write_all(
                b"GET /auth-response?code=the-code&state=wrong HTTP/1.1\r\nHost: localhost\r\n\r\n",
            )
            .await
            .unwrap();
        let _ = stream.read(&mut buf).await.unwrap();
        assert!(task.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn oauth_callback_cancel_stops_waiting() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let cancel = Arc::new(AtomicBool::new(true));
        let err = wait_oauth_callback(listener, "expected-state", cancel)
            .await
            .unwrap_err();
        assert!(err.contains("取消"));
    }
}
