//! 游戏优化：硬件画像、JVM 调优参数、性能模组清单与一键安装。
//!
//! 目标是让“卡顿”这类模糊反馈有具体抓手：
//! 1. JVM 层：按 Java 主版本选择合适的 GC 与停顿目标，不写会拖慢启动的激进参数；
//! 2. 游戏层：把 `options.txt` 里真正吃性能的渲染项调低（见 `options::apply_tuning`）；
//! 3. 模组层：按加载器推荐成熟的性能模组并一键安装，依赖由内容接口自动补齐。
//!
//! 所有 JVM 参数都只在“启动器托管”模式下追加，用户自己填的 JVM 参数排在后面，
//! 后写的同名参数会覆盖前面的，因此不会被启动器锁死。

use std::collections::HashMap;

use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};

use crate::content;

/* ---------------- 硬件 ---------------- */

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HardwareProfile {
    pub cpu_cores: u32,
    pub total_memory_mb: u64,
    /// 已检测到的 Java 主版本列表（去重后升序）。
    pub java_majors: Vec<u32>,
    pub os: String,
    pub arch: String,
}

fn hardware_profile() -> HardwareProfile {
    let mut majors: Vec<u32> = crate::java::detect_java()
        .into_iter()
        .map(|entry| entry.major)
        .collect();
    majors.sort_unstable();
    majors.dedup();
    HardwareProfile {
        cpu_cores: crate::system::cpu_cores(),
        total_memory_mb: crate::system::total_memory_mb(),
        java_majors: majors,
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    }
}

/* ---------------- JVM 调优 ---------------- */

/// GC 策略：auto / g1 / zgc / serial。
///
/// auto 统一用 G1（Java 8 起可用，常驻内存比 ZGC 低）；ZGC 只在用户手动选择时启用。
/// 这和 HMCL 的默认做法一致：HMCL 默认只开 G1，不会自动切 ZGC。
pub fn effective_gc(selected: &str, _preset: &str, major: u32) -> &'static str {
    match selected {
        "g1" => "g1",
        "serial" => "serial",
        // Java 15 以前 ZGC 还带实验标记，不冒险。
        "zgc" if major >= 15 => "zgc",
        "zgc" => "g1",
        _ => "g1",
    }
}

/// 生成追加到 java 命令行的优化参数（不含用户自己填的参数）。
///
/// G1 参数取自 HMCL 默认生成的优化项（`G1MixedGCCountTarget=5`、`G1NewSizePercent=20`、
/// `G1ReservePercent=20`、`G1HeapRegionSize=32m`、`MaxGCPauseMillis`），并按内存占用做了取舍：
///
/// - 不再自动打开 `AlwaysPreTouch`：预触碰会把整个堆都驻留进物理内存；
/// - 不追加 `DisableExplicitGC`：模组主动调用 `System.gc()` 时仍能把空堆还回来；
/// - `lowmem` 档把 `MaxHeapFreeRatio` / `MinHeapFreeRatio` 调低，并在 Java 12+ 打开
///   `G1PeriodicGCInterval`，游戏空闲（一段时间没有 GC）时触发会收缩堆的 GC；
/// - Java 25/26 打开紧凑对象头（HMCL 同样只在 25–26 开启），对象头从 12–16 字节压到 8 字节。
pub fn jvm_args(preset: &str, gc_selected: &str, pre_touch: bool, major: u32) -> Vec<String> {
    if preset.is_empty() || preset == "off" {
        return Vec::new();
    }
    let gc = effective_gc(gc_selected, preset, major);
    let mut args: Vec<String> = Vec::new();

    match gc {
        "zgc" => {
            args.push("-XX:+UseZGC".into());
            // Java 23 起分代 ZGC 成为默认，再加这个参数会被判为过时选项。
            if (21..=22).contains(&major) {
                args.push("-XX:+ZGenerational".into());
            }
            if pre_touch {
                args.push("-XX:+AlwaysPreTouch".into());
            }
        }
        "serial" => {
            args.push("-XX:+UseSerialGC".into());
            if pre_touch {
                args.push("-XX:+AlwaysPreTouch".into());
            }
        }
        _ => {
            // 与 HMCL 默认生成的 G1 参数保持一致。
            args.push("-XX:+UnlockExperimentalVMOptions".into());
            args.push("-XX:+UnlockDiagnosticVMOptions".into());
            args.push("-XX:+UseG1GC".into());
            let pause = match preset {
                "performance" => 30,
                "extreme" => 20,
                _ => 50,
            };
            args.push(format!("-XX:MaxGCPauseMillis={pause}"));
            args.push("-XX:+ParallelRefProcEnabled".into());
            // 能明显降低模组包里的字符串占用。
            args.push("-XX:+UseStringDeduplication".into());
            args.push("-XX:G1MixedGCCountTarget=5".into());
            args.push("-XX:G1NewSizePercent=20".into());
            args.push("-XX:G1ReservePercent=20".into());
            args.push("-XX:G1HeapRegionSize=32m".into());
            if preset == "lowmem" {
                // 空闲后把空出来的堆还给系统。G1PeriodicGCInterval 是 Java 12 才有的参数。
                args.push("-XX:MaxHeapFreeRatio=40".into());
                args.push("-XX:MinHeapFreeRatio=10".into());
                if major >= 12 {
                    args.push("-XX:G1PeriodicGCInterval=60000".into());
                }
            }
            if pre_touch {
                args.push("-XX:+AlwaysPreTouch".into());
            }
        }
    }
    // 紧凑对象头：HMCL 只在 Java 25/26 上开启。
    if (25..=26).contains(&major) {
        if !args.iter().any(|a| a == "-XX:+UnlockExperimentalVMOptions") {
            args.push("-XX:+UnlockExperimentalVMOptions".into());
        }
        args.push("-XX:+UseCompactObjectHeaders".into());
    }
    args
}

