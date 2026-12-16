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
            recommended_min_mb: 0,
            recommended_max_mb: 4096,
            total_memory_mb: 8192,
            memory_advice: "本机物理内存约 8GB，建议最大分配 4096MB；初始内存用 0（按需）。".into(),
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
    write_lines(&path, &lines)?;

    // 用户在「游戏优化」页打开了“启动时自动应用”，就按选定预设重写渲染设置。
    let cfg = crate::config::load();
    if cfg.optimize_game_auto && cfg.optimize_game_preset != "off" {
        let tuning = preset_values(&cfg.optimize_game_preset);
        apply_tuning(version_id, &tuning)?;
    }
    Ok(())
}

/* ---------------- 游戏内渲染优化（options.txt 托管） ---------------- */

/// 前端提交的渲染优化设置；None 表示这一项不改。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GameTuningInput {
    pub render_distance: Option<u32>,
    pub simulation_distance: Option<u32>,
    pub max_fps: Option<u32>,
    /// all / decreased / minimal
    pub particles: Option<String>,
    pub entity_shadows: Option<bool>,
    pub smooth_lighting: Option<bool>,
    /// fancy / fast / fabulous
    pub graphics: Option<String>,
    /// off / fast / fancy
    pub clouds: Option<String>,
    pub biome_blend: Option<u32>,
    /// 实体渲染距离倍率（0.5–1.5）
    pub entity_distance: Option<f32>,
    pub vsync: Option<bool>,
}

/// 当前实例的渲染设置快照。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GameTuningState {
    /// options.txt 是否已存在（没启动过游戏就没有）。
    pub file_exists: bool,
    /// 是否已经有优化前的备份 options.txt.mcw-bak。
    pub backup_exists: bool,
    /// 命中哪个预设：performance / balanced / quality / custom。
    pub preset: String,
    pub render_distance: Option<u32>,
    pub simulation_distance: Option<u32>,
    pub max_fps: Option<u32>,
    pub particles: Option<String>,
    pub entity_shadows: Option<bool>,
    pub smooth_lighting: Option<bool>,
    pub graphics: Option<String>,
    pub clouds: Option<String>,
    pub biome_blend: Option<u32>,
    pub entity_distance: Option<f32>,
    pub vsync: Option<bool>,
}

/// 写入结果：改了哪些键、跳过了哪些键、备份文件位置。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GameTuningReport {
    pub applied: Vec<String>,
    pub skipped: Vec<String>,
    pub backup: String,
    pub state: GameTuningState,
}

/// 解析 `1.20.1` 这类版本号；解析不了时返回 None。
fn mc_parts(mc: &str) -> Option<(u32, u32, u32)> {
    let mut parts = mc.split('.');
    let a = parts.next()?.trim().parse().ok()?;
    let b = parts.next().unwrap_or("0").trim().parse().ok()?;
    let c = parts
        .next()
        .unwrap_or("0")
        .trim()
        .trim_end_matches(|ch: char| !ch.is_ascii_digit())
        .parse()
        .unwrap_or(0);
    Some((a, b, c))
}

/// 该版本的游戏是否认识这个键。解析不了版本号时按“认识”处理。
fn tuning_supported(mc: &str, key: &str) -> bool {
    let Some((a, b, c)) = mc_parts(mc) else {
        return true;
    };
    if a != 1 {
        return true;
    }
    let at_least = |min_b: u32, min_c: u32| b > min_b || (b == min_b && c >= min_c);
    match key {
        "entityShadows" => at_least(9, 0),
        "ao" | "enableVsync" => at_least(8, 0),
        "graphicsMode" | "entityDistanceScaling" => at_least(16, 0),
        "fancyGraphics" => !at_least(16, 0),
        "biomeBlendRadius" => at_least(15, 0),
        "simulationDistance" => at_least(18, 0),
        // renderDistance / maxFps / particles / renderClouds 各版本都有。
        _ => true,
    }
}

fn particles_value(name: &str) -> &'static str {
    match name {
        "minimal" => "2",
        "decreased" => "1",
        _ => "0",
    }
}

fn graphics_name(value: &str) -> &'static str {
    match value {
        "0" | "fancy" => "fancy",
        "1" | "fast" => "fast",
        "2" | "fabulous" => "fabulous",
        _ => "fancy",
    }
}

