//! 游戏启动：选取 Java、供给依赖、组装参数并拉起进程。

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use crate::accounts;
use crate::java;
use crate::provision;
use crate::versions;

static RUNNING_INSTANCES: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn running_set() -> &'static Mutex<HashSet<String>> {
    RUNNING_INSTANCES.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 当前由本启动器拉起、尚未退出的实例 ID。
///
/// 用于拦截“游戏还在运行时重命名 / 复制 / 删除实例”，
/// 避免把正在使用的目录搬走（Windows 会直接失败，Linux 则可能弄坏运行中的游戏）。
pub fn is_instance_running(version_id: &str) -> bool {
    running_set()
        .lock()
        .map(|set| set.contains(version_id))
        .unwrap_or(false)
}

fn mark_instance_running(version_id: &str) {
    if let Ok(mut set) = running_set().lock() {
        set.insert(version_id.to_string());
    }
}

fn unmark_instance_running(version_id: &str) {
    if let Ok(mut set) = running_set().lock() {
        set.remove(version_id);
    }
}

/// 轻量监控程序重新拉起启动器时传入的退出报告路径。
static PENDING_EXIT_REPORT: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn pending_report_cell() -> &'static Mutex<Option<PathBuf>> {
    PENDING_EXIT_REPORT.get_or_init(|| Mutex::new(None))
}

/// 启动器启动时记下 `--game-exit-report` 指定的异常退出报告。
pub fn set_pending_game_exit_report(path: PathBuf) {
    if let Ok(mut cell) = pending_report_cell().lock() {
        *cell = Some(path);
    }
}

/// 前端初始化完成后拉取一次：如果本次启动是监控程序因游戏异常退出而重新拉起的，
/// 读取日志做可读化诊断并返回给前端弹窗；正常打开启动器时返回 None。
#[tauri::command]
pub fn take_pending_game_exit() -> Result<Option<serde_json::Value>, String> {
    let path = pending_report_cell()
        .lock()
        .ok()
        .and_then(|mut cell| cell.take());
    let Some(path) = path else {
        return Ok(None);
    };
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => {
            let _ = fs::remove_file(&path);
            return Ok(None);
        }
    };
    let _ = fs::remove_file(&path);
    let report: crate::game_monitor::PendingExitReport =
        serde_json::from_str(&text).map_err(|e| format!("退出报告解析失败：{e}"))?;
    let log = crate::diagnose::read_log_tail(std::path::Path::new(&report.run_dir));
    let code = report.code.unwrap_or(-1);
    let diagnosis = crate::diagnose::diagnose_with_context(
        &log,
        Some(code),
        &crate::diagnose::DiagnoseContext {
            required_java: report.required_java,
            current_java: report.java_major,
        },
    );
    Ok(Some(serde_json::json!({
        "versionId": report.version_id,
        "code": code,
        "diagnosis": diagnosis,
        "fromMonitor": true,
    })))
}

/// 启动结果：没有服务器运行时前端据此关闭启动器。
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchResult {
    pub close_launcher: bool,
    pub monitor_started: bool,
    pub monitor_pid: Option<u32>,
}

/// HMCL 风格「快速进入」：把 `--quickPlaySingleplayer` 等参数追加到游戏参数末尾。
///
/// 未设置目标或类型未知时返回空列表，不影响普通启动。
pub fn quick_play_args(kind: &str, target: &str) -> Vec<String> {
    let target = target.trim();
    if target.is_empty() {
        return Vec::new();
    }
    let flag = match kind.trim().to_ascii_lowercase().as_str() {
        "singleplayer" => "--quickPlaySingleplayer",
        "multiplayer" => "--quickPlayMultiplayer",
        "realms" => "--quickPlayRealms",
        _ => return Vec::new(),
    };
    vec![flag.to_string(), target.to_string()]
}