/// 命令：预览某个 Java 主版本会追加哪些参数。
#[tauri::command]
pub fn preview_optimize_args(
    preset: String,
    gc: String,
    pre_touch: bool,
    java_major: u32,
) -> Vec<String> {
    jvm_args(&preset, &gc, pre_touch, java_major)
}

/* ---------------- 性能模组清单 ---------------- */

/// 一条性能模组推荐。
struct PerfModDef {
    slug: &'static str,
    name: &'static str,
    summary: &'static str,
    /// render / logic / memory / network / misc
    group: &'static str,
    /// 支持该模组的加载器（小写）。
    loaders: &'static [&'static str],
    /// 检测已安装时比对的 mod id（含移植版互相 provides 的 id）。
    detect_ids: &'static [&'static str],
    /// 进阶项：收益大但兼容风险略高，默认不勾选。
    advanced: bool,
}

const PERF_MODS: &[PerfModDef] = &[
    PerfModDef {
        slug: "sodium",
        name: "钠 Sodium",
        summary: "重写渲染管线，帧数提升最明显的一项，几乎必装。",
        group: "render",
        loaders: &["fabric", "quilt", "neoforge"],
        detect_ids: &["sodium"],
        advanced: false,
    },
    PerfModDef {
        slug: "lithium",
        name: "锂 Lithium",
        summary: "优化实体、AI、方块刻等游戏逻辑，降低 CPU 占用。",
        group: "logic",
        loaders: &["fabric", "quilt"],
        detect_ids: &["lithium"],
        advanced: false,
    },
    PerfModDef {
        slug: "ferrite-core",
        name: "铁氧体 FerriteCore",
        summary: "压缩方块状态与模型占用的内存，模组包收益明显。",
        group: "memory",
        loaders: &["fabric", "quilt", "forge", "neoforge"],
        detect_ids: &["ferritecore"],
        advanced: false,
    },
    PerfModDef {
        slug: "entityculling",
        name: "实体剔除 EntityCulling",
        summary: "用可见性判断跳过看不见的实体渲染。",
        group: "render",
        loaders: &["fabric", "quilt", "forge", "neoforge"],
        detect_ids: &["entityculling"],
        advanced: false,
    },
    PerfModDef {
        slug: "immediatelyfast",
        name: "立即渲染 ImmediatelyFast",
        summary: "收敛立即模式绘制，界面、HUD 和粒子密集场景更顺。",
        group: "render",
        loaders: &["fabric", "quilt", "neoforge"],
        detect_ids: &["immediatelyfast"],
        advanced: false,
    },
    PerfModDef {
        slug: "moreculling",
        name: "更多剔除 MoreCulling",
        summary: "更激进的面剔除，地形帧数更高，和 Sodium 搭配使用。",
        group: "render",
        loaders: &["fabric", "quilt"],
        detect_ids: &["moreculling"],
        advanced: false,
    },
    PerfModDef {
        slug: "modernfix",
        name: "ModernFix",
        summary: "加速资源加载、降低内存占用，并修掉一批已知卡顿点。",
        group: "misc",
        loaders: &["fabric", "quilt", "forge", "neoforge"],
        detect_ids: &["modernfix"],
        advanced: false,
    },
    PerfModDef {
        slug: "lightspeedre",
        name: "LightSpeedRe 光速版",
        summary: "启动优化：缓存并并行化整合包加载时的资源与文件读取，作者称可缩短 48%–71% 启动时间（Forge 1.20.1 / NeoForge 1.21.1 等）。",
        group: "startup",
        loaders: &["fabric", "forge", "neoforge"],
        detect_ids: &["lightspeed"],
        advanced: false,
    },
    PerfModDef {
        slug: "badoptimizations",
        name: "BadOptimizations",
        summary: "杂项渲染与逻辑微优化，和 Sodium 系列互补。",
        group: "misc",
        loaders: &["fabric", "quilt", "neoforge"],
        detect_ids: &["badoptimizations"],
        advanced: false,
    },
    PerfModDef {
        slug: "memoryleakfix",
        name: "MemoryLeakFix",
        summary: "修补原版与常见模组的内存泄漏，长时间游戏更稳。",
        group: "memory",
        loaders: &["fabric", "quilt", "forge"],
        detect_ids: &["memoryleakfix"],
        advanced: false,
    },
    PerfModDef {
        slug: "clumps",
        name: "Clumps",
        summary: "把散落的经验球合并成一颗，减少实体与掉落物运算。",
        group: "misc",
        loaders: &["fabric", "quilt", "forge", "neoforge"],
        detect_ids: &["clumps"],
        advanced: false,
    },
    PerfModDef {
        slug: "embeddium",
        name: "铈 Embeddium",
        summary: "Forge 端的 Sodium 移植，Forge 整合包优先装它。",
        group: "render",
        loaders: &["forge"],
        detect_ids: &["embeddium", "sodium"],
        advanced: false,
    },
    PerfModDef {
        slug: "radium",
        name: "镭 Radium",
        summary: "Forge 端的 Lithium 移植，优化实体与逻辑运算。",
        group: "logic",
        loaders: &["forge"],
        detect_ids: &["radium", "lithium"],
        advanced: false,
    },
    PerfModDef {
        slug: "canary",
        name: "Canary",
        summary: "Forge / NeoForge 端的底层性能优化，减少区块加载开销。",
        group: "misc",
        loaders: &["forge", "neoforge"],
        detect_ids: &["canary"],
        advanced: false,
    },
    PerfModDef {
        slug: "krypton",
        name: "氪 Krypton",
        summary: "优化网络栈，多人游戏与联机时延迟更低。",
        group: "network",
        loaders: &["fabric", "quilt"],
        detect_ids: &["krypton"],
        advanced: false,
    },
    PerfModDef {
        slug: "c2me-fabric",
        name: "C2ME 并发区块管理",
        summary: "多线程生成与加载区块，多核 CPU 收益明显，但与部分模组有冲突。",
        group: "advanced",
        loaders: &["fabric", "quilt"],
        detect_ids: &["c2me"],
        advanced: true,
    },
];