/// 预设在 options.txt 里的目标值。
pub fn preset_values(preset: &str) -> GameTuningInput {
    match preset {
        "performance" => GameTuningInput {
            render_distance: Some(6),
            simulation_distance: Some(5),
            max_fps: Some(260),
            particles: Some("minimal".into()),
            entity_shadows: Some(false),
            smooth_lighting: Some(false),
            graphics: Some("fast".into()),
            clouds: Some("off".into()),
            biome_blend: Some(0),
            entity_distance: Some(0.5),
            vsync: Some(false),
        },
        "quality" => GameTuningInput {
            render_distance: Some(16),
            simulation_distance: Some(12),
            max_fps: Some(260),
            particles: Some("all".into()),
            entity_shadows: Some(true),
            smooth_lighting: Some(true),
            graphics: Some("fancy".into()),
            clouds: Some("fancy".into()),
            biome_blend: Some(4),
            entity_distance: Some(1.0),
            vsync: Some(false),
        },
        // balanced 以及未知值都按均衡处理。
        _ => GameTuningInput {
            render_distance: Some(10),
            simulation_distance: Some(8),
            max_fps: Some(120),
            particles: Some("decreased".into()),
            entity_shadows: Some(true),
            smooth_lighting: Some(true),
            graphics: Some("fancy".into()),
            clouds: Some("fast".into()),
            biome_blend: Some(2),
            entity_distance: Some(1.0),
            vsync: Some(true),
        },
    }
}

fn tuning_display(preset: &str) -> String {
    match preset {
        "performance" => "performance".into(),
        "quality" => "quality".into(),
        "balanced" => "balanced".into(),
        _ => "custom".into(),
    }
}

/// 读取实例当前的渲染设置。
pub fn read_tuning(version_id: &str) -> GameTuningState {
    let path = options_path(version_id);
    let Ok(text) = fs::read_to_string(&path) else {
        return GameTuningState {
            file_exists: false,
            backup_exists: false,
            preset: "custom".into(),
            ..Default::default()
        };
    };
    let lines = split_lines(&text);
    let num = |key: &str| get_value(&lines, key).and_then(|v| v.parse::<u32>().ok());
    let boolean =
        |key: &str| get_value(&lines, key).map(|v| v.eq_ignore_ascii_case("true"));
    let graphics = if get_value(&lines, "graphicsMode").is_some() {
        get_value(&lines, "graphicsMode").map(|v| graphics_name(v).to_string())
    } else {
        get_value(&lines, "fancyGraphics").map(|v| {
            if v.eq_ignore_ascii_case("true") {
                "fancy".to_string()
            } else {
                "fast".to_string()
            }
        })
    };
    let clouds = get_value(&lines, "renderClouds").map(|v| {
        if v.eq_ignore_ascii_case("false") {
            "off".to_string()
        } else if v.eq_ignore_ascii_case("fast") {
            "fast".to_string()
        } else {
            "fancy".to_string()
        }
    });
    let particles = get_value(&lines, "particles").map(|v| {
        match v {
            "2" => "minimal",
            "1" => "decreased",
            _ => "all",
        }
        .to_string()
    });
    let state = GameTuningState {
        file_exists: true,
        backup_exists: false,
        preset: "custom".into(),
        render_distance: num("renderDistance"),
        simulation_distance: num("simulationDistance"),
        max_fps: num("maxFps"),
        particles,
        entity_shadows: boolean("entityShadows"),
        smooth_lighting: boolean("ao"),
        graphics,
        clouds,
        biome_blend: num("biomeBlendRadius"),
        entity_distance: get_value(&lines, "entityDistanceScaling")
            .and_then(|v| v.parse::<f32>().ok()),
        vsync: boolean("enableVsync"),
    };
    GameTuningState {
        backup_exists: options_path(version_id)
            .with_file_name("options.txt.mcw-bak")
            .exists(),
        preset: detect_preset(&state),
        ..state
    }
}

