//! 全屏录屏（桌面端）：
//! - Linux：ffmpeg `x11grab` 抓取当前 X11 桌面；
//! - Windows：ffmpeg `gdigrab` 抓取整个桌面；
//! - macOS：ffmpeg `avfoundation` 抓取屏幕设备（自动探测屏幕索引）。
//!
//! 录屏在独立 ffmpeg 子进程中进行，启动器切到其他页面或游戏窗口置前都不会中断；
//! 停止时向 ffmpeg 标准输入写入 `q`，让它正常写完 MP4 索引后退出。
//! 输出为 H.264 + yuv420p 的 MP4，保存在启动器数据目录的 `recordings/` 下。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::Serialize;

#[derive(Default)]
pub struct RecordingState {
    inner: Mutex<Option<ActiveRecording>>,
}

struct ActiveRecording {
    child: Child,
    path: PathBuf,
    log_path: PathBuf,
    started: Instant,
    fps: u32,
    quality: String,
    resolution: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStatus {
    pub active: bool,
    /// 正在录制或最近一次完成的文件路径。
    pub path: String,
    pub file_name: String,
    pub elapsed_secs: u64,
    pub size_bytes: u64,
    pub output_dir: String,
    pub ffmpeg: bool,
    pub platform: String,
    pub fps: u32,
    pub quality: String,
    pub resolution: String,
    /// 录屏进程异常退出时的错误信息（前端用来提示）。
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedFile {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub modified: Option<u64>,
}

fn platform_name() -> String {
    if cfg!(target_os = "windows") {
        "windows".into()
    } else if cfg!(target_os = "macos") {
        "macos".into()
    } else {
        "linux".into()
    }
}

/// 解析清晰度选项为缩放后的高度；`original` 表示保持原分辨率。
fn resolution_height(resolution: &str) -> Option<u32> {
    match resolution.trim().to_ascii_lowercase().as_str() {
        "1080p" => Some(1080),
        "720p" => Some(720),
        "480p" => Some(480),
        _ => None,
    }
}

/// 质量档位映射到 x264 CRF（越小越清晰、文件越大）。
fn quality_crf(quality: &str) -> u32 {
    match quality.trim().to_ascii_lowercase().as_str() {
        "high" => 18,
        "low" => 28,
        _ => 23,
    }
}

/// 文件名里只允许时间戳与固定前缀，避免任何路径穿越风险。
fn unique_output_path(dir: &Path) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
    let mut path = dir.join(format!("mcweather_{stamp}.mp4"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("mcweather_{stamp}_{n}.mp4"));
        n += 1;
    }
    path
}

fn append_common_output_args(args: &mut Vec<String>, quality: &str, resolution: &str, out: &Path) {
    let crf = quality_crf(quality);
    if let Some(height) = resolution_height(resolution) {
        args.extend([
            "-vf".into(),
            format!("scale=-2:{height}:flags=lanczos"),
        ]);
    }
    args.extend([
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "veryfast".into(),
        "-crf".into(),
        crf.to_string(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-movflags".into(),
        "+faststart".into(),
        "-an".into(),
        "-y".into(),
        out.to_string_lossy().to_string(),
    ]);
}

fn build_linux_args(display: &str, fps: u32, quality: &str, resolution: &str, out: &Path) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "x11grab".into(),
        "-framerate".into(),
        fps.to_string(),
        "-i".into(),
        display.to_string(),
    ];
    append_common_output_args(&mut args, quality, resolution, out);
    args
}

fn build_windows_args(fps: u32, quality: &str, resolution: &str, out: &Path) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "gdigrab".into(),
        "-framerate".into(),
        fps.to_string(),
        "-i".into(),
        "desktop".into(),
    ];
    append_common_output_args(&mut args, quality, resolution, out);
    args
}

fn build_macos_args(screen_index: u32, fps: u32, quality: &str, resolution: &str, out: &Path) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "avfoundation".into(),
        "-capture_cursor".into(),
        "1".into(),
        "-framerate".into(),
        fps.to_string(),
        "-i".into(),
        format!("{screen_index}:none"),
    ];
    append_common_output_args(&mut args, quality, resolution, out);
    args
}