/// 前端展示用的单条模组状态。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PerfMod {
    pub slug: String,
    pub name: String,
    pub summary: String,
    pub group: String,
    pub advanced: bool,
    /// installed / available / incompatible / unavailable
    pub status: String,
    /// 已安装时对应的 jar 文件名。
    pub installed_file: String,
    /// 可安装时的版本名与文件大小。
    pub version_name: String,
    pub version_id: String,
    pub size: u64,
    /// 该模组支持的加载器（给前端提示）。
    pub loaders: String,
}

#[derive(Debug, Default, Deserialize, Clone)]
struct MrVersion {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version_type: String,
    #[serde(default)]
    date_published: String,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    #[serde(default)]
    files: Vec<MrFile>,
}

#[derive(Debug, Deserialize, Clone)]
struct MrFile {
    #[allow(dead_code)]
    url: String,
    /// 平台提供的文件名，下载时用于校验后缀。
    #[allow(dead_code)]
    filename: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    primary: bool,
}

/// 实例加载器可以接受的模组加载器标签。
fn loader_aliases(loader: &str) -> Vec<&'static str> {
    match loader.to_ascii_lowercase().as_str() {
        "fabric" => vec!["fabric"],
        "quilt" => vec!["quilt", "fabric"],
        "forge" => vec!["forge"],
        "neoforge" => vec!["neoforge", "forge"],
        _ => vec![],
    }
}

