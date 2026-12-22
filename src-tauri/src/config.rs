//! 启动器全局配置：读写 `launcher.json`。

use serde::{Deserialize, Serialize};
use std::fs;
use std::sync::Once;

use crate::paths;

static AI_KEY_DECRYPT_WARNING: Once = Once::new();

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
    /// AI 助手接口地址。
    pub ai_endpoint: String,
    /// AI 助手接口配置。`ai_key` 只在内存中使用，序列化时不会写出。
    #[serde(default, skip_serializing)]
    pub ai_key: String,
    /// AES-256-GCM 加密后的 API Key（`enc:v1:...`）。
    #[serde(default)]
    pub ai_key_enc: String,
    /// 是否已经保存过 API Key；前端只读取这个布尔值。
    #[serde(default)]
    pub ai_key_set: bool,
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
    /// 游戏优化：JVM 优化预设（off / balanced / performance / extreme）。
    #[serde(default = "default_optimize_preset")]
    pub optimize_preset: String,
    /// 游戏优化：GC 策略（auto / g1 / zgc / serial）。
    #[serde(default = "default_optimize_gc")]
    pub optimize_gc: String,
    /// 游戏优化：预触碰堆内存（-XX:+AlwaysPreTouch），启动慢一点但运行期少卡顿。
    #[serde(default)]
    pub optimize_pre_touch: bool,
    /// 游戏优化：启动前自动把下列渲染设置写进 options.txt。
    #[serde(default)]
    pub optimize_game_auto: bool,
    /// 游戏优化：游戏内渲染预设（off / performance / balanced / quality）。
    #[serde(default = "default_optimize_preset")]
    pub optimize_game_preset: String,
    /// 内存默认策略版本：v2（0.10.8）起初始堆默认 0（按需），旧配置启动时迁移一次。
    #[serde(default)]
    pub memory_policy_v2: bool,
    /// 音乐播放器的音乐文件夹；留空则读取系统音乐文件夹（`~/Music`、`C:\\Users\\...\\Music` 等）。
    #[serde(default)]
    pub music_dir: String,
}

fn default_optimize_preset() -> String {
    "balanced".into()
}

fn default_optimize_gc() -> String {
    "auto".into()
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
            ai_key_enc: String::new(),
            ai_key_set: false,
            ai_model: String::new(),
            content_sources: vec!["modrinth".into()],
            weather: "sunny".into(),
            weather_city: String::new(),
            version_isolation: true,
            microsoft_client_id: String::new(),
            extra_game_dirs: Vec::new(),
            content_download_dir: String::new(),
            optimize_preset: default_optimize_preset(),
            optimize_gc: default_optimize_gc(),
            optimize_pre_touch: false,
            optimize_game_auto: false,
            optimize_game_preset: default_optimize_preset(),
            memory_policy_v2: true,
            music_dir: String::new(),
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
    let mut cfg = match fs::read_to_string(paths::config_file()) {
        Ok(text) => serde_json::from_str::<AppConfig>(&text).unwrap_or_default(),
        Err(_) => AppConfig::default(),
    };
    // `ai_key` 只在内存中保留解密后的明文；磁盘上只有 `ai_key_enc`。
    if cfg.ai_key.is_empty() && crate::secret::is_encrypted(&cfg.ai_key_enc) {
        match crate::secret::decrypt(&cfg.ai_key_enc) {
            Ok(key) => cfg.ai_key = key,
            Err(err) => AI_KEY_DECRYPT_WARNING.call_once(|| {
                eprintln!("读取已保存的 AI Key 失败：{err}");
            }),
        }
    }
    // 解密失败时不要把“有密文”误报成“可用 Key”，否则页面会显示已保存但请求必然失败。
    cfg.ai_key_set = !cfg.ai_key.is_empty();
    cfg
}

/// 保存配置到磁盘。API Key 会先加密，明文不会写进 JSON。
pub fn save(cfg: &AppConfig) -> Result<(), String> {
    let mut out = cfg.clone();
    if !out.ai_key.trim().is_empty() {
        out.ai_key_enc = crate::secret::encrypt(out.ai_key.trim())?;
    }
    out.ai_key.clear();
    out.ai_key_set = !out.ai_key_enc.is_empty();
    let text = serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?;
    fs::write(paths::config_file(), text).map_err(|e| e.to_string())?;
    crate::mirror::set_prefer_mirror(cfg.prefer_bmclapi);
    Ok(())
}

/// 旧版默认把「最小内存」填成推荐区间下限（8GB 机器 2048MB、16GB 机器 3072MB），
/// 于是每次启动都传 `-Xms2048M` 之类，空闲时内存也降不下来。
/// 升级后把仍然等于旧推荐值的配置改回 0（按需）；用户自己改过的值不动。
pub fn migrate_memory_policy() -> Result<(), String> {
    let path = paths::config_file();
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(());
    };
    let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&text) else {
        return Ok(());
    };
    if cfg.memory_policy_v2 {
        return Ok(());
    }
    if cfg.min_memory_mb == legacy_recommend_min(crate::system::total_memory_mb()) {
        cfg.min_memory_mb = 0;
    }
    cfg.memory_policy_v2 = true;
    save(&cfg)
}

/// v0.10.8 之前 `system::recommend` 返回的初始堆推荐值。
fn legacy_recommend_min(total_mb: u64) -> u32 {
    match total_mb {
        0..=4096 => 512,
        4097..=6144 => 1024,
        6145..=8192 => 2048,
        8193..=12288 => 2048,
        12289..=16384 => 3072,
        16385..=24576 => 4096,
        _ => 4096,
    }
}

/// 把旧版本遗留的明文 `ai_key` 迁移成密文；启动时调用一次。
pub fn migrate_legacy_key() -> Result<(), String> {
    let cfg = load();
    if !cfg.ai_key.is_empty() && cfg.ai_key_enc.is_empty() {
        save(&cfg)?;
    }
    Ok(())
}

#[tauri::command]
pub fn get_config() -> AppConfig {
    let mut cfg = load();
    // 前端不需要密文，也不应该拿到明文；只通过 ai_key_set 判断是否已保存。
    cfg.ai_key.clear();
    cfg.ai_key_enc.clear();
    cfg
}

#[tauri::command]
pub fn save_config(config: AppConfig) -> Result<(), String> {
    let mut cfg = config;
    let old = load();
    if cfg.ai_key.trim().is_empty() {
        // 页面留空表示“保持原 Key”，不能把已有密钥清掉。
        if !old.ai_key_enc.is_empty() {
            if old.ai_key.is_empty() {
                // 密文存在但本机解不开：这是从别的机器/用户目录复制来的，
                // 继续保留只会让 AI 请求一直失败，保存其他设置时顺手清掉。
                cfg.ai_key_enc.clear();
            } else {
                cfg.ai_key_enc = old.ai_key_enc;
            }
        } else if !old.ai_key.is_empty() {
            cfg.ai_key = old.ai_key;
        }
    }
    save(&cfg)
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
    fn ai_key_is_never_serialized_in_plaintext() {
        let cfg = AppConfig {
            ai_key: "sk-should-not-leak".into(),
            ..Default::default()
        };
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(!json.contains("sk-should-not-leak"));
        assert!(!json.contains("\"ai_key\""));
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
    fn legacy_recommended_min_is_recognized() {
        assert_eq!(legacy_recommend_min(8192), 2048);
        assert_eq!(legacy_recommend_min(16384), 3072);
        assert_eq!(legacy_recommend_min(32768), 4096);
        // 新默认值 0 不再是推荐值，不会被迁移逻辑误判。
        assert_eq!(legacy_recommend_min(0), 512);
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
