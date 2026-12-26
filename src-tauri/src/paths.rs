//! 启动器目录与文件路径解析。
//!
//! 所有运行期数据集中放在用户配置目录下的 `mcweather-launcher/`，
//! 按用途分子目录；首次使用时按需创建。

use std::fs;
use std::path::PathBuf;

/// 启动器数据根目录（不存在时创建）。
pub fn root_dir() -> PathBuf {
    let base = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("mcweather-launcher");
    let _ = fs::create_dir_all(&base);
    base
}

/// 某个子目录的完整路径，并确保其存在。
fn sub(name: &str) -> PathBuf {
    let p = root_dir().join(name);
    let _ = fs::create_dir_all(&p);
    p
}

/// 已下载的游戏版本目录。
pub fn versions_dir() -> PathBuf {
    sub("versions")
}

/// 整合包 / 模组 / 光影 / 资源包 / 世界存放目录。
pub fn mods_dir() -> PathBuf {
    sub("mods")
}
pub fn shaderpacks_dir() -> PathBuf {
    sub("shaderpacks")
}
pub fn resourcepacks_dir() -> PathBuf {
    sub("resourcepacks")
}
pub fn worlds_dir() -> PathBuf {
    sub("worlds")
}
pub fn integrations_dir() -> PathBuf {
    sub("integrations")
}

/// 依赖库缓存（所有实例共享）。
pub fn libraries_dir() -> PathBuf {
    sub("libraries")
}

/// 资源文件目录（objects / indexes / virtual，所有实例共享）。
#[allow(dead_code)]
pub fn assets_dir() -> PathBuf {
    sub("assets")
}

/// 便携 JRE 存放目录。
pub fn jre_dir() -> PathBuf {
    sub("jre")
}

/// 游戏日志目录。
#[allow(dead_code)]
pub fn logs_dir() -> PathBuf {
    sub("logs")
}

/// 下载缓存目录。
#[allow(dead_code)]
pub fn cache_dir() -> PathBuf {
    sub("cache")
}

/// 玩家皮肤 / 头像缓存目录。
pub fn skins_dir() -> PathBuf {
    sub("skins")
}

/// 独立服务器实例目录（每个服务器一个子目录）。
pub fn servers_dir() -> PathBuf {
    sub("servers")
}

/// 联机内核、端口文件与日志目录。
pub fn lan_dir() -> PathBuf {
    sub("lan")
}


/// 录屏输出目录（每个桌面平台通用的 MP4 保存在这里）。
pub fn recordings_dir() -> PathBuf {
    sub("recordings")
}

/// 启动器主配置文件路径。
pub fn config_file() -> PathBuf {
    root_dir().join("launcher.json")
}

/// 账号数据文件路径。
pub fn accounts_file() -> PathBuf {
    root_dir().join("accounts.json")
}
