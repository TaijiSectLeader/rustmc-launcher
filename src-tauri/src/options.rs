//! 实例级游戏选项：直接读写游戏目录下的 `options.txt`。
//!
//! 只负责启动器需要托管的那几项，其余键原样保留：
//! - `lang`：游戏界面语言，如 `zh_cn`
//! - `onboardAccessibility`：1.19+ 首次启动的无障碍/旁白引导页，设为 false 可跳过
//! - `tutorialStep`：1.19 以前的开场教程步骤，`none` 表示跳过
//! - `skipMultiplayerWarning`：跳过多人游戏风险提示

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::versions;

/// 前端可编辑的实例选项。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameOptions {
    /// 语言代码，例如 zh_cn / en_us。
    pub lang: String,
    /// 是否跳过首次启动的开场提示页。
    pub skip_onboarding: bool,
    /// options.txt 是否已存在（从未启动过时为 false）。
    pub file_exists: bool,
    /// 实例级 Java 路径；空表示自动检测，缺失时自动补装。
    pub java_path: String,
    /// 实例级最小内存（MB）；None 表示跟随全局设置。
    pub min_memory_mb: Option<u32>,
    /// 实例级最大内存（MB）；None 表示跟随全局设置。
    pub max_memory_mb: Option<u32>,
    /// 按物理内存推荐的区间，供设置页展示。
    pub recommended_min_mb: u32,
    pub recommended_max_mb: u32,
    pub total_memory_mb: u64,
    /// 针对本机物理内存的推荐说明。
    pub memory_advice: String,
}

impl Default for GameOptions {
    fn default() -> Self {
        Self {
            lang: "zh_cn".into(),
            skip_onboarding: true,
            file_exists: false,
            java_path: String::new(),
            min_memory_mb: None,
            max_memory_mb: None,
            recommended_min_mb: 2048,
            recommended_max_mb: 4096,
            total_memory_mb: 8192,
            memory_advice: "本机物理内存约 8GB，建议分配 2048–4096MB。".into(),
        }
    }
}

/// 实例的游戏目录（= 游戏工作目录）。外部实例直接读写对方目录里的 options.txt。
fn game_dir(version_id: &str) -> PathBuf {
    versions::load_instance(version_id)
        .map(|m| m.run_dir())
        .unwrap_or_else(|| versions::instance_dir(version_id))
}

fn options_path(version_id: &str) -> PathBuf {
    game_dir(version_id).join("options.txt")
}

/// 从 options.txt 文本中取出某个键的值。
fn get_value<'a>(lines: &'a [String], key: &str) -> Option<&'a str> {
    let prefix = format!("{key}:");
    lines
        .iter()
        .find_map(|l| l.strip_prefix(&prefix))
        .map(|v| v.trim())
}

/// 写入（或替换）某个键，保持原有行顺序；键不存在则追加。
fn set_value(lines: &mut Vec<String>, key: &str, value: &str) {
    let prefix = format!("{key}:");
    if let Some(line) = lines.iter_mut().find(|l| l.starts_with(&prefix)) {
        *line = format!("{prefix}{value}");
    } else {
        lines.push(format!("{prefix}{value}"));
    }
}

/// 读取文本为行列表（去掉行尾 \r，避免 Windows 写出的文件带 \r 造成重复键）。
fn split_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.trim_end_matches('\r').to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// 把选项应用到行列表（纯函数，便于测试）。
///
/// `force_lang` 为 true 时总是覆盖语言；为 false 时仅在缺少 `lang` 键时补齐。
fn apply(lines: &mut Vec<String>, lang: &str, skip_onboarding: bool, force_lang: bool) {
    if (force_lang || get_value(lines, "lang").is_none()) && !lang.is_empty() {
        set_value(lines, "lang", lang);
    }
    if skip_onboarding {
        set_value(lines, "onboardAccessibility", "false");
        set_value(lines, "tutorialStep", "none");
        set_value(lines, "skipMultiplayerWarning", "true");
    } else {
        // 用户明确要求不跳过时，恢复游戏默认行为（首次启动仍显示引导页）。
        set_value(lines, "onboardAccessibility", "true");
    }
}