/// 从版本列表里挑一个与实例匹配的：先 release，再按发布时间倒序。
fn pick_version<'a>(
    versions: &'a [MrVersion],
    mc_version: &str,
    loader: &str,
) -> Option<&'a MrVersion> {
    let aliases = loader_aliases(loader);
    if aliases.is_empty() {
        return None;
    }
    let mut candidates: Vec<&MrVersion> = versions
        .iter()
        .filter(|v| {
            let mc_ok = mc_version.is_empty()
                || v.game_versions
                    .iter()
                    .any(|g| g.eq_ignore_ascii_case(mc_version));
            let loader_ok = v
                .loaders
                .iter()
                .any(|l| aliases.iter().any(|a| l.eq_ignore_ascii_case(a)));
            mc_ok && loader_ok
        })
        .collect();
    candidates.sort_by(|a, b| {
        let rank = |v: &MrVersion| match v.version_type.as_str() {
            "release" => 0,
            "beta" => 1,
            _ => 2,
        };
        rank(a).cmp(&rank(b)).then(b.date_published.cmp(&a.date_published))
    });
    candidates.into_iter().next()
}

async fn fetch_versions(
    client: &reqwest::Client,
    slug: &str,
) -> Result<Vec<MrVersion>, String> {
    let url = format!("https://api.modrinth.com/v2/project/{slug}/version");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("请求失败：{e}"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("项目不存在".into());
    }
    let resp = resp
        .error_for_status()
        .map_err(|e| format!("请求失败：{e}"))?;
    resp.json().await.map_err(|e| format!("解析失败：{e}"))
}

/// 版本列表缓存：同一 slug 在 TTL 内只请求一次。
/// 页面来回切换（改档位、装完模组回看）都会重新走 overview，没缓存时每次都打 8 次 Modrinth。
type VersionCache = std::sync::Mutex<HashMap<String, (std::time::Instant, Vec<MrVersion>)>>;

fn versions_cache() -> &'static VersionCache {
    static CACHE: std::sync::OnceLock<VersionCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

const VERSIONS_TTL: std::time::Duration = std::time::Duration::from_secs(600);

async fn fetch_versions_cached(client: &reqwest::Client, slug: &str) -> Result<Vec<MrVersion>, String> {
    if let Ok(cache) = versions_cache().lock()
        && let Some((at, list)) = cache.get(slug)
        && at.elapsed() < VERSIONS_TTL
    {
        return Ok(list.clone());
    }
    let list = fetch_versions(client, slug).await?;
    if let Ok(mut cache) = versions_cache().lock() {
        cache.insert(slug.to_string(), (std::time::Instant::now(), list.clone()));
    }
    Ok(list)
}

/// 安装成功后清掉缓存，让页面立刻看到“已安装”。
pub fn invalidate_versions_cache() {
    if let Ok(mut cache) = versions_cache().lock() {
        cache.clear();
    }
}

