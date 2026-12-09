//! 启动器全局配置：读写 `launcher.json`。

use serde::{Deserialize, Serialize};
use std::fs;

use crate::paths;

/// 启动器配置。字段都给合理默认值，旧配置缺字段时自动补齐。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// 旧版下载线程数：仅用于兼容旧配置，新版本分别读取下面两个字段。
    pub download_threads: u32,
    /// 单个文件内部的分片线程数（HTTP Range，0 表示沿用旧配置）。
    pub download_file_threads: u32,
    /// 同时下载多少个文件（0 表示沿用旧配置）。
    pub download_task_threads: u32,
    /// 最小 / 最大内存（MB）。
    pub min_memory_mb: u32,
    pub max_memory_mb: u32,
    /// 附加 JVM 启动参数。
    pub jvm_args: String,
    /// 自定义 Java 路径（留空则自动检测）。
    pub custom_java_path: String,
    /// 优先使用 BMCLAPI 国内镜像下载游戏本体、依赖库与资源；失败自动回退官方源。
    pub prefer_bmclapi: bool,
    /// AI 助手接口配置。
    pub ai_endpoint: String,
    pub ai_key: String,
    pub ai_model: String,
    /// 启用的内容来源：modrinth / curseforge。
    pub content_sources: Vec<String>,
    /// 背景天气：sunny/cloudy/rainy/snowy/sandstorm/frost/thunderstorm/blizzard/hail/windy/foggy，或 auto（按现实天气）。时段由本地时间自动判定。
    pub weather: String,
    /// 自动天气使用的城市（留空按公网 IP 定位）。中文或英文均可。
    pub weather_city: String,
    /// 版本隔离：开启时每个实例使用独立游戏目录（mods/存档/配置互不影响）。
    pub version_isolation: bool,
    /// 微软登录使用的 Azure 应用客户端 ID（公共客户端，设备码流）。
    pub microsoft_client_id: String,
    /// 额外扫描的其他启动器游戏根目录（.minecraft / Prism 实例的 minecraft 目录）。
    pub extra_game_dirs: Vec<String>,
    /// 模组 / 光影 / 整合包等“下载到本地”的保存目录；留空用系统下载目录。
    pub content_download_dir: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            download_threads: 4,
            // 0 表示旧配置没有这两个字段，读取时回落到 download_threads。
            download_file_threads: 0,
            download_task_threads: 0,
            min_memory_mb: crate::system::recommend(crate::system::total_memory_mb()).0,
            max_memory_mb: crate::system::recommend(crate::system::total_memory_mb()).1,
            jvm_args: String::new(),
            custom_java_path: String::new(),
            prefer_bmclapi: true,
            ai_endpoint: String::new(),
            ai_key: String::new(),
            ai_model: String::new(),
            content_sources: vec!["modrinth".into()],
            weather: "sunny".into(),
            weather_city: String::new(),
            version_isolation: true,
            microsoft_client_id: String::new(),
            extra_game_dirs: Vec::new(),
            content_download_dir: String::new(),
        }
    }
}

impl AppConfig {
    /// 旧版只有一个下载线程数；升级时把它作为两个新设置的初始值，
    /// 但最多取 8。否则旧配置里的 256 会变成 256×256 个并发连接。
    fn legacy_threads(&self) -> u32 {
        if self.download_threads == 0 {
            4
        } else {
            self.download_threads.min(8)
        }
    }

    /// 单个文件内部的分片线程数（1–256）。
    ///
    /// 新配置优先用 `download_file_threads`；旧配置没有该字段时沿用
    /// 旧 `download_threads`（最多 8，避免升级后连接数爆炸）。
    pub fn file_threads(&self) -> usize {
        let value = if self.download_file_threads == 0 {
            self.legacy_threads()
        } else {
            self.download_file_threads
        };
        crate::download::clamp_threads(value as usize)
    }

    /// 同时下载的文件数（1–256）。
    pub fn task_threads(&self) -> usize {
        let value = if self.download_task_threads == 0 {
            self.legacy_threads()
        } else {
            self.download_task_threads
        };
        crate::download::clamp_threads(value as usize)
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
    fs::write(paths::config_file(), text).map_err(|e| e.to_string())?;
    crate::mirror::set_prefer_mirror(cfg.prefer_bmclapi);
    Ok(())
}

#[tauri::command]
pub fn get_config() -> AppConfig {
    load()
}

#[tauri::command]
pub fn save_config(config: AppConfig) -> Result<(), String> {
    save(&config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_game_dirs_defaults_to_empty() {
        let cfg: AppConfig = serde_json::from_str(r#"{"download_threads":4}"#).unwrap();
        assert!(cfg.extra_game_dirs.is_empty());
    }

    #[test]
    fn legacy_thread_setting_is_shared_by_both_limits() {
        let cfg = AppConfig {
            download_threads: 8,
            download_file_threads: 0,
            download_task_threads: 0,
            ..Default::default()
        };
        assert_eq!(cfg.file_threads(), 8);
        assert_eq!(cfg.task_threads(), 8);
    }

    #[test]
    fn legacy_large_thread_setting_is_capped_on_upgrade() {
        let cfg = AppConfig {
            download_threads: 256,
            download_file_threads: 0,
            download_task_threads: 0,
            ..Default::default()
        };
        assert_eq!(cfg.file_threads(), 8);
        assert_eq!(cfg.task_threads(), 8);
    }

    #[test]
    fn split_thread_settings_are_independent() {
        let cfg = AppConfig {
            download_threads: 8,
            download_file_threads: 2,
            download_task_threads: 6,
            ..Default::default()
        };
        assert_eq!(cfg.file_threads(), 2);
        assert_eq!(cfg.task_threads(), 6);
    }

    #[test]
    fn thread_settings_are_clamped() {
        let cfg = AppConfig {
            download_threads: 4,
            download_file_threads: 9999,
            download_task_threads: 0,
            ..Default::default()
        };
        assert_eq!(cfg.file_threads(), crate::download::MAX_THREADS);
        assert_eq!(cfg.task_threads(), 4);
    }
}
