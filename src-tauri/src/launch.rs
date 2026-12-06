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
        if let Some(found) = entries
            .iter()
            .find(|e| std::path::Path::new(&e.path) == path)
        {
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

    // 解析启动会话：离线用占位令牌，微软 / 第三方用真实令牌。
    let mut session = accounts::session_for(&account_id).unwrap_or(accounts::Session {
        name: "Player".into(),
        uuid: accounts::offline_uuid("Player"),
        access_token: "offline".into(),
        user_type: "legacy".into(),
        auth_server: String::new(),
    });
    // 微软令牌两小时过期，启动前过期则自动续期。
    if let Some(account) = accounts::find_account(&account_id)
        && account.kind == "microsoft"
    {
        session.access_token = accounts::ensure_fresh_token(&account).await?;
    }

    // 供给依赖（已下载过的文件会按校验和跳过）。
    let prov = provision::provision_with_session(&version_id, &session, Some(&app)).await?;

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

    // 原地登记的外部实例：游戏目录属于别的启动器，不去改它的 options.txt。
    let meta = versions::load_instance(&version_id)
        .ok_or_else(|| "实例不存在，请先下载该版本".to_string())?;
    if !meta.is_external() {
        // 启动前兜底写入语言与跳过开场提示，保证首次进入不会是英文 + 引导页。
        crate::options::ensure_prelaunch(&version_id)?;
    }

    // 第三方外置登录需要挂 authlib-injector，否则客户端仍走 Mojang 认证。
    let agent_arg = if session.auth_server.is_empty() {
        None
    } else {
        let jar = crate::authlib::ensure_jar().await?;
        Some(format!(
            "-javaagent:{}={}",
            jar.display(),
            session.auth_server
        ))
    };

    let mut cmd = build_command(&java.path, &prov, min, max, &jvm_args, agent_arg.as_deref());
    cmd.current_dir(meta.run_dir());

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
    agent_arg: Option<&str>,
) -> Command {
    let mut cmd = Command::new(java_path);
    cmd.arg(format!("-Xms{min_memory_mb}M"))
        .arg(format!("-Xmx{max_memory_mb}M"));
    for arg in extra_jvm_args.split_whitespace() {
        cmd.arg(arg);
    }
    if let Some(agent) = agent_arg {
        cmd.arg(agent);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_prov() -> provision::Provisioned {
        provision::Provisioned {
            classpath: "a.jar".into(),
            natives_dir: std::path::PathBuf::from("/tmp/natives"),
            assets_dir: std::path::PathBuf::from("/tmp/assets"),
            asset_index: "1.20.4".into(),
            main_class: "net.minecraft.client.main.Main".into(),
            java_major: Some(17),
            jvm_args: vec!["-Djava.library.path=/tmp/natives".into()],
            game_args: vec!["--username".into(), "Steve".into()],
            version_type: "release".into(),
        }
    }

    #[test]
    fn agent_arg_goes_before_main_class() {
        let prov = dummy_prov();
        let cmd = build_command(
            "java",
            &prov,
            1024,
            2048,
            "",
            Some("-javaagent:/tmp/authlib-injector.jar=https://example.com/api/yggdrasil"),
        );
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        let agent = args
            .iter()
            .position(|a| a.starts_with("-javaagent:"))
            .unwrap();
        let main = args
            .iter()
            .position(|a| a == "net.minecraft.client.main.Main")
            .unwrap();
        assert!(agent < main, "javaagent 必须在主类之前：{args:?}");
    }

    #[test]
    fn no_agent_arg_for_offline() {
        let prov = dummy_prov();
        let cmd = build_command("java", &prov, 1024, 2048, "", None);
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(!args.iter().any(|a| a.starts_with("-javaagent:")));
    }
}