/// 并发查询所有推荐模组的可安装版本。
///
/// `installed` 是 mod id → jar 文件名的映射，用来判断某个优化模组是否已经装好
/// （移植版会 provides 原版 id，例如 Embeddium 提供 sodium）。
async fn resolve_perf_mods(
    mc_version: &str,
    loader: &str,
    installed: &HashMap<String, String>,
) -> Vec<PerfMod> {
    let Ok(client) = content::content_client() else {
        return Vec::new();
    };
    let loader_lc = loader.to_ascii_lowercase();
    let tasks: Vec<usize> = PERF_MODS
        .iter()
        .enumerate()
        .filter(|(_, def)| def.loaders.iter().any(|l| *l == loader_lc))
        .map(|(i, _)| i)
        .collect();
    let results: Vec<(usize, Result<Vec<MrVersion>, String>)> = stream::iter(tasks)
        .map(|i| {
            let client = client.clone();
            async move { (i, fetch_versions_cached(&client, PERF_MODS[i].slug).await) }
        })
        .buffer_unordered(6)
        .collect()
        .await;

    let mut out: Vec<PerfMod> = Vec::new();
    for (idx, result) in results {
        let def = &PERF_MODS[idx];
        let mut item = PerfMod {
            slug: def.slug.into(),
            name: def.name.into(),
            summary: def.summary.into(),
            group: def.group.into(),
            advanced: def.advanced,
            loaders: def.loaders.join(" / "),
            ..Default::default()
        };
        // 已安装优先：以 jar 里声明的 mod id 为准，不靠文件名猜。
        if let Some((_, file)) = def
            .detect_ids
            .iter()
            .find_map(|id| installed.get_key_value(*id))
        {
            item.status = "installed".into();
            item.installed_file = file.clone();
            out.push(item);
            continue;
        }
        match result {
            Ok(versions) => match pick_version(&versions, mc_version, loader) {
                Some(v) => {
                    item.status = "available".into();
                    item.version_name = v.name.clone();
                    item.version_id = v.id.clone();
                    item.size = v
                        .files
                        .iter()
                        .find(|f| f.primary)
                        .or_else(|| v.files.first())
                        .map(|f| f.size)
                        .unwrap_or(0);
                }
                None => {
                    item.status = "incompatible".into();
                    item.version_name = format!("暂无支持 {mc_version} 的版本");
                }
            },
            Err(err) => {
                item.status = "unavailable".into();
                item.version_name = err;
            }
        }
        out.push(item);
    }
    out.sort_by_key(|m| match m.status.as_str() {
        "available" => 0,
        "installed" => 1,
        "incompatible" => 2,
        _ => 3,
    });
    out
}

/* ---------------- 建议 ---------------- */

/// 基于硬件、内存分配、加载器和已装模组生成的可执行建议。
fn build_advice(
    hw: &HardwareProfile,
    loader: &str,
    min_memory_mb: u32,
    max_memory_mb: u32,
    tuning: &crate::options::GameTuningState,
    mods: &[PerfMod],
) -> Vec<String> {
    let mut tips: Vec<String> = Vec::new();
    let loader_lc = loader.to_ascii_lowercase();
    if loader_lc.is_empty() || loader_lc == "vanilla" {
        tips.push(
            "当前是原版：没有渲染优化模组。想明显提帧，先在「下载」页装 Fabric 加载器，再到本页一键安装 Sodium。"
                .into(),
        );
    } else {
        let missing = mods
            .iter()
            .filter(|m| m.status == "available" && !m.advanced)
            .count();
        if missing > 0 {
            tips.push(format!(
                "还有 {missing} 个常用性能模组没装，点「一键安装缺失项」即可（依赖会自动补齐）。"
            ));
        }
    }
    if min_memory_mb > 0 {
        tips.push(format!(
            "初始内存固定为 {min_memory_mb}MB：即使游戏空闲，这部分堆也不会还给系统；把「初始内存」改成 0（按需）能明显降低常驻内存。"
        ));
    }
    if max_memory_mb < 2048 {
        tips.push(format!(
            "最大内存只有 {max_memory_mb}MB，模组包很容易 GC 抖动；建议至少 2048–4096MB。"
        ));
    } else if hw.total_memory_mb >= 8192 && max_memory_mb > 8192 {
        tips.push(format!(
            "本机物理内存约 {}GB，却分了 {max_memory_mb}MB 给游戏：过大的堆会让 GC 停顿变长，建议 4096–6144MB。",
            hw.total_memory_mb / 1024
        ));
    }
    if let Some(rd) = tuning.render_distance
        && rd >= 16
        && hw.cpu_cores <= 4
    {
        tips.push(format!(
            "视距 {rd} 区块对 {} 核 CPU 偏高，降到 8–10 区块通常能换来更稳的帧数。",
            hw.cpu_cores
        ));
    }
    if tuning.preset == "custom" && tuning.file_exists {
        tips.push("游戏内渲染设置还是自定义状态，可在本页选「性能优先」一键压低视距、粒子和阴影。".into());
    }
    if !hw.java_majors.is_empty() && !hw.java_majors.contains(&21) {
        tips.push("还没装 Java 21：1.20.5 之后的版本需要它，Java 21 的 G1 也比旧版更成熟。".into());
    }
    if std::env::consts::OS == "windows" {
        tips.push("Windows 上可在显卡驱动里给 javaw.exe 指定「高性能 GPU」，避免核显跑游戏。".into());
    }
    tips
}

