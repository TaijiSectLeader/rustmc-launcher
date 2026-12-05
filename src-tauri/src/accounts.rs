//! 账号管理：本地离线账号 / 第三方占位账号的增删选。
//!
//! 正版微软设备码登录未在本版本接入，保留离线与第三方接口占位。

use serde::{Deserialize, Serialize};
use sha1::Digest;
use std::fs;

use crate::model::Account;
use crate::paths;

#[derive(Debug, Default, Serialize, Deserialize)]
struct AccountStore {
    accounts: Vec<Account>,
}

fn load_store() -> AccountStore {
    match fs::read_to_string(paths::accounts_file()) {
        Ok(text) => serde_json::from_str::<AccountStore>(&text).unwrap_or_default(),
        Err(_) => AccountStore::default(),
    }
}

fn persist(store: &AccountStore) -> Result<(), String> {
    let text = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    fs::write(paths::accounts_file(), text).map_err(|e| e.to_string())
}

/// 由用户名生成稳定的离线账号 id。
fn offline_id(name: &str) -> String {
    let mut hasher = sha1::Sha1::new();
    hasher.update(format!("OfflinePlayer:{name}").as_bytes());
    let digest = hasher.finalize();
    hex::encode(digest)[..16].to_string()
}

/// 生成格式合法的离线 UUID（本地占位；正版登录后会替换为会话 UUID）。
pub fn offline_uuid(name: &str) -> String {
    let mut hasher = sha1::Sha1::new();
    hasher.update(format!("OfflinePlayer:{name}").as_bytes());
    let digest = hasher.finalize();
    let h = &hex::encode(digest)[0..32];
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

#[tauri::command]
pub fn list_accounts() -> Vec<Account> {
    load_store().accounts
}

#[tauri::command]
pub fn add_offline_account(name: String) -> Result<Account, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("玩家名不能为空".into());
    }
    let mut store = load_store();
    if store.accounts.iter().any(|a| a.name == name) {
        return Err("该玩家名已存在".into());
    }
    let account = Account {
        id: offline_id(&name),
        name,
        kind: "offline".into(),
        selected: store.accounts.is_empty(),
    };
    store.accounts.push(account.clone());
    persist(&store)?;
    Ok(account)
}

#[tauri::command]
pub fn add_third_party_account(name: String, _token: String) -> Result<Account, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("账号名不能为空".into());
    }
    let mut store = load_store();
    if store.accounts.iter().any(|a| a.name == name) {
        return Err("该玩家名已存在".into());
    }
    let account = Account {
        id: offline_id(&name),
        name,
        kind: "thirdparty".into(),
        selected: store.accounts.is_empty(),
    };
    store.accounts.push(account.clone());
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
    // 若删掉的是选中账号，把第一个设为选中。
    if !store.accounts.iter().any(|a| a.selected)
        && let Some(first) = store.accounts.first_mut() {
            first.selected = true;
        }
    persist(&store)
}
