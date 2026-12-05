//! 启动器全局配置：读写 `launcher.json`。

use serde::{Deserialize, Serialize};
use std::fs;

use crate::paths;

/// 启动器配置。字段都给合理默认值，旧配置缺字段时自动补齐。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// 下载并发线程数。
    pub download_threads: u32,
    /// 最小 / 最大内存（MB）。
    pub min_memory_mb: u32,
    pub max_memory_mb: u32,
    /// 附加 JVM 启动参数。
    pub jvm_args: String,
    /// 自定义 Java 路径（留空则自动检测）。
    pub custom_java_path: String,
    /// AI 助手接口配置。
    pub ai_endpoint: String,
    pub ai_key: String,
    pub ai_model: String,
    /// 启用的内容来源：modrinth / curseforge。
    pub content_sources: Vec<String>,
    /// 背景天气：sunny（晴）/ rainy（雨）/ auto（按现实天气）。时段由本地时间自动判定。
    pub weather: String,
    /// 微软登录使用的 Azure 应用客户端 ID（公共客户端，设备码流）。
    pub microsoft_client_id: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            download_threads: 4,
            min_memory_mb: 512,
            max_memory_mb: 2048,
            jvm_args: String::new(),
            custom_java_path: String::new(),
            ai_endpoint: String::new(),
            ai_key: String::new(),
            ai_model: String::new(),
            content_sources: vec!["modrinth".into()],
            weather: "sunny".into(),
            microsoft_client_id: String::new(),
        }
    }
}

impl AppConfig {
    /// 实际使用的下载线程数：收敛到 1–256，越界值不会让下载器停摆。
    pub fn threads(&self) -> usize {
        crate::download::clamp_threads(self.download_threads as usize)
    }
}

/// 读取配置；文件缺失或损坏时返回默认配置。
pub fn load() -> AppConfig {
    match fs::read_to_string(paths::config_file()) {
        Ok(text) => serde_json::from_str::<AppConfig>(&text).unwrap_or_default(),
        Err(_) => AppConfig::default(),
    }
}

/// 保存配置到磁盘。
pub fn save(cfg: &AppConfig) -> Result<(), String> {
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(paths::config_file(), text).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_config() -> AppConfig {
    load()
}

#[tauri::command]
pub fn save_config(config: AppConfig) -> Result<(), String> {
    save(&config)
}
