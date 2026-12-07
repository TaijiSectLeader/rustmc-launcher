//! 实例日志与崩溃报告：列出、读取、删除、打开目录。
//!
//! 日志目录和游戏运行目录一致：本启动器实例读实例目录，外部实例读对方的
//! `.minecraft`。读取只允许日志目录下的单层文件名，避免路径穿越。

use serde::Serialize;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_LOG_BYTES: u64 = 12 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceLogItem {
    pub name: String,
    /// log = logs/，crash = crash-reports/
    pub category: String,
    pub size: u64,
    pub modified: u64,
}

fn instance_run_dir(instance_id: &str) -> Result<PathBuf, String> {
    let meta = crate::versions::load_instance(instance_id)
        .ok_or_else(|| format!("找不到实例：{instance_id}"))?;
    Ok(meta.run_dir())
}

fn category_dir(run_dir: &Path, category: &str) -> Result<PathBuf, String> {
    match category {
        "log" => Ok(run_dir.join("logs")),
        "crash" => Ok(run_dir.join("crash-reports")),
        _ => Err(format!("不支持的日志分类：{category}")),
    }
}

fn safe_log_name(name: &str) -> Result<String, String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err("日志文件名无效".into());
    }
    Ok(name.to_string())
}

fn collect_dir(dir: &Path, category: &str, out: &mut Vec<InstanceLogItem>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        // 不跟随符号链接，避免日志列表把实例目录外的文件带进来。
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let modified = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        out.push(InstanceLogItem {
            name,
            category: category.to_string(),
            size: metadata.len(),
            modified,
        });
    }
}

/// 列出实例的 `logs/` 与 `crash-reports/`，按修改时间倒序。
#[tauri::command]
pub fn list_instance_logs(instance_id: String) -> Result<Vec<InstanceLogItem>, String> {
    let run_dir = instance_run_dir(&instance_id)?;
    let mut out = Vec::new();
    collect_dir(&run_dir.join("logs"), "log", &mut out);
    collect_dir(&run_dir.join("crash-reports"), "crash", &mut out);
    out.sort_by_key(|a| std::cmp::Reverse(a.modified));
    Ok(out)
}

/// 读取日志内容；`.gz` 日志自动解压，最多返回 12MB 文本。
#[tauri::command]
pub fn read_instance_log(
    instance_id: String,
    category: String,
    name: String,
) -> Result<String, String> {
    let run_dir = instance_run_dir(&instance_id)?;
    let dir = category_dir(&run_dir, &category)?;
    let name = safe_log_name(&name)?;
    let path = dir.join(&name);
    let metadata = fs::metadata(&path).map_err(|e| format!("读取日志信息失败：{e}"))?;
    if !metadata.is_file() {
        return Err("日志文件不存在".into());
    }
    if metadata.len() > MAX_LOG_BYTES {
        return Err(format!(
            "日志超过 {}MB，请直接用文件管理器打开",
            MAX_LOG_BYTES / 1024 / 1024
        ));
    }
    let mut bytes = Vec::new();
    if name.to_ascii_lowercase().ends_with(".gz") {
        let file = fs::File::open(&path).map_err(|e| format!("打开日志失败：{e}"))?;
        let mut decoder = flate2::read::GzDecoder::new(file);
        decoder
            .by_ref()
            .take(MAX_LOG_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("解压日志失败：{e}"))?;
    } else {
        fs::File::open(&path)
            .map_err(|e| format!("打开日志失败：{e}"))?
            .take(MAX_LOG_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("读取日志失败：{e}"))?;
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// 删除一个日志或崩溃报告。
#[tauri::command]
pub fn delete_instance_log(
    instance_id: String,
    category: String,
    name: String,
) -> Result<(), String> {
    let run_dir = instance_run_dir(&instance_id)?;
    let dir = category_dir(&run_dir, &category)?;
    let name = safe_log_name(&name)?;
    let path = dir.join(&name);
    if !path.is_file() {
        return Err("日志文件不存在".into());
    }
    fs::remove_file(path).map_err(|e| format!("删除日志失败：{e}"))
}

/// 在系统文件管理器中打开日志目录。
#[tauri::command]
pub fn open_instance_logs_dir(instance_id: String, category: String) -> Result<(), String> {
    let run_dir = instance_run_dir(&instance_id)?;
    let dir = category_dir(&run_dir, &category)?;
    fs::create_dir_all(&dir).map_err(|e| format!("创建日志目录失败：{e}"))?;
    crate::content::open_folder(&dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal() {
        assert!(safe_log_name("../secret").is_err());
        assert!(safe_log_name("a/b.log").is_err());
        assert!(safe_log_name("..").is_err());
        assert_eq!(safe_log_name("latest.log").unwrap(), "latest.log");
    }
}
