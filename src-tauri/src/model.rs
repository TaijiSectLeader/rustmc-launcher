//! 前后端交换的数据结构（DTO）。
//!
//! 这些结构只用于命令层序列化给前端，字段命名与前端约定一致。

use serde::{Deserialize, Serialize};

/// 账号条目。
///
/// 令牌与 UUID 都持久化在 `accounts.json` 里，重启后仍可直接启动；
/// `#[serde(default)]` 保证旧版本只存了 id/name/kind/selected 的账号也能加载。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    /// offline / microsoft / thirdparty
    pub kind: String,
    /// 是否为当前选中账号。
    pub selected: bool,
    /// 正版 / 外置登录返回的玩家 UUID；离线账号为按名字推导的值。
    #[serde(default)]
    pub uuid: String,
    /// 游戏会话令牌；离线账号为占位值 offline。
    #[serde(default)]
    pub access_token: String,
    /// 微软 refresh_token（用于自动续期）。
    #[serde(default)]
    pub refresh_token: String,
    /// 令牌过期时间（Unix 秒），0 表示不过期 / 未知。
    #[serde(default)]
    pub expires_at: u64,
    /// 第三方认证服务器地址（authlib-injector 根地址）。
    #[serde(default)]
    pub auth_server: String,
    /// 官方档案里的皮肤纹理地址（微软账号登录时写入，头像缓存用）。
    #[serde(default)]
    pub skin_url: String,
    /// 当前装备的披风 ID；空表示未装备披风。
    #[serde(default)]
    pub cape_id: String,
    /// 该微软账号登录时使用的 Azure Client ID。续期必须用同一个应用，
    /// 否则 refresh_token 会被微软拒绝。旧账号为空时按 HMCL 公共 ID 处理。
    #[serde(default)]
    pub oauth_client_id: String,
}

/// 返回给前端的账号视图：不含 access_token / refresh_token。
///
/// 令牌只留在后端和 `accounts.json` 中，避免被页面脚本或调试工具直接读走。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountView {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub selected: bool,
    pub uuid: String,
    pub expires_at: u64,
    pub auth_server: String,
    pub skin_url: String,
}

impl From<&Account> for AccountView {
    fn from(a: &Account) -> Self {
        Self {
            id: a.id.clone(),
            name: a.name.clone(),
            kind: a.kind.clone(),
            selected: a.selected,
            uuid: a.uuid.clone(),
            expires_at: a.expires_at,
            auth_server: a.auth_server.clone(),
            skin_url: a.skin_url.clone(),
        }
    }
}

/// 微软档案里的披风条目。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CapeInfo {
    pub id: String,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub url: String,
}

/// 账号皮肤 / 披风档案：只返回给前端展示，不包含令牌。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountProfile {
    pub name: String,
    pub skin_url: String,
    /// classic / slim
    pub skin_variant: String,
    /// 当前装备的披风 ID；空表示未装备。
    pub cape_id: String,
    pub capes: Vec<CapeInfo>,
}

/// 本地已安装版本 / 实例条目。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalVersion {
    pub id: String,
    pub name: String,
    /// release / snapshot / local
    pub version_type: String,
    pub mc_version: String,
    /// 模组加载器：Vanilla / Forge / Fabric / Quilt / NeoForge。
    pub loader: String,
    pub loader_version: String,
    pub java: String,
    /// 实例级最小内存（MB）。`None` 表示跟随全局设置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_memory_mb: Option<u32>,
    /// 实例级最大内存（MB）。`None` 表示跟随全局设置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory_mb: Option<u32>,
    pub installed_at: String,
    /// 是否来自其他启动器（原地登记）。
    #[serde(default)]
    pub external: bool,
    /// 来源启动器名称（外部实例才有）。
    #[serde(default)]
    pub source: String,
    /// 启动后直接进入的目标类型（HMCL 的快速游玩）：
    /// 空字符串表示关闭，`singleplayer` 存档文件夹名，`multiplayer` 服务器地址，
    /// `realms` Realms ID。
    #[serde(default)]
    pub quick_play_kind: String,
    /// 快速进入的目标（存档名 / 服务器地址 / Realms ID）。
    #[serde(default)]
    pub quick_play_target: String,
}