/// 实例还没启动过（没有 options.txt）时，用选定的一键档位填充展示值，
/// 让页面显示的内容与「一键优化 / 应用画面设置」实际会写入的一致。
pub fn seed_from_preset(state: &mut GameTuningState, preset: &str) {
    if preset.is_empty() || preset == "off" {
        state.preset = "custom".into();
        return;
    }
    let want = preset_values(preset);
    state.render_distance = want.render_distance;
    state.simulation_distance = want.simulation_distance;
    state.max_fps = want.max_fps;
    state.particles = want.particles;
    state.entity_shadows = want.entity_shadows;
    state.smooth_lighting = want.smooth_lighting;
    state.graphics = want.graphics;
    state.clouds = want.clouds;
    state.biome_blend = want.biome_blend;
    state.entity_distance = want.entity_distance;
    state.vsync = want.vsync;
    state.preset = preset.to_string();
}

/// 反向判断当前值属于哪个预设（用于页面高亮）。
fn detect_preset(state: &GameTuningState) -> String {
    let same_num = |a: Option<u32>, b: Option<u32>| match (a, b) {
        (Some(a), Some(b)) => a == b,
        // 该版本没有这个键时不算不匹配。
        _ => true,
    };
    let same_str = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    let same_bool = |a: Option<bool>, b: Option<bool>| match (a, b) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    for preset in ["performance", "balanced", "quality"] {
        let want = preset_values(preset);
        if !same_num(state.render_distance, want.render_distance)
            || !same_num(state.simulation_distance, want.simulation_distance)
            || !same_num(state.max_fps, want.max_fps)
            || !same_num(state.biome_blend, want.biome_blend)
            || !same_str(&state.particles, &want.particles)
            || !same_str(&state.graphics, &want.graphics)
            || !same_str(&state.clouds, &want.clouds)
            || !same_bool(state.entity_shadows, want.entity_shadows)
            || !same_bool(state.smooth_lighting, want.smooth_lighting)
            || !same_bool(state.vsync, want.vsync)
        {
            continue;
        }
        return tuning_display(preset);
    }
    "custom".into()
}

/// 把渲染设置写进 options.txt。
///
/// 只写该版本认识的键（或文件里已经存在的键），其余原样保留；
/// 首次写入前会把原始文件备份成 `options.txt.mcw-bak`。
pub fn apply_tuning(
    version_id: &str,
    input: &GameTuningInput,
) -> Result<GameTuningReport, String> {
    let meta = versions::load_instance(version_id)
        .ok_or_else(|| format!("找不到实例：{version_id}"))?;
    let mc = meta.local.mc_version.clone();
    let path = options_path(version_id);
    let existed = path.exists();
    let mut lines = fs::read_to_string(&path)
        .map(|t| split_lines(&t))
        .unwrap_or_default();

    let mut applied = Vec::new();
    let mut skipped = Vec::new();

    // 单个键：文件里已有或该版本支持才写。
    let put = |lines: &mut Vec<String>, key: &str, value: String, applied: &mut Vec<String>, skipped: &mut Vec<String>| {
        if get_value(lines, key).is_some() || tuning_supported(&mc, key) {
            set_value(lines, key, &value);
            applied.push(format!("{key}={value}"));
        } else {
            skipped.push(key.to_string());
        }
    };

    if let Some(v) = input.render_distance {
        put(&mut lines, "renderDistance", v.clamp(2, 32).to_string(), &mut applied, &mut skipped);
    }
    if let Some(v) = input.simulation_distance {
        put(&mut lines, "simulationDistance", v.clamp(3, 32).to_string(), &mut applied, &mut skipped);
    }
    if let Some(v) = input.max_fps {
        put(&mut lines, "maxFps", v.clamp(10, 260).to_string(), &mut applied, &mut skipped);
    }
    if let Some(v) = &input.particles {
        put(&mut lines, "particles", particles_value(v).to_string(), &mut applied, &mut skipped);
    }
    if let Some(v) = input.entity_shadows {
        put(&mut lines, "entityShadows", v.to_string(), &mut applied, &mut skipped);
    }
    if let Some(v) = input.smooth_lighting {
        put(&mut lines, "ao", v.to_string(), &mut applied, &mut skipped);
    }
    if let Some(v) = &input.graphics {
        if get_value(&lines, "graphicsMode").is_some()
            || tuning_supported(&mc, "graphicsMode")
        {
            let code = match v.as_str() {
                "fast" => "1",
                "fabulous" => "2",
                _ => "0",
            };
            put(&mut lines, "graphicsMode", code.to_string(), &mut applied, &mut skipped);
        } else {
            let fancy = !matches!(v.as_str(), "fast");
            put(&mut lines, "fancyGraphics", fancy.to_string(), &mut applied, &mut skipped);
        }
    }
    if let Some(v) = &input.clouds {
        // 1.16 以前没有 “fast” 云，退化成开/关。
        let fast_ok = tuning_supported(&mc, "graphicsMode");
        let value = match v.as_str() {
            "off" => "false",
            "fast" if fast_ok => "fast",
            _ => "true",
        };
        put(&mut lines, "renderClouds", value.to_string(), &mut applied, &mut skipped);
    }
    if let Some(v) = input.biome_blend {
        put(&mut lines, "biomeBlendRadius", v.clamp(0, 7).to_string(), &mut applied, &mut skipped);
    }
    if let Some(v) = input.entity_distance {
        let value = (v.clamp(0.5, 1.5) * 100.0).round() / 100.0;
        put(&mut lines, "entityDistanceScaling", format!("{value}"), &mut applied, &mut skipped);
    }
    if let Some(v) = input.vsync {
        put(&mut lines, "enableVsync", v.to_string(), &mut applied, &mut skipped);
    }

    // 首次改动前留一份原文件，出问题时能一键对照还原。
    let mut backup = String::new();
    if existed {
        let bak = path.with_file_name("options.txt.mcw-bak");
        if !bak.exists() {
            fs::copy(&path, &bak).map_err(|e| format!("备份 options.txt 失败：{e}"))?;
            backup = bak.display().to_string();
        } else {
            backup = bak.display().to_string();
        }
    }

    write_lines(&path, &lines)?;
    Ok(GameTuningReport {
        applied,
        skipped,
        backup,
        state: read_tuning(version_id),
    })
}

