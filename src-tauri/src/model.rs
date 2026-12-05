//! 前后端交换的数据结构（DTO）。
//!
//! 这些结构只用于命令层序列化给前端，字段命名与前端约定一致。

use serde::{Deserialize, Serialize};

/// 账号条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    /// offline / microsoft / thirdparty
    pub kind: String,
    /// 是否为当前选中账号。
    pub selected: bool,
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
    pub installed_at: String,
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