#[cfg(target_os = "macos")]
fn detect_macos_screen_index() -> Result<u32, String> {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""])
        .output()
        .map_err(|e| format!("无法执行 ffmpeg：{e}"))?;
    let text = String::from_utf8_lossy(&output.stderr);
    for line in text.lines() {
        if line.contains("Capture screen") {
            if let Some(start) = line.find('[') {
                if let Some(end) = line[start + 1..].find(']') {
                    if let Ok(index) = line[start + 1..start + 1 + end].trim().parse::<u32>() {
                        return Ok(index);
                    }
                }
            }
        }
    }
    Err("未找到 macOS 屏幕采集设备（请在系统设置里授予终端/启动器「屏幕录制」权限后重试）".into())
}

#[cfg(not(target_os = "macos"))]
fn detect_macos_screen_index() -> Result<u32, String> {
    Err("当前平台不支持 avfoundation".into())
}

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn read_log_tail(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    let trimmed = text.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 800 {
        trimmed.to_string()
    } else {
        chars[chars.len() - 800..].iter().collect()
    }
}

fn tail_error(log: &str) -> String {
    let msg = log.trim();
    if msg.is_empty() {
        "ffmpeg 没有输出错误信息".into()
    } else {
        msg.lines().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ")
    }
}

fn snapshot(inner: &Mutex<Option<ActiveRecording>>) -> RecordingStatus {
    let dir = crate::paths::recordings_dir();
    let ffmpeg = ffmpeg_available();
    let mut guard = inner.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(rec) = guard.as_mut() {
        match rec.child.try_wait() {
            Ok(Some(exit)) => {
                let log = read_log_tail(&rec.log_path);
                let size = fs::metadata(&rec.path).map(|m| m.len()).unwrap_or(0);
                let failed = !exit.success() || size == 0;
                let err = if failed {
                    if size == 0 {
                        let _ = fs::remove_file(&rec.path);
                    }
                    Some(format!("录屏进程已退出：{}", tail_error(&log)))
                } else {
                    None
                };
                let status = RecordingStatus {
                    active: false,
                    path: if failed { String::new() } else { rec.path.to_string_lossy().to_string() },
                    file_name: if failed { String::new() } else { rec.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() },
                    elapsed_secs: rec.started.elapsed().as_secs(),
                    size_bytes: size,
                    output_dir: dir.to_string_lossy().to_string(),
                    ffmpeg,
                    platform: platform_name(),
                    fps: rec.fps,
                    quality: rec.quality.clone(),
                    resolution: rec.resolution.clone(),
                    error: err,
                };
                let _ = fs::remove_file(&rec.log_path);
                *guard = None;
                return status;
            }
            Ok(None) => {
                let size = fs::metadata(&rec.path).map(|m| m.len()).unwrap_or(0);
                return RecordingStatus {
                    active: true,
                    path: rec.path.to_string_lossy().to_string(),
                    file_name: rec.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                    elapsed_secs: rec.started.elapsed().as_secs(),
                    size_bytes: size,
                    output_dir: dir.to_string_lossy().to_string(),
                    ffmpeg,
                    platform: platform_name(),
                    fps: rec.fps,
                    quality: rec.quality.clone(),
                    resolution: rec.resolution.clone(),
                    error: None,
                };
            }
            Err(e) => {
                let fps = rec.fps;
                let quality = rec.quality.clone();
                let resolution = rec.resolution.clone();
                let _ = rec.child.kill();
                *guard = None;
                return RecordingStatus {
                    active: false,
                    path: String::new(),
                    file_name: String::new(),
                    elapsed_secs: 0,
                    size_bytes: 0,
                    output_dir: dir.to_string_lossy().to_string(),
                    ffmpeg,
                    platform: platform_name(),
                    fps,
                    quality,
                    resolution,
                    error: Some(format!("检查录屏进程失败：{e}")),
                };
            }
        }
    }
    RecordingStatus {
        active: false,
        path: String::new(),
        file_name: String::new(),
        elapsed_secs: 0,
        size_bytes: 0,
        output_dir: dir.to_string_lossy().to_string(),
        ffmpeg,
        platform: platform_name(),
        fps: 30,
        quality: "medium".into(),
        resolution: "original".into(),
        error: None,
    }
}

/// 查询录屏状态。若 ffmpeg 进程已经退出，会自动清理状态并返回错误原因。
#[tauri::command]
pub fn recording_status(state: tauri::State<'_, RecordingState>) -> RecordingStatus {
    snapshot(&state.inner)
}

