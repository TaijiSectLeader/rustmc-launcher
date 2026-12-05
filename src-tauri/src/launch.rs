//! 游戏启动：选取 Java、供给依赖、组装参数并拉起进程。

use std::process::Command;

use crate::accounts;
use crate::java;
use crate::provision;
use crate::versions;

#[derive(Debug, serde::Deserialize, Default)]
pub struct LaunchOptions {
    #[serde(default)]
    pub min_memory_mb: Option<u32>,
    #[serde(default)]
    pub max_memory_mb: Option<u32>,
    #[serde(default)]
    pub jvm_args: String,
}

/// 选定本次启动使用的 Java 可执行文件。
///
/// 优先级：自定义路径 → 版本 JSON 声明的主版本 → 本地规则表；
/// 精确匹配失败时选择主版本更高的运行时（高版本可加载旧字节码）。
fn pick_java(custom: &str, required: Option<u32>) -> Result<crate::model::JavaEntry, String> {
    let entries = java::detect_java();

    if !custom.is_empty() {
        let path = std::path::PathBuf::from(custom);
        if let Some(found) = entries.iter().find(|e| std::path::Path::new(&e.path) == path) {
            return Ok(found.clone());
        }
        // 自定义路径可能不在检测列表里，直接探测一次。
        if let Some(entry) = java::probe_path(&path) {
            return Ok(entry);
        }
        return Err(format!("自定义 Java 路径不可用：{custom}"));
    }

    if let Some(req) = required {
        if let Some(e) = entries.iter().find(|e| e.major == req) {
            return Ok(e.clone());
        }
        if let Some(e) = entries.iter().find(|e| e.major >= req) {
            return Ok(e.clone());
        }
        return Err(format!(
            "未找到 Java {req} 或更高版本，请到 Java 页下载或指定路径"
        ));
    }

    entries
        .into_iter()
        .next()
        .ok_or_else(|| "未检测到可用 Java，请在 Java 下载页安装或指定路径".into())
}

/// 启动指定版本。
#[tauri::command]
pub async fn launch_version(
    app: tauri::AppHandle,
    version_id: String,
    account_id: String,
    options: LaunchOptions,
) -> Result<(), String> {
    let meta = versions::load_instance(&version_id)
        .ok_or_else(|| "实例不存在，请先下载该版本".to_string())?;

    if meta.jar.is_empty() {
        return Err("该实例尚未安装游戏本体，请先下载对应原版版本".into());
    }

    let cfg = crate::config::load();

    // 解析启动账号名（离线 / 第三方账号使用玩家名）。
    let account = accounts::list_accounts()
        .into_iter()
        .find(|a| a.id == account_id)
        .or_else(|| accounts::list_accounts().into_iter().find(|a| a.selected));
    let username = account
        .as_ref()
        .map(|a| a.name.clone())
        .unwrap_or_else(|| "Player".into());
    let uuid = accounts::offline_uuid(&username);

    // 供给依赖（已下载过的文件会按校验和跳过）。
    let prov = provision::provision(&version_id, &username, &uuid, Some(&app)).await?;

    let required = prov
        .java_major
        .or_else(|| java::required_major(&meta.local.mc_version));
    let java = pick_java(&cfg.custom_java_path, required)?;

    let min = options.min_memory_mb.unwrap_or(cfg.min_memory_mb);
    let max = options.max_memory_mb.unwrap_or(cfg.max_memory_mb);
    if min == 0 || max == 0 {
        return Err("内存设置必须大于 0 MB".into());
    }
    if min > max {
        return Err(format!("最小内存（{min}M）不能大于最大内存（{max}M）"));
    }

    let jvm_args = if !options.jvm_args.is_empty() {
        options.jvm_args.clone()
    } else {
        cfg.jvm_args.clone()
    };

    // 启动前兜底写入语言与跳过开场提示，保证首次进入不会是英文 + 引导页。
    crate::options::ensure_prelaunch(&version_id)?;

    let mut cmd = build_command(&java.path, &prov, min, max, &jvm_args);
    cmd.current_dir(versions::instance_dir(&version_id));

    // Windows 下不额外弹出控制台窗口。
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd.spawn().map_err(|e| format!("启动进程失败：{e}"))?;
    Ok(())
}

/// 组装完整的启动命令（JVM 参数 + 主类 + 游戏参数）。
pub fn build_command(
    java_path: &str,
    prov: &provision::Provisioned,
    min_memory_mb: u32,
    max_memory_mb: u32,
    extra_jvm_args: &str,
) -> Command {
    let mut cmd = Command::new(java_path);
    cmd.arg(format!("-Xms{min_memory_mb}M"))
        .arg(format!("-Xmx{max_memory_mb}M"));
    for arg in extra_jvm_args.split_whitespace() {
        cmd.arg(arg);
    }
    for arg in &prov.jvm_args {
        cmd.arg(arg);
    }
    cmd.arg(&prov.main_class);
    for arg in &prov.game_args {
        cmd.arg(arg);
    }
    cmd
}
