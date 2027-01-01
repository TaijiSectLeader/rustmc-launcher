//! 下载镜像：优先 BMCLAPI，失败自动回退官方源。
//!
//! 只改写已确认有镜像的资源地址：Mojang 官方资源、Forge / NeoForge Maven。
//! Fabric / Quilt 等加载器 Maven 不强行套镜像，避免镜像没有同步时反而更慢。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// BMCLAPI 主站。
pub const BMCLAPI: &str = "https://bmclapi2.bangbang93.com";

/// 自动测速用的小资源（`minecraft/sounds/mob/chicken/step1.ogg`，3702 字节）。
/// 资源对象按哈希永久保存在官方 CDN 和 BMCLAPI 上，适合用来实测两条线路。
const PROBE_ASSET_HASH: &str = "e0f0ba416a5744036e11bb6a5fc5ac4b8c461873";
const PROBE_ASSET_SIZE: usize = 3702;
const OFFICIAL_ASSETS: &str = "https://resources.download.minecraft.net";
/// 自动测速结果保持多久（秒）。期间新开的安装直接复用结果，不再重复探测。
const AUTO_PROBE_TTL: u64 = 180;

/// 缓存镜像开关，避免每下载一个资源文件都读一次 launcher.json。
/// 保存设置时由 `config::save` 主动刷新。
fn prefer_cell() -> &'static std::sync::atomic::AtomicBool {
    static PREFER: std::sync::OnceLock<std::sync::atomic::AtomicBool> = std::sync::OnceLock::new();
    PREFER.get_or_init(|| std::sync::atomic::AtomicBool::new(crate::config::load().prefer_bmclapi))
}

/// 镜像临时不可用时，接下来这段时间直接走官方源。
/// 只影响下载顺序，不改变用户的 `prefer_bmclapi` 设置。
static MIRROR_BAD_UNTIL: AtomicU64 = AtomicU64::new(0);
/// 自动测速判定官方源更快时，到该时间戳之前优先官方源。
static AUTO_OFFICIAL_UNTIL: AtomicU64 = AtomicU64::new(0);
/// 上次自动测速完成的时间。
static AUTO_PROBED_AT: AtomicU64 = AtomicU64::new(0);
/// 串行化并发触发的测速，避免一次安装里同时发出多轮探测请求。
static PROBE_GATE: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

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
/// 只跳过 45 秒，镜像恢复后能较快重新用回国内线路。
pub fn mark_mirror_failure() {
    MIRROR_BAD_UNTIL.store(now_secs().saturating_add(45), Ordering::Relaxed);
}

fn mirror_available() -> bool {
    MIRROR_BAD_UNTIL.load(Ordering::Relaxed) <= now_secs()
}

fn auto_official() -> bool {
    AUTO_OFFICIAL_UNTIL.load(Ordering::Relaxed) > now_secs()
}

async fn probe_asset(client: &reqwest::Client, url: &str) -> Result<(), String> {
    let resp = client
        .get(url)
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() != PROBE_ASSET_SIZE {
        return Err(format!("探测资源长度异常：{}", bytes.len()));
    }
    Ok(())
}

/// 像 HMCL 的“自动选择下载源”一样，在安装前同时测 BMCLAPI 与官方资源 CDN
/// 的实际下载速度，谁先成功取回探测资源就优先用谁。
///
/// 结果缓存 180 秒；用户关闭了 `prefer_bmclapi` 时直接使用官方源，不探测。
pub async fn auto_select_source(client: &reqwest::Client) {
    if !prefer_mirror() {
        return;
    }
    let now = now_secs();
    let probed = AUTO_PROBED_AT.load(Ordering::Relaxed);
    if probed > 0 && now.saturating_sub(probed) < AUTO_PROBE_TTL {
        return;
    }
    let gate = PROBE_GATE.get_or_init(|| tokio::sync::Mutex::new(()));
    let _guard = gate.lock().await;
    let now = now_secs();
    let probed = AUTO_PROBED_AT.load(Ordering::Relaxed);
    if probed > 0 && now.saturating_sub(probed) < AUTO_PROBE_TTL {
        return;
    }
    let rel = format!("{}/{}/{}", &PROBE_ASSET_HASH[..2], PROBE_ASSET_HASH, PROBE_ASSET_HASH);
    let mirror_url = format!("{BMCLAPI}/assets/{rel}");
    let official_url = format!("{OFFICIAL_ASSETS}/{rel}");
    let mirror_f = probe_asset(client, &mirror_url);
    let official_f = probe_asset(client, &official_url);
    tokio::pin!(mirror_f);
    tokio::pin!(official_f);
    let winner: Option<bool> = tokio::select! {
        r = &mut mirror_f => match r {
            Ok(()) => Some(false),
            Err(_) => official_f.await.ok().map(|_| true),
        },
        r = &mut official_f => match r {
            Ok(()) => Some(true),
            Err(_) => mirror_f.await.ok().map(|_| false),
        },
    };
    match winner {
        Some(true) => AUTO_OFFICIAL_UNTIL.store(now.saturating_add(AUTO_PROBE_TTL), Ordering::Relaxed),
        Some(false) => AUTO_OFFICIAL_UNTIL.store(0, Ordering::Relaxed),
        None => {}
    }
    AUTO_PROBED_AT.store(now, Ordering::Relaxed);
}

/// 设置页保存后刷新镜像开关缓存。
pub fn set_prefer_mirror(value: bool) {
    prefer_cell().store(value, std::sync::atomic::Ordering::Relaxed);
}

/// 按“优先源 → 备用源”的顺序返回候选 URL，并去重。
fn order(primary: String, fallback: Option<String>) -> Vec<String> {
    let mut out = Vec::new();
    if prefer_mirror() && mirror_available() && !auto_official() {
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