/// 开始全屏录屏。`fps` 限制在 10–120；`quality` 为 high/medium/low；
/// `resolution` 为 original/1080p/720p/480p。
#[tauri::command]
pub fn recording_start(
    state: tauri::State<'_, RecordingState>,
    fps: Option<u32>,
    quality: Option<String>,
    resolution: Option<String>,
) -> Result<RecordingStatus, String> {
    let fps = fps.unwrap_or(30).clamp(10, 120);
    let quality = quality.unwrap_or_else(|| "medium".into());
    let quality = match quality.as_str() {
        "high" | "low" | "medium" => quality,
        _ => "medium".into(),
    };
    let resolution = resolution.unwrap_or_else(|| "original".into());
    let resolution = match resolution.as_str() {
        "original" | "1080p" | "720p" | "480p" => resolution,
        _ => "original".into(),
    };

    if !ffmpeg_available() {
        return Err("未检测到 ffmpeg。请先安装 ffmpeg（Linux：sudo apt install ffmpeg；Windows：winget install Gyan.FFmpeg；macOS：brew install ffmpeg）后再录屏。".into());
    }

    let dir = crate::paths::recordings_dir();
    let out = unique_output_path(&dir);
    let log_path = dir.join(".ffmpeg-recording.log");
    let _ = fs::remove_file(&log_path);

    let args: Vec<String> = if cfg!(target_os = "windows") {
        build_windows_args(fps, &quality, &resolution, &out)
    } else if cfg!(target_os = "macos") {
        let idx = detect_macos_screen_index()?;
        build_macos_args(idx, fps, &quality, &resolution, &out)
    } else {
        let display = std::env::var("DISPLAY").unwrap_or_default();
        if display.trim().is_empty() {
            return Err("当前没有可用的 X11 显示（纯 Wayland 会话无法用 ffmpeg 直接抓屏）。请切换到 X11/XWayland 会话后重试。".into());
        }
        build_linux_args(display.trim(), fps, &quality, &resolution, &out)
    };

    let log_file_err = File::create(&log_path).map_err(|e| format!("创建录屏日志失败：{e}"))?;

    let mut guard = state.inner.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(rec) = guard.as_mut() {
        if matches!(rec.child.try_wait(), Ok(None)) {
            return Err("已经在录屏中，请先停止当前录屏。".into());
        }
        *guard = None;
    }

    let child = Command::new("ffmpeg")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log_file_err))
        .spawn()
        .map_err(|e| format!("启动 ffmpeg 失败：{e}"))?;

    *guard = Some(ActiveRecording {
        child,
        path: out.clone(),
        log_path,
        started: Instant::now(),
        fps,
        quality: quality.clone(),
        resolution: resolution.clone(),
    });

    drop(guard);

    // 给 ffmpeg 一点时间完成设备初始化；初始化失败时直接把错误带回去。
    std::thread::sleep(Duration::from_millis(450));
    let status = snapshot(&state.inner);
    if !status.active {
        return Err(status.error.unwrap_or_else(|| "录屏启动失败".into()));
    }
    Ok(status)
}

/// 停止录屏并等待 MP4 写完。返回生成文件的路径与大小。
#[tauri::command]
pub fn recording_stop(state: tauri::State<'_, RecordingState>) -> Result<RecordingStatus, String> {
    let dir = crate::paths::recordings_dir();
    let ffmpeg = ffmpeg_available();
    let mut guard = state.inner.lock().unwrap_or_else(|e| e.into_inner());
    let mut rec = guard.take().ok_or_else(|| "当前没有在录屏".to_string())?;

    if let Some(mut stdin) = rec.child.stdin.take() {
        let _ = stdin.write_all(b"q\n");
        let _ = stdin.flush();
    }

    let deadline = Instant::now() + Duration::from_secs(6);
    let mut exit_success = false;
    loop {
        match rec.child.try_wait() {
            Ok(Some(status)) => {
                exit_success = status.success();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = rec.child.kill();
                    let _ = rec.child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => break,
        }
    }

    let log = read_log_tail(&rec.log_path);
    let _ = fs::remove_file(&rec.log_path);
    let size = fs::metadata(&rec.path).map(|m| m.len()).unwrap_or(0);
    let elapsed = rec.started.elapsed().as_secs();

    if !exit_success || size == 0 {
        let _ = fs::remove_file(&rec.path);
        return Err(format!("录屏失败：{}", tail_error(&log)));
    }

    Ok(RecordingStatus {
        active: false,
        path: rec.path.to_string_lossy().to_string(),
        file_name: rec.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        elapsed_secs: elapsed,
        size_bytes: size,
        output_dir: dir.to_string_lossy().to_string(),
        ffmpeg,
        platform: platform_name(),
        fps: rec.fps,
        quality: rec.quality,
        resolution: rec.resolution,
        error: None,
    })
}

/// 列出已保存的录屏文件（按修改时间倒序）。
#[tauri::command]
pub fn recording_list() -> Vec<RecordedFile> {
    let dir = crate::paths::recordings_dir();
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_mp4 = path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("mp4")).unwrap_or(false);
            if !is_mp4 || !path.is_file() {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs());
            files.push(RecordedFile {
                name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                path: path.to_string_lossy().to_string(),
                size_bytes: meta.len(),
                modified,
            });
        }
    }
    files.sort_by_key(|a| std::cmp::Reverse(a.modified));
    files
}

