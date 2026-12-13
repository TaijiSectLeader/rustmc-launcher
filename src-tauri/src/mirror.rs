//! 下载镜像：优先 BMCLAPI，失败自动回退官方源。
//!
//! 只改写已确认有镜像的资源地址：Mojang 官方资源、Forge / NeoForge Maven。
//! Fabric / Quilt 等加载器 Maven 不强行套镜像，避免镜像没有同步时反而更慢。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// BMCLAPI 主站。
pub const BMCLAPI: &str = "https://bmclapi2.bangbang93.com";

/// 缓存镜像开关，避免每下载一个资源文件都读一次 launcher.json。
/// 保存设置时由 `config::save` 主动刷新。
fn prefer_cell() -> &'static std::sync::atomic::AtomicBool {
    static PREFER: std::sync::OnceLock<std::sync::atomic::AtomicBool> = std::sync::OnceLock::new();
    PREFER.get_or_init(|| std::sync::atomic::AtomicBool::new(crate::config::load().prefer_bmclapi))
}

/// 镜像临时不可用时，接下来这段时间直接走官方源。
/// 只影响下载顺序，不改变用户的 `prefer_bmclapi` 设置。
static MIRROR_BAD_UNTIL: AtomicU64 = AtomicU64::new(0);

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 当前是否优先使用 BMCLAPI。
pub fn prefer_mirror() -> bool {
    prefer_cell().load(Ordering::Relaxed)
}

/// 镜像最近一次下载失败：短暂跳过镜像，避免几千个文件逐个重试镜像。
pub fn mark_mirror_failure() {
    MIRROR_BAD_UNTIL.store(now_secs().saturating_add(120), Ordering::Relaxed);
}

fn mirror_available() -> bool {
    MIRROR_BAD_UNTIL.load(Ordering::Relaxed) <= now_secs()
}

/// 设置页保存后刷新镜像开关缓存。
pub fn set_prefer_mirror(value: bool) {
    prefer_cell().store(value, std::sync::atomic::Ordering::Relaxed);
}

/// 按“优先源 → 备用源”的顺序返回候选 URL，并去重。
fn order(primary: String, fallback: Option<String>) -> Vec<String> {
    let mut out = Vec::new();
    if prefer_mirror() && mirror_available() {
        out.push(primary);
        if let Some(f) = fallback {
            out.push(f);
        }
    } else {
        if let Some(f) = fallback {
            out.push(f);
        }
        out.push(primary);
    }
    out.dedup();
    out
}

/// 版本清单候选：BMCLAPI 镜像 + Mojang 官方。
pub fn manifest_urls() -> Vec<String> {
    order(
        format!("{BMCLAPI}/mc/game/version_manifest_v2.json"),
        Some("https://launchermeta.mojang.com/mc/game/version_manifest_v2.json".into()),
    )
}

/// 某个版本的 JSON 候选：BMCLAPI 按版本号取，官方用清单里的原始地址。
pub fn version_json_urls(version_id: &str, official: &str) -> Vec<String> {
    order(
        format!("{BMCLAPI}/version/{version_id}/json"),
        Some(official.to_string()),
    )
}

/// 客户端 jar 候选：BMCLAPI 按版本号取，官方用版本 JSON 里的地址。
pub fn client_jar_urls(version_id: &str, official: &str) -> Vec<String> {
    order(
        format!("{BMCLAPI}/version/{version_id}/client"),
        Some(official.to_string()),
    )
}

/// 原版服务端 jar 候选：BMCLAPI 按版本号取，官方用版本 JSON 里的地址。
pub fn server_jar_urls(version_id: &str, official: &str) -> Vec<String> {
    order(
        format!("{BMCLAPI}/version/{version_id}/server"),
        Some(official.to_string()),
    )
}

/// 把 Mojang / 加载器官方 Maven 地址映射为 BMCLAPI 地址；没有对应规则时返回 `None`。
///
/// 支持：
/// - `libraries.minecraft.net/...` → `bmclapi2.bangbang93.com/maven/...`
/// - `maven.minecraftforge.net/...` → `bmclapi2.bangbang93.com/maven/...`
/// - `neoforged.forgecdn.net/releases/...` → `bmclapi2.bangbang93.com/maven/...`
/// - `resources.download.minecraft.net/xx/hash` → `.../assets/xx/hash`
/// - `launchermeta.mojang.com/v1/packages/.../index.json` 这类资源索引
///   需要版本 id，调用方用 `asset_index_url`。
pub fn bmclapi_for(official: &str) -> Option<String> {
    if let Some(rest) = official.strip_prefix("https://libraries.minecraft.net/") {
        return Some(format!("{BMCLAPI}/maven/{rest}"));
    }
    if let Some(rest) = official.strip_prefix("https://maven.minecraftforge.net/") {
        return Some(format!("{BMCLAPI}/maven/{rest}"));
    }
    if let Some(rest) = official.strip_prefix("https://files.minecraftforge.net/maven/") {
        return Some(format!("{BMCLAPI}/maven/{rest}"));
    }
    if let Some(rest) = official.strip_prefix("https://neoforged.forgecdn.net/releases/") {
        return Some(format!("{BMCLAPI}/maven/{rest}"));
    }
    if let Some(rest) = official.strip_prefix("https://maven.neoforged.net/releases/") {
        return Some(format!("{BMCLAPI}/maven/{rest}"));
    }
    if let Some(rest) = official.strip_prefix("https://resources.download.minecraft.net/") {
        return Some(format!("{BMCLAPI}/assets/{rest}"));
    }
    None
}

/// 资源索引候选：BMCLAPI 用索引 id 取，官方保留原地址。
pub fn asset_index_urls(asset_index_id: &str, official: &str) -> Vec<String> {
    order(
        format!("{BMCLAPI}/assets/indexes/{asset_index_id}.json"),
        Some(official.to_string()),
    )
}

/// 依赖库候选：在 `bmclapi_for` 能识别时补镜像，否则只保留原地址。
pub fn resource_urls(official: &str) -> Vec<String> {
    match bmclapi_for(official) {
        Some(mirror) => order(mirror, Some(official.to_string())),
        None => vec![official.to_string()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_library_and_asset_hosts() {
        assert_eq!(
            bmclapi_for("https://libraries.minecraft.net/net/foo/bar/1.0/bar-1.0.jar"),
            Some(format!("{BMCLAPI}/maven/net/foo/bar/1.0/bar-1.0.jar"))
        );
        assert_eq!(
            bmclapi_for("https://resources.download.minecraft.net/ab/abcdef"),
            Some(format!("{BMCLAPI}/assets/ab/abcdef"))
        );
        assert_eq!(
            bmclapi_for(
                "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.4.29/forge-1.20.1-47.4.29-installer.jar"
            ),
            Some(format!(
                "{BMCLAPI}/maven/net/minecraftforge/forge/1.20.1-47.4.29/forge-1.20.1-47.4.29-installer.jar"
            ))
        );
        assert_eq!(
            bmclapi_for(
                "https://neoforged.forgecdn.net/releases/net/neoforged/neoforge/21.1.172/neoforge-21.1.172-installer.jar"
            ),
            Some(format!(
                "{BMCLAPI}/maven/net/neoforged/neoforge/21.1.172/neoforge-21.1.172-installer.jar"
            ))
        );
        assert!(bmclapi_for("https://maven.fabricmc.net/foo.jar").is_none());
    }
}