/* ---------------- 总览 ---------------- */

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OptimizeOverview {
    pub hardware: HardwareProfile,
    /// 全局 JVM 优化设置。
    pub preset: String,
    pub gc: String,
    pub pre_touch: bool,
    pub game_auto: bool,
    pub game_preset: String,
    /// 本实例真正会用到的 Java 主版本（可能是自动补装的版本）。
    pub java_major: Option<u32>,
    /// 该主版本下会追加的参数，给前端直接展示。
    pub jvm_args: Vec<String>,
    pub mc_version: String,
    pub loader: String,
    pub min_memory_mb: u32,
    pub max_memory_mb: u32,
    pub game: crate::options::GameTuningState,
    pub mods: Vec<PerfMod>,
    pub advice: Vec<String>,
}

/// 命令：一次性返回优化页需要的全部数据。
#[tauri::command]
pub async fn get_optimize_overview(instance_id: String) -> Result<OptimizeOverview, String> {
    let meta = crate::versions::load_instance(&instance_id)
        .ok_or_else(|| "实例不存在".to_string())?;
    let cfg = crate::config::load();
    let hw = hardware_profile();

    let required = crate::java::required_major(&meta.local.mc_version);
    // 实例/全局内存设置优先，取不到时用推荐值。初始堆 0 表示按需（不传 -Xms），不能钳成 1。
    let min_mem = meta.local.min_memory_mb.unwrap_or(cfg.min_memory_mb);
    let max_mem = meta.local.max_memory_mb.unwrap_or(cfg.max_memory_mb).max(1);

    // 优先用实例实际可用的 Java：实例指定 > 全局指定 > 版本要求 > 本地最高版本。
    let major = if !meta.local.java.is_empty() {
        crate::java::probe_path(std::path::Path::new(&meta.local.java)).map(|e| e.major)
    } else if !cfg.custom_java_path.is_empty() {
        crate::java::probe_path(std::path::Path::new(&cfg.custom_java_path)).map(|e| e.major)
    } else {
        required.or_else(|| hw.java_majors.last().copied())
    };
    let args = major
        .map(|m| jvm_args(&cfg.optimize_preset, &cfg.optimize_gc, cfg.optimize_pre_touch, m))
        .unwrap_or_default();

    let mut game = crate::options::read_tuning(&instance_id);
    if !game.file_exists {
        // 还没启动过游戏、没有 options.txt：按选定的一键档位展示，避免页面显示与一键优化写入的不一致。
        crate::options::seed_from_preset(&mut game, &cfg.optimize_game_preset);
    }

    // 已安装模组：mod id → jar 文件名，用于判断性能模组是否已在。
    let mut installed: HashMap<String, String> = HashMap::new();
    for (file, ids) in crate::modcheck::instance_mod_entries(&instance_id) {
        for id in ids {
            installed.entry(id.to_ascii_lowercase()).or_insert(file.clone());
        }
    }

    let mods = resolve_perf_mods(&meta.local.mc_version, &meta.local.loader, &installed).await;
    let advice = build_advice(&hw, &meta.local.loader, min_mem, max_mem, &game, &mods);

    Ok(OptimizeOverview {
        hardware: hw,
        preset: cfg.optimize_preset.clone(),
        gc: cfg.optimize_gc.clone(),
        pre_touch: cfg.optimize_pre_touch,
        game_auto: cfg.optimize_game_auto,
        game_preset: cfg.optimize_game_preset.clone(),
        java_major: major,
        jvm_args: args,
        mc_version: meta.local.mc_version.clone(),
        loader: meta.local.loader.clone(),
        min_memory_mb: min_mem,
        max_memory_mb: max_mem,
        game,
        mods,
        advice,
    })
}

/* ---------------- 一键安装性能模组 ---------------- */

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PerfModInstallResult {
    pub slug: String,
    pub name: String,
    pub ok: bool,
    pub message: String,
}