/// 命令：读取实例当前的渲染优化状态。
#[tauri::command]
pub fn get_game_tuning(version_id: String) -> Result<GameTuningState, String> {
    if versions::load_instance(&version_id).is_none() {
        return Err("实例不存在".into());
    }
    Ok(read_tuning(&version_id))
}

/// 命令：写入渲染优化设置。
#[tauri::command]
pub fn apply_game_tuning(
    version_id: String,
    tuning: GameTuningInput,
) -> Result<GameTuningReport, String> {
    if versions::load_instance(&version_id).is_none() {
        return Err("实例不存在".into());
    }
    apply_tuning(&version_id, &tuning)
}

/// 命令：按预设套用渲染优化。
#[tauri::command]
pub fn apply_game_tuning_preset(
    version_id: String,
    preset: String,
) -> Result<GameTuningReport, String> {
    if versions::load_instance(&version_id).is_none() {
        return Err("实例不存在".into());
    }
    let tuning = preset_values(&preset);
    apply_tuning(&version_id, &tuning)
}

/// 命令：恢复备份的 options.txt（撤销优化）。
#[tauri::command]
pub fn restore_game_tuning(version_id: String) -> Result<bool, String> {
    if versions::load_instance(&version_id).is_none() {
        return Err("实例不存在".into());
    }
    let path = options_path(&version_id);
    let bak = path.with_file_name("options.txt.mcw-bak");
    if !bak.exists() {
        return Ok(false);
    }
    fs::copy(&bak, &path).map_err(|e| format!("还原 options.txt 失败：{e}"))?;
    Ok(true)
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
        return Err("初始内存不能大于最大内存".into());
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

    /// 没有 options.txt 的实例按档位填充展示值，且不会被误判成别的预设。
    #[test]
    fn seed_matches_preset() {
        let mut st = GameTuningState { preset: "custom".into(), ..Default::default() };
        seed_from_preset(&mut st, "performance");
        assert_eq!(st.render_distance, Some(6));
        assert_eq!(st.particles.as_deref(), Some("minimal"));
        assert_eq!(st.clouds.as_deref(), Some("off"));
        assert_eq!(detect_preset(&st), "performance");
    }

    /// off 不填任何值，保持未设置状态。
    #[test]
    fn seed_off_is_empty() {
        let mut st = GameTuningState { preset: "custom".into(), ..Default::default() };
        seed_from_preset(&mut st, "off");
        assert_eq!(st.render_distance, None);
        assert_eq!(st.preset, "custom");
    }
}
