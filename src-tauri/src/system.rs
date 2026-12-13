//! 物理内存探测与默认内存推荐。
//!
//! 不把“内存越大越好”直接丢给用户：8GB 机器给 3–4GB、16GB 给约 6GB、
//! 32GB 给约 8GB，既给模组留余量，也不把系统压到换页。

use std::sync::OnceLock;

/// 探测到的物理内存（MB）。探测失败时按 8GB 处理，保证启动器仍可用。
pub fn total_memory_mb() -> u64 {
    static CACHE: OnceLock<u64> = OnceLock::new();
    *CACHE.get_or_init(|| {
        let bytes = {
            let mut sys = sysinfo::System::new();
            sys.refresh_memory();
            sys.total_memory()
        };
        if bytes > 0 {
            return (bytes / 1024 / 1024).max(512);
        }
        fallback_total_mb().unwrap_or(8192)
    })
}

/// `sysinfo` 取不到时，用各平台最基础的命令兜底。
fn fallback_total_mb() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kb: u64 = text
            .lines()
            .find(|l| l.starts_with("MemTotal:"))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
        return Some(kb / 1024);
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        let bytes: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        return Some(bytes / 1024 / 1024);
    }
    #[cfg(target_os = "windows")]
    {
        let out = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory",
            ])
            .output()
            .ok()?;
        let bytes: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        return Some(bytes / 1024 / 1024);
    }
    #[allow(unreachable_code)]
    None
}

/// 探测到的逻辑 CPU 核心数。探测失败时按 4 核处理。
pub fn cpu_cores() -> u32 {
    static CACHE: OnceLock<u32> = OnceLock::new();
    *CACHE.get_or_init(|| {
        let mut sys = sysinfo::System::new();
        sys.refresh_cpu_all();
        let n = sys.cpus().len();
        if n > 0 {
            n as u32
        } else {
            fallback_cpu_cores().unwrap_or(4)
        }
    })
}

fn fallback_cpu_cores() -> Option<u32> {
    std::thread::available_parallelism()
        .ok()
        .map(|n| n.get() as u32)
}

/// 根据物理内存给出推荐区间 `(最小, 最大)`，单位 MB。
pub fn recommend(total_mb: u64) -> (u32, u32) {
    match total_mb {
        0..=4096 => (512, 1536),
        4097..=6144 => (1024, 2048),
        6145..=8192 => (2048, 4096),
        8193..=12288 => (2048, 5120),
        12289..=16384 => (3072, 6144),
        16385..=24576 => (4096, 8192),
        _ => (4096, 8192),
    }
}

/// 推荐值的一句话说明，给前端设置页展示。
pub fn advice_note(total_mb: u64) -> String {
    let (min, max) = recommend(total_mb);
    format!(
        "本机物理内存约 {}GB，建议分配 {}–{}MB。给得过大反而可能让系统换页、游戏卡顿。",
        (total_mb as f64 / 1024.0).round() as u64,
        min,
        max
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommendations_follow_machine_memory() {
        assert_eq!(recommend(4096), (512, 1536));
        assert_eq!(recommend(8192), (2048, 4096));
        assert_eq!(recommend(16384), (3072, 6144));
        assert_eq!(recommend(32768), (4096, 8192));
    }

    #[test]
    fn detected_memory_is_plausible() {
        let total = total_memory_mb();
        assert!(total >= 512, "物理内存不应小于 512MB，实际 {total}");
    }
}