/// 命令：把选中的性能模组安装到实例（自动补齐必需前置）。
#[tauri::command]
pub async fn install_perf_mods(
    app: tauri::AppHandle,
    instance_id: String,
    slugs: Vec<String>,
    task_id: Option<String>,
) -> Result<Vec<PerfModInstallResult>, String> {
    let meta = crate::versions::load_instance(&instance_id)
        .ok_or_else(|| "实例不存在".to_string())?;
    if meta.local.loader.eq_ignore_ascii_case("vanilla") || meta.local.loader.is_empty() {
        return Err("原版实例不能装模组，请先安装 Fabric / Forge 加载器".into());
    }
    let targets: Vec<&PerfModDef> = PERF_MODS
        .iter()
        .filter(|def| slugs.iter().any(|s| s == def.slug))
        .collect();
    if targets.is_empty() {
        return Err("没有选中要安装的模组".into());
    }

    crate::cancel::with_task(task_id, async {
        let client = content::content_client()?;
        let mut results: Vec<PerfModInstallResult> = Vec::new();
        let total = targets.len();
        for (index, def) in targets.iter().enumerate() {
            let percent = ((index as f32 / total as f32) * 100.0).round() as u32;
            emit_optimize_progress(
                &app,
                "正在安装性能模组",
                &format!("{}/{} · {}", index + 1, total, def.name),
                percent,
            );
            let mut result = PerfModInstallResult {
                slug: def.slug.into(),
                name: def.name.into(),
                ..Default::default()
            };
            match fetch_versions_cached(&client, def.slug).await {
                Ok(versions) => match pick_version(&versions, &meta.local.mc_version, &meta.local.loader)
                {
                    Some(version) => {
                        match content::download_content_inner(
                            def.slug.to_string(),
                            version.id.clone(),
                            "mod".into(),
                            "modrinth".into(),
                            instance_id.clone(),
                            Some(&app),
                        )
                        .await
                        {
                            Ok(message) => {
                                result.ok = true;
                                result.message = if message.is_empty() {
                                    format!("已安装 {}", version.name)
                                } else {
                                    message
                                };
                            }
                            Err(err) => {
                                result.message = err;
                            }
                        }
                    }
                    None => {
                        result.message = format!(
                            "没有支持 {} / {} 的版本",
                            meta.local.mc_version, meta.local.loader
                        );
                    }
                },
                Err(err) => result.message = err,
            }
            results.push(result);
        }
        emit_optimize_progress(&app, "性能模组安装完成", "可以启动游戏验证帧数", 100);
        invalidate_versions_cache();
        Ok(results)
    })
    .await
}