/// 原子写回 options.txt。
fn write_lines(path: &Path, lines: &[String]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建游戏目录失败：{e}"))?;
    }
    let body = format!("{}\n", lines.join("\n"));
    let tmp = path.with_extension("txt.part");
    fs::write(&tmp, body).map_err(|e| format!("写入 options.txt 失败：{e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("保存 options.txt 失败：{e}"))
}

/// 读取实例当前选项。
pub fn read(version_id: &str) -> GameOptions {
    let total_memory_mb = crate::system::total_memory_mb();
    let (recommended_min_mb, recommended_max_mb) = crate::system::recommend(total_memory_mb);
    let meta = versions::load_instance(version_id);
    let java_path = meta
        .as_ref()
        .map(|m| m.local.java.clone())
        .unwrap_or_default();
    let min_memory_mb = meta.as_ref().and_then(|m| m.local.min_memory_mb);
    let max_memory_mb = meta.as_ref().and_then(|m| m.local.max_memory_mb);
    let path = options_path(version_id);
    let Ok(text) = fs::read_to_string(&path) else {
        return GameOptions {
            java_path,
            min_memory_mb,
            max_memory_mb,
            recommended_min_mb,
            recommended_max_mb,
            total_memory_mb,
            memory_advice: crate::system::advice_note(total_memory_mb),
            ..Default::default()
        };
    };
    let lines = split_lines(&text);
    let lang = get_value(&lines, "lang")
        .map(|s| s.to_string())
        .unwrap_or_else(|| "zh_cn".into());
    // onboardAccessibility 缺省视为 false（老版本没有该键，本来就无引导页）。
    let skip_onboarding = !matches!(
        get_value(&lines, "onboardAccessibility").map(|v| v.eq_ignore_ascii_case("true")),
        Some(true)
    );
    GameOptions {
        lang,
        skip_onboarding,
        file_exists: true,
        java_path,
        min_memory_mb,
        max_memory_mb,
        recommended_min_mb,
        recommended_max_mb,
        total_memory_mb,
        memory_advice: crate::system::advice_note(total_memory_mb),
    }
}

/// 保存用户选择：语言强制写入，跳过开关同步写入三个相关键，
/// 同时把实例级 Java 与内存写回 `instance.json`。
pub fn save(
    version_id: &str,
    lang: &str,
    skip_onboarding: bool,
    java_path: Option<&str>,
    min_memory_mb: Option<u32>,
    max_memory_mb: Option<u32>,
) -> Result<GameOptions, String> {
    let path = options_path(version_id);
    let mut lines = fs::read_to_string(&path)
        .map(|t| split_lines(&t))
        .unwrap_or_default();
    apply(&mut lines, lang, skip_onboarding, true);
    write_lines(&path, &lines)?;

    if let Some(mut meta) = versions::load_instance(version_id) {
        meta.local.java = java_path.unwrap_or("").trim().to_string();
        meta.local.min_memory_mb = min_memory_mb;
        meta.local.max_memory_mb = max_memory_mb;
        versions::save_instance(&meta)?;
    }
    Ok(read(version_id))
}

/// 启动前兜底：保证选项文件存在、语言有值、跳过项已写入。
///
/// 已经存在的语言不会被覆盖，这样玩家在游戏内改语言后不会被启动器强行改回。
pub fn ensure_prelaunch(version_id: &str) -> Result<(), String> {
    let opts = read(version_id);
    let path = options_path(version_id);
    let mut lines = fs::read_to_string(&path)
        .map(|t| split_lines(&t))
        .unwrap_or_default();
    apply(&mut lines, &opts.lang, opts.skip_onboarding, false);
    write_lines(&path, &lines)
}

/// 命令：读取实例选项。
#[tauri::command]
pub fn get_instance_options(version_id: String) -> Result<GameOptions, String> {
    if versions::load_instance(&version_id).is_none() {
        return Err("实例不存在".into());
    }
    Ok(read(&version_id))
}

/// 命令：保存实例选项。
#[tauri::command]
pub fn save_instance_options(
    version_id: String,
    lang: String,
    skip_onboarding: bool,
    java_path: Option<String>,
    min_memory_mb: Option<u32>,
    max_memory_mb: Option<u32>,
) -> Result<GameOptions, String> {
    if versions::load_instance(&version_id).is_none() {
        return Err("实例不存在".into());
    }
    if lang.is_empty() || !lang.contains('_') {
        return Err(format!("语言代码不合法：{lang}"));
    }
    if let (Some(min), Some(max)) = (min_memory_mb, max_memory_mb)
        && min > max
    {
        return Err("最小内存不能大于最大内存".into());
    }
    save(
        &version_id,
        &lang,
        skip_onboarding,
        java_path.as_deref(),
        min_memory_mb,
        max_memory_mb,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1.20+：没有选项文件时应补齐语言与三个跳过键。
    #[test]
    fn apply_creates_skip_keys() {
        let mut lines: Vec<String> = Vec::new();
        apply(&mut lines, "zh_cn", true, true);
        assert_eq!(get_value(&lines, "lang"), Some("zh_cn"));
        assert_eq!(get_value(&lines, "onboardAccessibility"), Some("false"));
        assert_eq!(get_value(&lines, "tutorialStep"), Some("none"));
        assert_eq!(get_value(&lines, "skipMultiplayerWarning"), Some("true"));
    }

    /// 已有文件里的其它键必须原样保留，不能因为托管而被清空。
    #[test]
    fn apply_preserves_unknown_keys() {
        let mut lines = split_lines("fov:0.5\r\nrenderDistance:12\r\nlang:en_us\r\n");
        apply(&mut lines, "zh_cn", true, true);
        assert_eq!(get_value(&lines, "fov"), Some("0.5"));
        assert_eq!(get_value(&lines, "renderDistance"), Some("12"));
        assert_eq!(lines.iter().filter(|l| l.starts_with("lang:")).count(), 1);
        assert_eq!(get_value(&lines, "lang"), Some("zh_cn"));
    }

    /// 启动前兜底不应覆盖玩家在游戏内改过的语言。
    #[test]
    fn prelaunch_keeps_existing_language() {
        let mut lines = split_lines("lang:ja_jp\n");
        apply(&mut lines, "zh_cn", true, false);
        assert_eq!(get_value(&lines, "lang"), Some("ja_jp"));
        assert_eq!(get_value(&lines, "onboardAccessibility"), Some("false"));
    }

    /// 关闭跳过开关时应写回 true，让游戏恢复首次引导。
    #[test]
    fn disable_skip_restores_onboarding() {
        let mut lines = split_lines("onboardAccessibility:false\n");
        apply(&mut lines, "zh_cn", false, true);
        assert_eq!(get_value(&lines, "onboardAccessibility"), Some("true"));
    }
}