/// 删除一条已保存的录屏。
#[tauri::command]
pub fn recording_delete(path: String) -> Result<(), String> {
    let dir = crate::paths::recordings_dir();
    let target = PathBuf::from(&path);
    let canon_dir = fs::canonicalize(&dir).map_err(|e| format!("无法定位录屏目录：{e}"))?;
    let canon = fs::canonicalize(&target).map_err(|e| format!("找不到录屏文件：{e}"))?;
    if !canon.starts_with(&canon_dir) {
        return Err("只能删除录屏目录内的文件".into());
    }
    fs::remove_file(&canon).map_err(|e| format!("删除录屏失败：{e}"))
}

/// 打开录屏保存目录。
#[tauri::command]
pub fn recording_open_dir() -> Result<(), String> {
    let dir = crate::paths::recordings_dir();
    let _ = fs::create_dir_all(&dir);
    #[cfg(target_os = "windows")]
    {
        let status = Command::new("explorer").arg(&dir).status();
        return status.map(|_| ()).map_err(|e| format!("打开目录失败：{e}"));
    }
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("open").arg(&dir).status();
        return status.map(|_| ()).map_err(|e| format!("打开目录失败：{e}"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let status = Command::new("xdg-open").arg(&dir).status();
        return status.map(|_| ()).map_err(|e| format!("打开目录失败：{e}"));
    }
    #[allow(unreachable_code)]
    Err("当前平台无法打开目录".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_mapping() {
        assert_eq!(resolution_height("original"), None);
        assert_eq!(resolution_height("1080p"), Some(1080));
        assert_eq!(resolution_height("720p"), Some(720));
        assert_eq!(resolution_height("480p"), Some(480));
        assert_eq!(resolution_height("garbage"), None);
    }

    #[test]
    fn quality_mapping() {
        assert_eq!(quality_crf("high"), 18);
        assert_eq!(quality_crf("medium"), 23);
        assert_eq!(quality_crf("low"), 28);
    }

    #[test]
    fn linux_args_capture_display_and_encode_h264() {
        let out = Path::new("/tmp/test-recording.mp4");
        let args = build_linux_args(":99", 30, "high", "720p", out);
        let joined = args.join(" ");
        assert!(joined.contains("-f x11grab"));
        assert!(joined.contains("-i :99"));
        assert!(joined.contains("scale=-2:720:flags=lanczos"));
        assert!(joined.contains("-c:v libx264"));
        assert!(joined.contains("-crf 18"));
        assert!(joined.contains("-pix_fmt yuv420p"));
        assert!(args.last().unwrap().ends_with("test-recording.mp4"));
    }

    #[test]
    fn windows_and_macos_args_use_native_capture() {
        let out = Path::new("C:\\tmp\\rec.mp4");
        let win = build_windows_args(60, "low", "original", out).join(" ");
        assert!(win.contains("-f gdigrab"));
        assert!(win.contains("-i desktop"));
        assert!(win.contains("-crf 28"));
        let mac = build_macos_args(2, 30, "medium", "1080p", Path::new("/tmp/rec.mp4")).join(" ");
        assert!(mac.contains("-f avfoundation"));
        assert!(mac.contains("-i 2:none"));
        assert!(mac.contains("scale=-2:1080:flags=lanczos"));
    }

    #[test]
    fn unique_output_path_avoids_overwrite() {
        let dir = std::env::temp_dir().join(format!("mcw-record-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let first = unique_output_path(&dir);
        File::create(&first).unwrap();
        let second = unique_output_path(&dir);
        assert_ne!(first, second);
        assert!(second.file_name().unwrap().to_string_lossy().contains('_'));
        let _ = fs::remove_dir_all(&dir);
    }
}