fn emit_optimize_progress(app: &tauri::AppHandle, stage: &str, detail: &str, percent: u32) {
    use tauri::Emitter;
    let _ = app.emit(
        "optimize-progress",
        serde_json::json!({
            "stage": stage,
            "detail": detail,
            "percent": percent,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_uses_hmcl_style_g1_flags() {
        let args = jvm_args("balanced", "auto", false, 17);
        for flag in [
            "-XX:+UseG1GC",
            "-XX:MaxGCPauseMillis=50",
            "-XX:G1MixedGCCountTarget=5",
            "-XX:G1NewSizePercent=20",
            "-XX:G1ReservePercent=20",
            "-XX:G1HeapRegionSize=32m",
            "-XX:+UseStringDeduplication",
        ] {
            assert!(args.iter().any(|a| a == flag), "缺少 {flag}: {args:?}");
        }
        // 低内存优先：默认不预触碰、不禁用显式 GC、不做空闲周期回收。
        assert!(!args.iter().any(|a| a == "-XX:+AlwaysPreTouch"));
        assert!(!args.iter().any(|a| a == "-XX:+DisableExplicitGC"));
        assert!(!args.iter().any(|a| a.contains("G1PeriodicGCInterval")));
    }

    #[test]
    fn off_preset_adds_nothing() {
        assert!(jvm_args("off", "auto", true, 21).is_empty());
    }

    #[test]
    fn extreme_uses_g1_without_pre_touch() {
        let args = jvm_args("extreme", "auto", false, 21);
        assert!(args.iter().any(|a| a == "-XX:+UseG1GC"));
        assert!(args.iter().any(|a| a == "-XX:MaxGCPauseMillis=20"));
        assert!(!args.iter().any(|a| a.contains("ZGC")));
        assert!(!args.iter().any(|a| a == "-XX:+AlwaysPreTouch"));
    }

    #[test]
    fn zgc_only_when_explicitly_selected() {
        let args = jvm_args("extreme", "zgc", false, 21);
        assert!(args.iter().any(|a| a == "-XX:+UseZGC"));
        assert!(args.iter().any(|a| a == "-XX:+ZGenerational"));
        assert!(!args.iter().any(|a| a == "-XX:+AlwaysPreTouch"));
        let args = jvm_args("extreme", "zgc", true, 21);
        assert!(args.iter().any(|a| a == "-XX:+AlwaysPreTouch"));
    }

    #[test]
    fn extreme_falls_back_to_g1_on_java8() {
        let args = jvm_args("extreme", "auto", false, 8);
        assert!(args.iter().any(|a| a == "-XX:+UseG1GC"));
        assert!(!args.iter().any(|a| a.contains("ZGC")));
    }

    #[test]
    fn lowmem_trims_heap_when_idle() {
        let args = jvm_args("lowmem", "auto", false, 21);
        assert!(args.iter().any(|a| a == "-XX:MaxHeapFreeRatio=40"));
        assert!(args.iter().any(|a| a == "-XX:MinHeapFreeRatio=10"));
        assert!(args.iter().any(|a| a == "-XX:G1PeriodicGCInterval=60000"));
        assert!(!args.iter().any(|a| a == "-XX:+AlwaysPreTouch"));
        // Java 8 没有 G1PeriodicGCInterval，不能传，否则 JVM 直接起不来。
        let args = jvm_args("lowmem", "auto", false, 8);
        assert!(!args.iter().any(|a| a.contains("G1PeriodicGCInterval")));
        assert!(args.iter().any(|a| a == "-XX:MaxHeapFreeRatio=40"));
    }

    #[test]
    fn compact_object_headers_only_on_java_25_26() {
        assert!(jvm_args("balanced", "auto", false, 25)
            .iter()
            .any(|a| a == "-XX:+UseCompactObjectHeaders"));
        assert!(!jvm_args("balanced", "auto", false, 21)
            .iter()
            .any(|a| a == "-XX:+UseCompactObjectHeaders"));
        assert!(!jvm_args("balanced", "auto", false, 8)
            .iter()
            .any(|a| a == "-XX:+UseCompactObjectHeaders"));
    }

    #[test]
    fn zgc_selection_is_ignored_below_15() {
        assert_eq!(effective_gc("zgc", "balanced", 8), "g1");
        assert_eq!(effective_gc("zgc", "balanced", 17), "zgc");
        // auto 永远是 G1，不再随档位切 ZGC。
        assert_eq!(effective_gc("auto", "extreme", 21), "g1");
    }

    #[test]
    fn pre_touch_switch_is_respected() {
        let args = jvm_args("balanced", "auto", true, 17);
        assert!(args.iter().any(|a| a == "-XX:+AlwaysPreTouch"));
    }

    #[test]
    fn version_picker_prefers_release_and_matching_loader() {
        let versions = vec![
            MrVersion {
                id: "beta".into(),
                version_type: "beta".into(),
                date_published: "2024-06-01".into(),
                game_versions: vec!["1.20.1".into()],
                loaders: vec!["fabric".into()],
                ..Default::default()
            },
            MrVersion {
                id: "release".into(),
                version_type: "release".into(),
                date_published: "2024-01-01".into(),
                game_versions: vec!["1.20.1".into(), "1.20.2".into()],
                loaders: vec!["fabric".into()],
                ..Default::default()
            },
            MrVersion {
                id: "forge".into(),
                version_type: "release".into(),
                date_published: "2024-05-01".into(),
                game_versions: vec!["1.20.1".into()],
                loaders: vec!["forge".into()],
                ..Default::default()
            },
        ];
        let picked = pick_version(&versions, "1.20.1", "fabric").unwrap();
        assert_eq!(picked.id, "release");
        // Quilt 实例可以吃 Fabric 版本。
        let picked = pick_version(&versions, "1.20.1", "quilt").unwrap();
        assert_eq!(picked.id, "release");
    }

    #[test]
    fn vanilla_has_no_mod_candidates() {
        let versions = vec![MrVersion {
            id: "x".into(),
            version_type: "release".into(),
            date_published: "2024-01-01".into(),
            game_versions: vec!["1.20.1".into()],
            loaders: vec!["fabric".into()],
            ..Default::default()
        }];
        assert!(pick_version(&versions, "1.20.1", "vanilla").is_none());
    }
}