/// 在线版本清单中的单个版本。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionEntry {
    pub id: String,
    /// release / snapshot / old_beta / old_alpha。
    pub version_type: String,
    pub name: String,
    pub release_time: String,
}

/// 内容平台搜索结果条目（模组 / 光影 / 资源包 / 世界 / 整合包）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContentEntry {
    pub project_id: String,
    pub title: String,
    pub author: String,
    pub downloads: u64,
    pub icon_url: String,
    pub summary: String,
    /// mod / shader / resourcepack / world / modpack。
    pub kind: String,
    pub loader: String,
    /// 搜索结果声明的游戏版本，用于卡片直接展示。
    #[serde(default)]
    pub game_versions: Vec<String>,
    /// 搜索结果声明的加载器；CurseForge 缺失时为空。
    #[serde(default)]
    pub loaders: Vec<String>,
    /// 最近更新时间；不同平台格式不同，前端只做展示。
    #[serde(default)]
    pub updated: String,
    /// 是否与当前搜索条件（实例 MC 版本 + 加载器）匹配。
    #[serde(default)]
    pub compatible: bool,
}

/// 模组 / 整合包版本声明的依赖项。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContentDependency {
    /// 平台项目 ID（Modrinth project_id / CurseForge modId）。
    pub project_id: String,
    /// 平台版本 ID；有些依赖只声明 project，不锁版本。
    #[serde(default)]
    pub version_id: String,
    /// 依赖项目名称；查询失败时回退为项目 ID。
    pub name: String,
    /// 依赖项目图标。
    #[serde(default)]
    pub icon_url: String,
    /// required / optional / embedded / incompatible。
    pub kind: String,
}

/// 某个内容项目的可选版本。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContentVersion {
    pub version_id: String,
    pub name: String,
    pub mc_version: String,
    pub loader: String,
    pub downloads: u64,
    pub date: String,
    /// 可直接下载的文件地址（由内容平台接口返回）。
    #[serde(default)]
    pub download_url: String,
    /// 平台建议的文件名。
    #[serde(default)]
    pub file_name: String,
    /// 文件 SHA-1；为空时不做校验。
    #[serde(default)]
    pub sha1: String,
    /// 文件大小；0 表示未知。
    #[serde(default)]
    pub size: u64,
    /// release / beta / alpha；未知时为空。
    #[serde(default)]
    pub release_type: String,
    /// 前置 / 可选 / 内置 / 不兼容依赖。
    #[serde(default)]
    pub dependencies: Vec<ContentDependency>,
    /// 是否与当前实例的 MC 版本 / 加载器匹配。
    #[serde(default)]
    pub compatible: bool,
    /// 平台提供的版本更新说明（可能是 Markdown / HTML）；没有则为空。
    #[serde(default)]
    pub changelog: String,
}

/// 加载器可用版本。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LoaderVersion {
    pub version: String,
    pub mc_version: String,
    pub stable: bool,
}

/// 检测到的 Java 运行时。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct JavaEntry {
    pub major: u32,
    pub path: String,
    pub version: String,
    pub vendor: String,
}

/// 后台任务记录（前端队列镜像到后端事件用）。
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TaskRecord {
    pub id: String,
    pub name: String,
    /// running / done / failed。
    pub status: String,
    pub progress: u8,
    pub detail: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_view_does_not_expose_tokens() {
        let account = Account {
            id: "acc".into(),
            name: "Steve".into(),
            kind: "microsoft".into(),
            access_token: "super-secret-access".into(),
            refresh_token: "super-secret-refresh".into(),
            ..Default::default()
        };
        let json = serde_json::to_string(&AccountView::from(&account)).unwrap();
        assert!(!json.contains("super-secret"));
        assert!(!json.contains("access_token"));
        assert!(!json.contains("refresh_token"));
    }
}