/// 快速进入参数（`--quickPlay*`）从 Minecraft 1.20 开始提供。
///
/// 1.20+、新的 26.x 版本号与无法解析的快照/预发布版本返回 true；
/// 1.19.x 及更老版本返回 false（避免向老版本注入不认识的参数）。
pub fn quick_play_supported(mc_version: &str) -> bool {
    let mut parts = mc_version
        .trim()
        .split(['.', '-', '_', ' '])
        .filter_map(|p| p.parse::<u32>().ok());
    let Some(first) = parts.next() else {
        return true;
    };
    if first > 1 {
        return true;
    }
    let minor = parts.next().unwrap_or(0);
    minor >= 20
}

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
fn pick_java(
    instance_java: &str,
    global_custom: &str,
    required: Option<u32>,
) -> Result<crate::model::JavaEntry, String> {
    let entries = java::detect_java();

    // 实例级 Java 优先于全局自定义路径；两者都为空才走自动检测。
    for (custom, scope) in [(instance_java, "实例"), (global_custom, "全局")] {
        if custom.is_empty() {
            continue;
        }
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
        return Err(format!("{scope}设置的 Java 路径不可用：{custom}"));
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

/// 启动阶段进度（自动补装 Java 等耗时步骤）。
fn emit_launch_stage(app: &tauri::AppHandle, stage: &str, detail: &str) {
    use tauri::Emitter;
    let _ = app.emit(
        "provision-progress",
        serde_json::json!({
            "stage": stage,
            "detail": detail,
            "done": 0,
            "total": 1,
        }),
    );
}

/// 启动指定版本。
#[tauri::command]
pub async fn launch_version(
    app: tauri::AppHandle,
    manager: tauri::State<'_, crate::server::ServerManager>,
    version_id: String,
    account_id: String,
    options: LaunchOptions,
) -> Result<LaunchResult, String> {
    crate::diag_log::write(&format!(
        "[launch] 收到启动请求 version={version_id} account={account_id}"
    ));
    let meta = versions::load_instance(&version_id).ok_or_else(|| {
        crate::diag_log::write(&format!("[launch] 实例不存在：{version_id}"));
        "实例不存在，请先下载该版本".to_string()
    })?;

    if meta.jar.is_empty() {
        crate::diag_log::write(&format!("[launch] 实例缺少游戏本体 jar：{version_id}"));
        return Err("该实例尚未安装游戏本体，请先下载对应原版版本".into());
    }
    crate::diag_log::write(&format!(
        "[launch] 实例信息 loader={} mc={} java={:?}",
        meta.local.loader, meta.local.mc_version, meta.local.java
    ));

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
    crate::diag_log::write("[launch] 开始供给依赖（校验 / 补下载）");
    let mut prov = match provision::provision_with_session(&version_id, &session, Some(&app)).await {
        Ok(prov) => prov,
        Err(err) => {
            crate::diag_log::write(&format!("[launch] 供给失败：{err}"));
            return Err(err);
        }
    };
    crate::diag_log::write(&format!(
        "[launch] 供给完成 java_major={:?} main_class={} classpath_len={}",
        prov.java_major,
        prov.main_class,
        prov.classpath.len()
    ));

    let required = prov
        .java_major
        .or_else(|| java::required_major(&meta.local.mc_version));
    let java = match pick_java(&meta.local.java, &cfg.custom_java_path, required) {
        Ok(java) => java,
        Err(err)
            if meta.local.java.is_empty()
                && cfg.custom_java_path.is_empty()
                && required.is_some() =>
        {
            let major = required.unwrap();
            if !matches!(major, 8 | 11 | 16 | 17 | 21 | 25) {
                return Err(err);
            }
            emit_launch_stage(
                &app,
                "正在自动补装 Java",
                &format!("未找到 Java {major}，正在下载并安装匹配的运行时…"),
            );
            let _ = java::download_jre(major, app.clone()).await?;
            pick_java("", "", required)?
        }
        Err(err) => return Err(err),
    };

    // 实例设置优先于本次调用参数，其次才是全局设置。
    let min = meta
        .local
        .min_memory_mb
        .or(options.min_memory_mb)
        .unwrap_or(cfg.min_memory_mb);
    let max = meta
        .local
        .max_memory_mb
        .or(options.max_memory_mb)
        .unwrap_or(cfg.max_memory_mb);
    if max == 0 {
        return Err("最大内存设置必须大于 0 MB".into());
    }
    if min > max {
        return Err(format!("初始内存（{min}M）不能大于最大内存（{max}M）"));
    }

    let jvm_args = if !options.jvm_args.is_empty() {
        options.jvm_args.clone()
    } else {
        cfg.jvm_args.clone()
    };

    // 启动器托管的优化参数放在用户自定义参数之前：同名参数后者覆盖前者，
    // 用户仍能在设置页里用自定义 JVM 参数压过这里的默认值。
    let optimize_args = crate::optimize::jvm_args(
        &cfg.optimize_preset,
        &cfg.optimize_gc,
        cfg.optimize_pre_touch,
        java.major,
    );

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

    // 快速进入世界 / 服务器（HMCL「快速游玩」）：追加在游戏参数末尾。
    // 该参数从 Minecraft 1.20 开始支持；更老的版本不注入，避免出现未知参数。
    if quick_play_supported(&meta.local.mc_version) {
        prov.game_args.extend(quick_play_args(
            &meta.local.quick_play_kind,
            &meta.local.quick_play_target,
        ));
    }

    let mut cmd = build_command(
        &java.path,
        &prov,
        min,
        max,
        &optimize_args,
        &jvm_args,
        agent_arg.as_deref(),
    );
    cmd.current_dir(meta.run_dir());

    // Windows 下不额外弹出控制台窗口。
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    crate::diag_log::write(&format!(
        "[launch] 拉起 Java：{} 参数 {} 个，目录 {}",
        java.path,
        cmd.get_args().count(),
        meta.run_dir().display()
    ));
    let server_running = manager.any_running();
    if !server_running {
        // 没有托管服务器在运行：交给独立的轻量监控程序拉起并看护游戏进程，
        // 确认游戏已经被拉起后关闭启动器；游戏正常退出监控程序自行退出，
        // 异常退出时由它重新拉起启动器并传入日志退出报告。
        let monitor_dir = crate::paths::root_dir().join("monitor");
        let _ = fs::create_dir_all(&monitor_dir);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let prefix = format!("game-{}-{stamp}", std::process::id());
        let spec_path = monitor_dir.join(format!("{prefix}.spec.json"));
        let ready_path = monitor_dir.join(format!("{prefix}.ready.json"));
        let report_path = monitor_dir.join(format!("{prefix}.report.json"));
        let spec = crate::game_monitor::MonitorSpec {
            version_id: version_id.clone(),
            program: cmd.get_program().to_string_lossy().into_owned(),
            args: cmd
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
            cwd: meta.run_dir().to_string_lossy().into_owned(),
            run_dir: meta.run_dir().to_string_lossy().into_owned(),
            ready_path: ready_path.to_string_lossy().into_owned(),
            report_path: report_path.to_string_lossy().into_owned(),
            required_java: required,
            java_major: Some(java.major),
        };
        crate::game_monitor::write_json_atomic(&spec_path, &spec)?;
        let exe = std::env::current_exe().map_err(|e| format!("获取启动器路径失败：{e}"))?;
        let mut mon = Command::new(&exe);
        mon.arg("--game-monitor")
            .arg(&spec_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            mon.creation_flags(CREATE_NO_WINDOW);
        }
        let mut mon_child = match mon.spawn() {
            Ok(child) => child,
            Err(err) => {
                let _ = fs::remove_file(&spec_path);
                return Err(format!("启动后台监控程序失败：{err}"));
            }
        };
        let monitor_pid = mon_child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut ready: Option<crate::game_monitor::MonitorReady> = None;
        while std::time::Instant::now() < deadline {
            if let Ok(text) = fs::read_to_string(&ready_path)
                && let Ok(info) = serde_json::from_str::<crate::game_monitor::MonitorReady>(&text)
            {
                ready = Some(info);
                break;
            }
            match mon_child.try_wait() {
                Ok(Some(status)) => {
                    if let Ok(text) = fs::read_to_string(&ready_path)
                        && let Ok(info) =
                            serde_json::from_str::<crate::game_monitor::MonitorReady>(&text)
                    {
                        ready = Some(info);
                        break;
                    }
                    let _ = fs::remove_file(&spec_path);
                    let _ = fs::remove_file(&ready_path);
                    return Err(format!("后台监控程序提前退出（{status}），游戏没有启动"));
                }
                Ok(None) => {}
                Err(_) => {}
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let Some(info) = ready else {
            let _ = mon_child.kill();
            let _ = fs::remove_file(&spec_path);
            let _ = fs::remove_file(&ready_path);
            return Err("等待后台监控程序确认游戏启动超时".into());
        };
        let _ = fs::remove_file(&ready_path);
        let _ = fs::remove_file(&spec_path);
        if !info.ok {
            let _ = fs::remove_file(&report_path);
            return Err(info
                .error
                .unwrap_or_else(|| "后台监控程序启动游戏失败".into()));
        }
        crate::diag_log::write(&format!(
            "[launch] 游戏进程已由监控程序拉起 pid={} monitor_pid={monitor_pid}，启动器即将关闭",
            info.pid.unwrap_or(0)
        ));
        mark_instance_running(&version_id);
        return Ok(LaunchResult {
            close_launcher: true,
            monitor_started: true,
            monitor_pid: Some(monitor_pid),
        });
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            let msg = format!("启动进程失败：{err}");
            crate::diag_log::write(&format!("[launch] {msg}"));
            return Err(msg);
        }
    };
    crate::diag_log::write(&format!("[launch] 游戏进程已拉起 pid={}", child.id()));
    // 记录运行中的实例：实例重命名 / 复制 / 删除会据此拦截，直到进程退出。
    mark_instance_running(&version_id);

    // 启动器不再“spawn 完就当成功”：后台等待进程退出，非 0 退出时读日志尾部
    // 做一次可读化诊断，并把结论推给前端弹窗。正常退出（0）不打扰用户。
    let app_handle = app.clone();
    let monitor_run_dir = meta.run_dir();
    let monitor_version = version_id.clone();
    let monitor_major = required;
    let monitor_java = Some(java.major);
    tauri::async_runtime::spawn(async move {
        let status = tauri::async_runtime::spawn_blocking(move || child.wait()).await;
        // 无论正常退出还是异常退出，都要清除运行中标记。
        unmark_instance_running(&monitor_version);
        let code = match status {
            Ok(Ok(status)) => status.code(),
            _ => None,
        };
        crate::diag_log::write(&format!(
            "[launch] 游戏进程退出 version={monitor_version} code={code:?}"
        ));
        if code == Some(0) {
            return;
        }
        let log = crate::diagnose::read_log_tail(&monitor_run_dir);
        // 被信号杀死时 code 为 None，也按异常退出处理（用 -1 占位让诊断走“异常退出”分支）。
        let diag_code = code.or(Some(-1));
        let diagnosis = crate::diagnose::diagnose_with_context(
            &log,
            diag_code,
            &crate::diagnose::DiagnoseContext {
                required_java: monitor_major,
                current_java: monitor_java,
            },
        );
        use tauri::Emitter;
        let _ = app_handle.emit(
            "game-exit",
            serde_json::json!({
                "versionId": monitor_version,
                "code": code,
                "diagnosis": diagnosis,
            }),
        );
    });
    Ok(LaunchResult {
        close_launcher: false,
        monitor_started: false,
        monitor_pid: None,
    })
}

/// 组装完整的启动命令（JVM 参数 + 主类 + 游戏参数）。
pub fn build_command(
    java_path: &str,
    prov: &provision::Provisioned,
    min_memory_mb: u32,
    max_memory_mb: u32,
    optimize_args: &[String],
    extra_jvm_args: &str,
    agent_arg: Option<&str>,
) -> Command {
    let mut cmd = Command::new(java_path);
    // 初始堆 0 表示不固定：不传 -Xms，由 JVM 按需增长，空闲时可以把内存还给系统。
    if min_memory_mb > 0 {
        cmd.arg(format!("-Xms{min_memory_mb}M"));
    }
    cmd.arg(format!("-Xmx{max_memory_mb}M"));
    for arg in optimize_args {
        cmd.arg(arg);
    }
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
            &[],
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
    fn zero_initial_heap_omits_xms() {
        let prov = dummy_prov();
        let cmd = build_command("java", &prov, 0, 2048, &[], "", None);
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(!args.iter().any(|a| a.starts_with("-Xms")), "{args:?}");
        assert!(args.iter().any(|a| a == "-Xmx2048M"));
    }

    #[test]
    fn explicit_initial_heap_keeps_xms() {
        let prov = dummy_prov();
        let cmd = build_command("java", &prov, 1024, 2048, &[], "", None);
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args.iter().any(|a| a == "-Xms1024M"));
    }

    #[test]
    fn no_agent_arg_for_offline() {
        let prov = dummy_prov();
        let cmd = build_command("java", &prov, 1024, 2048, &[], "", None);
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(!args.iter().any(|a| a.starts_with("-javaagent:")));
    }

    #[test]
    fn quick_play_args_cover_world_and_server_targets() {
        assert_eq!(
            quick_play_args("singleplayer", " My World "),
            vec!["--quickPlaySingleplayer", "My World"]
        );
        assert_eq!(
            quick_play_args("multiplayer", "play.example.com:25565"),
            vec!["--quickPlayMultiplayer", "play.example.com:25565"]
        );
        assert_eq!(
            quick_play_args("realms", "12345"),
            vec!["--quickPlayRealms", "12345"]
        );
        // 关闭 / 未知类型 / 空目标时不注入参数，保证普通启动不受影响。
        assert!(quick_play_args("", "x").is_empty());
        assert!(quick_play_args("singleplayer", "   ").is_empty());
        assert!(quick_play_args("unknown", "x").is_empty());
    }

    #[test]
    fn running_instances_are_tracked_independently() {
        let a = "launch-test-running-a";
        let b = "launch-test-running-b";
        assert!(!is_instance_running(a));
        mark_instance_running(a);
        assert!(is_instance_running(a));
        assert!(!is_instance_running(b));
        unmark_instance_running(a);
        assert!(!is_instance_running(a));
    }

    #[test]
    fn quick_play_support_starts_at_1_20() {
        assert!(!quick_play_supported("1.19.4"));
        assert!(!quick_play_supported("1.12.2"));
        assert!(quick_play_supported("1.20"));
        assert!(quick_play_supported("1.20.1"));
        assert!(quick_play_supported("1.21.11"));
        assert!(quick_play_supported("26.4-rc-1"));
        assert!(quick_play_supported("24w45a"));
    }
}
