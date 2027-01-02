//! 游戏进程轻量监控程序。
//!
//! 当启动游戏时没有任何托管服务器在运行，启动器在确认游戏进程已经拉起后会退出，
//! 留下本模块以 `--game-monitor <spec.json>` 模式运行（不初始化 Tauri / WebView，
//! 只做等待进程退出与读取少量文件，内存占用很小）：
//! - 游戏正常退出（退出码 0 且没有新的崩溃报告）：监控程序直接退出；
//! - 游戏异常退出：写入退出报告，重新启动启动器并传入 `--game-exit-report`，
//!   由启动器读取日志诊断并弹窗，随后监控程序退出。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorSpec {
    pub version_id: String,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub run_dir: String,
    pub ready_path: String,
    pub report_path: String,
    pub required_java: Option<u32>,
    pub java_major: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorReady {
    pub ok: bool,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingExitReport {
    pub version_id: String,
    pub code: Option<i32>,
    pub run_dir: String,
    #[serde(default)]
    pub required_java: Option<u32>,
    #[serde(default)]
    pub java_major: Option<u32>,
    #[serde(default)]
    pub failed_at_ms: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 先写临时文件再重命名，避免启动器读到只写了一半的 JSON。
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
    fs::write(&tmp, text).map_err(|e| format!("写入失败：{e}"))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("写入失败：{e}")
    })
}

fn has_new_crash_report(run_dir: &Path, since_ms: u64) -> bool {
    let crash_dir = run_dir.join("crash-reports");
    let Ok(entries) = fs::read_dir(&crash_dir) else {
        return false;
    };
    // 留 1 秒时钟误差余量。
    let threshold = since_ms.saturating_sub(1000);
    entries.flatten().any(|entry| {
        let path = entry.path();
        if !path.is_file() {
            return false;
        }
        entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64 >= threshold)
            .unwrap_or(false)
    })
}

fn launch_restarted_launcher(report_path: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("获取启动器路径失败：{e}"))?;
    let mut cmd = Command::new(exe);
    cmd.arg("--game-exit-report")
        .arg(report_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("重新启动启动器失败：{e}"))
}

/// 监控程序入口，返回进程退出码。
pub fn run_monitor(spec_path: &Path) -> i32 {
    let started_ms = now_ms();
    let spec: MonitorSpec = match fs::read_to_string(spec_path)
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()))
    {
        Ok(spec) => spec,
        Err(err) => {
            eprintln!("[monitor] 读取启动参数失败：{err}");
            return 2;
        }
    };
    let ready_path = PathBuf::from(&spec.ready_path);

    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            let ready = MonitorReady {
                ok: false,
                pid: None,
                error: Some(format!("启动游戏进程失败：{err}")),
            };
            let _ = write_json_atomic(&ready_path, &ready);
            return 1;
        }
    };
    let pid = child.id();
    let ready = MonitorReady {
        ok: true,
        pid: Some(pid),
        error: None,
    };
    if let Err(err) = write_json_atomic(&ready_path, &ready) {
        eprintln!("[monitor] 写入启动确认失败：{err}");
    }

    let status = child.wait();
    let code = status.as_ref().ok().and_then(|s| s.code());
    let success = matches!(status, Ok(ref s) if s.success());
    let crash_report = has_new_crash_report(Path::new(&spec.run_dir), started_ms);
    let clean_exit = success && !crash_report;

    if clean_exit {
        let _ = fs::remove_file(spec_path);
        return 0;
    }

    let report = PendingExitReport {
        version_id: spec.version_id.clone(),
        code,
        run_dir: spec.run_dir.clone(),
        required_java: spec.required_java,
        java_major: spec.java_major,
        failed_at_ms: now_ms(),
    };
    let report_path = PathBuf::from(&spec.report_path);
    if let Err(err) = write_json_atomic(&report_path, &report) {
        eprintln!("[monitor] 写入退出报告失败：{err}");
    }
    // 如果游戏刚拉起就崩溃，给原启动器留一点时间完成退出，避免同时出现两个窗口。
    let elapsed = now_ms().saturating_sub(started_ms);
    if elapsed < 1200 {
        std::thread::sleep(Duration::from_millis(1200 - elapsed));
    }
    if let Err(err) = launch_restarted_launcher(&report_path) {
        eprintln!("[monitor] {err}");
    }
    let _ = fs::remove_file(spec_path);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_spec_roundtrip() {
        let spec = MonitorSpec {
            version_id: "1.20.1".into(),
            program: "/usr/bin/java".into(),
            args: vec!["-Xmx2G".into(), "Main".into()],
            cwd: "/tmp/run".into(),
            run_dir: "/tmp/run".into(),
            ready_path: "/tmp/ready.json".into(),
            report_path: "/tmp/report.json".into(),
            required_java: Some(17),
            java_major: Some(17),
        };
        let text = serde_json::to_string(&spec).unwrap();
        let back: MonitorSpec = serde_json::from_str(&text).unwrap();
        assert_eq!(back.version_id, spec.version_id);
        assert_eq!(back.args, spec.args);
        assert_eq!(back.required_java, Some(17));
    }

    #[test]
    fn crash_report_detection_uses_modification_time() {
        let dir = std::env::temp_dir().join(format!("mcw-monitor-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("crash-reports")).unwrap();
        let old_report = dir.join("crash-reports").join("old.txt");
        fs::write(&old_report, "old").unwrap();
        let old_time = SystemTime::now() - Duration::from_secs(3600);
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&old_report) {
            let _ = file.set_modified(old_time);
        }
        let now = now_ms();
        assert!(!has_new_crash_report(&dir, now));
        let fresh = dir.join("crash-reports").join("crash-new.txt");
        fs::write(&fresh, "crash").unwrap();
        assert!(has_new_crash_report(&dir, now));
        let _ = fs::remove_dir_all(&dir);
    }
}
