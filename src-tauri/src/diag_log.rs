//! 启动流程诊断日志：排查「点启动没反应」这类问题时，把每一步写到文件。
//!
//! 前端（点击 → 预检 → 调用启动）和后端（供给 → 选 Java → 拉起进程）都往
//! `logs/launcher-diag.log` 追加带时间戳的行；界面上「启动诊断」按钮可以
//! 直接查看。写盘失败一律忽略，不能影响正常功能。

use std::io::Write;
use std::path::PathBuf;

/// 日志超过这个大小就只保留后半段，避免无限增长。
const MAX_FILE_BYTES: u64 = 512 * 1024;
/// 截断后保留的字符数。
const KEEP_CHARS: usize = 128 * 1024;

fn log_path() -> PathBuf {
    crate::paths::root_dir().join("logs").join("launcher-diag.log")
}

fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("[{secs}]")
}

/// 追加一行诊断信息。
pub fn write(line: &str) {
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "{} {}", stamp(), line);
    }
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.len() > MAX_FILE_BYTES
        && let Ok(text) = std::fs::read_to_string(&path)
    {
        let count = text.chars().count();
        let tail: String = if count > KEEP_CHARS {
            text.chars().skip(count - KEEP_CHARS).collect()
        } else {
            text
        };
        let _ = std::fs::write(&path, tail);
    }
}

/// 读取诊断日志尾部（最多 `max_chars` 个字符）。
pub fn read_tail(max_chars: usize) -> String {
    let path = log_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return String::from("（暂无诊断日志：还没有产生记录）");
    };
    let count = text.chars().count();
    if count <= max_chars {
        text
    } else {
        text.chars().skip(count - max_chars).collect()
    }
}

/// 前端诊断：把界面上的关键步骤追加到同一个文件。
#[tauri::command]
pub fn ui_diag(line: String) {
    // 只收一行的量，避免被传入超大字符串。
    let trimmed: String = line.chars().take(2000).collect();
    write(&trimmed);
}

/// 读取诊断日志（界面「启动诊断」按钮）。
#[tauri::command]
pub fn read_ui_log() -> String {
    read_tail(16 * 1024)
}