//! 读取并接入其他启动器（官方 / HMCL / PCL2 / Prism / MultiMC）已安装的游戏。
//!
//! 两种方式：
//! - `link`：原地登记，游戏目录、依赖库、资源、存档全部用对方目录，不复制；
//! - `copy`：把版本目录复制进本启动器，依赖在首次启动时按版本 JSON 补齐。

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::model::LocalVersion;
use crate::versions::{self, InstanceMeta};

/// 扫描到的外部游戏。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundGame {
    /// 唯一键：`根目录|版本 id`。
    pub key: String,
    pub id: String,
    pub name: String,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: String,
    /// 来源启动器名称。
    pub source: String,
    /// 对方 .minecraft 根目录。
    pub root: String,
    /// 版本目录。
    pub path: String,
    pub jar: String,
    pub size_mb: u64,
    /// 版本目录里是否能找到客户端 jar；false 时只能看到版本信息，不能启动。
    pub has_jar: bool,
    /// 是否已经登记/导入过。
    pub imported: bool,
}

/// 一次扫描中检查过的根目录，用于前端在“没找到游戏”时解释原因。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedRoot {
    pub source: String,
    pub path: String,
    /// 该目录下 `versions` 里的版本目录数量。
    pub versions: usize,
}

/// 扫描结果：游戏列表 + 检查过的根目录 + 错误。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    pub games: Vec<FoundGame>,
    pub roots: Vec<ScannedRoot>,
    pub errors: Vec<String>,
}

/// 收集可能存在的其他启动器根目录，去重后返回 `(来源名称, 路径)`。
fn candidate_roots() -> Vec<(String, PathBuf)> {
    let mut roots: Vec<(String, PathBuf)> = Vec::new();

    let mut push = |source: &str, path: PathBuf| {
        if !path.is_dir() {
            return;
        }
        let canonical = fs::canonicalize(&path).unwrap_or(path);
        if roots.iter().any(|(_, p)| *p == canonical) {
            return;
        }
        roots.push((source.to_string(), canonical));
    };

    if let Some(home) = dirs::home_dir() {
        // 官方启动器 / HMCL / PCL2 默认目录。
        push("官方 / HMCL / PCL2", home.join(".minecraft"));
    }
    if let Some(config) = dirs::config_dir() {
        // Windows：%APPDATA%\.minecraft。
        push("官方 / HMCL / PCL2", config.join(".minecraft"));
    }
    if let Some(data) = dirs::data_dir() {
        // macOS：~/Library/Application Support/minecraft。
        push("官方启动器", data.join("minecraft"));
        // Prism Launcher 每个实例一个 minecraft 目录。
        for base in [data.join("PrismLauncher"), data.join("prismlauncher")] {
            let instances = base.join("instances");
            if let Ok(entries) = fs::read_dir(&instances) {
                for entry in entries.flatten() {
                    push("Prism Launcher", entry.path().join("minecraft"));
                    push("Prism Launcher", entry.path().join(".minecraft"));
                }
            }
        }
        // MultiMC。
        for base in [data.join("multimc"), data.join("MultiMC")] {
            let instances = base.join("instances");
            if let Ok(entries) = fs::read_dir(&instances) {
                for entry in entries.flatten() {
                    push("MultiMC", entry.path().join(".minecraft"));
                    push("MultiMC", entry.path().join("minecraft"));
                }
            }
        }
    }
    // Linux Flatpak 版 Prism。
    if let Some(home) = dirs::home_dir() {
        let flatpak =
            home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher/instances");
        if let Ok(entries) = fs::read_dir(flatpak) {
            for entry in entries.flatten() {
                push("Prism Launcher", entry.path().join("minecraft"));
                push("Prism Launcher", entry.path().join(".minecraft"));
            }
        }
    }

    // 用户在设置 / 实例管理里手动添加的目录。每项都允许是：
    // - .minecraft 根目录（包含 versions）
    // - Prism 实例目录（包含 minecraft 或 .minecraft）
    // - Prism / MultiMC 的 instances 总目录（扫描每个实例）
    for raw in crate::config::load().extra_game_dirs {
        for root in expand_custom_root(&raw) {
            push("自定义目录", root);
        }
    }

    roots
}

/// 把用户输入的目录展开成一个或多个 `.minecraft` 根目录。
///
/// 除了 `.minecraft` / Prism 实例这两种标准布局，还会在用户选中的启动器文件夹里
/// 向下找几层，兼容“HMCL 文件夹里再套一层 `.minecraft`”这类常见便携版布局。
fn expand_custom_root(raw: &str) -> Vec<PathBuf> {
    // 允许用户从文件管理器复制路径时带上引号，也支持 `~/...` 写法。
    let text = raw.trim().trim_matches('"').trim();
    if text.is_empty() {
        return Vec::new();
    }
    let path = if text == "~" {
        match dirs::home_dir() {
            Some(home) => home,
            None => return Vec::new(),
        }
    } else if let Some(rest) = text.strip_prefix("~/") {
        match dirs::home_dir() {
            Some(home) => home.join(rest),
            None => return Vec::new(),
        }
    } else {
        PathBuf::from(text)
    };
    if !path.is_dir() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut out_keys = HashSet::new();
    let mut push = |p: PathBuf| {
        if !p.is_dir() {
            return;
        }
        let key = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if out_keys.insert(key) {
            out.push(p);
        }
    };

    // 用户直接把 `.../versions` 粘进来：根目录就是它的父目录。
    if path.file_name().is_some_and(|name| name == "versions")
        && let Some(parent) = path.parent()
        && parent.join("versions").is_dir()
    {
        push(parent.to_path_buf());
    }

    // 广度优先向下找 `versions`。标准 `.minecraft` 只会走一层，便携版启动器
    // 目录则可能在两三层之后才出现游戏目录。
    let mut queue = VecDeque::from([(path, 0usize)]);
    let mut seen = HashSet::new();
    while let Some((dir, depth)) = queue.pop_front() {
        let canonical = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen.insert(canonical) {
            continue;
        }
        if dir.file_name().is_some_and(|name| name == "versions") {
            continue;
        }
        if dir.join("versions").is_dir() {
            push(dir.clone());
        }
        if depth >= 4 {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let child = entry.path();
            if !child.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name == "versions" {
                push(dir.clone());
                continue;
            }
            if matches!(
                name.as_str(),
                "libraries"
                    | "assets"
                    | "runtime"
                    | "jre"
                    | "java"
                    | "logs"
                    | "crash-reports"
                    | "saves"
                    | "mods"
                    | "resourcepacks"
                    | "shaderpacks"
                    | "screenshots"
                    | "backups"
                    | "config"
                    | "cache"
                    | "natives"
                    | "downloads"
                    | "installer"
                    | "tmp"
                    | ".git"
                    | "node_modules"
            ) {
                continue;
            }
            queue.push_back((child, depth + 1));
        }
    }

    out
}

/// 根据路径判断来源启动器名称。
fn source_for_root(root: &Path) -> String {
    let text = root.to_string_lossy().to_lowercase();
    // 用户手动添加的目录优先标记为“自定义目录”，方便在实例列表里辨认。
    let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let is_custom = crate::config::load().extra_game_dirs.iter().any(|raw| {
        expand_custom_root(raw)
            .iter()
            .any(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()) == canonical)
    });
    if is_custom {
        "自定义目录".into()
    } else if text.contains("prismlauncher") {
        "Prism Launcher".into()
    } else if text.contains("multimc") {
        "MultiMC".into()
    } else if text.contains("minecraft") && !text.contains(".minecraft") {
        "官方启动器".into()
    } else {
        "官方 / HMCL / PCL2".into()
    }
}

/// 从版本 id / JSON 里推断加载器。
fn infer_loader(id: &str, json: &serde_json::Value) -> (String, String) {
    let mut haystack = id.to_lowercase();
    if let Some(main) = json.get("mainClass").and_then(|v| v.as_str()) {
        haystack.push(' ');
        haystack.push_str(&main.to_lowercase());
    }
    if let Some(libs) = json.get("libraries").and_then(|v| v.as_array()) {
        for lib in libs.iter().take(40) {
            if let Some(name) = lib.get("name").and_then(|v| v.as_str()) {
                haystack.push(' ');
                haystack.push_str(&name.to_lowercase());
            }
        }
    }

    for (key, label) in [
        ("neoforge", "NeoForge"),
        ("fabric", "Fabric"),
        ("quilt", "Quilt"),
        ("forge", "Forge"),
    ] {
        if haystack.contains(key) {
            let version = id
                .to_lowercase()
                .split_once(&format!("-{key}-"))
                .map(|(_, v)| v.to_string())
                .or_else(|| {
                    id.to_lowercase()
                        .split_once(key)
                        .map(|(_, v)| v.trim_start_matches(['-', '_', ' ']).to_string())
                })
                .unwrap_or_default();
            return (label.to_string(), version);
        }
    }
    ("Vanilla".to_string(), String::new())
}

/// 在版本目录里定位版本 JSON：优先 `<目录名>.json`、`version.json`，最后扫描目录中的
/// 第一个含 `id` / `inheritsFrom` / `mainClass` 的 JSON（兼容目录名与 JSON id 不一致的情况）。
fn version_json_path(dir: &Path, dir_name: &str) -> Option<PathBuf> {
    for name in [format!("{dir_name}.json"), "version.json".to_string()] {
        let path = dir.join(&name);
        if path.is_file() {
            return Some(path);
        }
    }
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "json")
            && let Ok(text) = fs::read_to_string(&path)
            && let Ok(json) =
                serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
            && (json.get("id").is_some()
                || json.get("inheritsFrom").is_some()
                || json.get("mainClass").is_some())
        {
            return Some(path);
        }
    }
    None
}

/// 在版本目录及其父版本目录里找客户端 jar。
fn find_jar(root: &Path, id: &str, dir: &Path, inherits: &str) -> Option<PathBuf> {
    let own = dir.join(format!("{id}.jar"));
    if own.is_file() {
        return Some(own);
    }
    if !inherits.is_empty() {
        let parent = root
            .join("versions")
            .join(inherits)
            .join(format!("{inherits}.jar"));
        if parent.is_file() {
            return Some(parent);
        }
    }
    // 兜底：目录里任意一个 jar。
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().map(|e| e == "jar").unwrap_or(false))
}

/// 读取一个版本 JSON，解析出扫描结果。
fn inspect_version(root: &Path, source: &str, dir: &Path) -> Option<FoundGame> {
    let dir_name = dir.file_name()?.to_string_lossy().into_owned();
    let json_path = version_json_path(dir, &dir_name)?;
    let text = fs::read_to_string(&json_path).ok()?;
    let json: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;

    let id = json
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&dir_name)
        .to_string();
    let inherits = json
        .get("inheritsFrom")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let jar = find_jar(root, &id, dir, &inherits);
    let jar_name = jar
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let has_jar = jar.is_some();
    let mc_version = if inherits.is_empty() {
        id.clone()
    } else {
        inherits.clone()
    };
    let (loader, loader_version) = infer_loader(&id, &json);
    let display = if loader == "Vanilla" {
        mc_version.clone()
    } else if loader_version.is_empty() {
        format!("{mc_version} {loader}")
    } else {
        format!("{mc_version} {loader} {loader_version}")
    };
    let size_mb = jar
        .as_ref()
        .and_then(|p| fs::metadata(p).ok())
        .map(|m| m.len() / 1024 / 1024)
        .unwrap_or(0);

    let imported = versions::list_local_versions()
        .iter()
        .any(|v| v.external && v.name == display && v.source == source);

    Some(FoundGame {
        key: format!("{}|{}", root.display(), dir_name),
        id: dir_name,
        name: display,
        mc_version,
        loader,
        loader_version,
        source: source.to_string(),
        root: root.display().to_string(),
        path: dir.display().to_string(),
        jar: jar_name,
        size_mb,
        has_jar,
        imported,
    })
}

/// 扫描所有已知启动器目录，返回游戏列表和诊断信息。
fn scan_all() -> ScanReport {
    let mut games = Vec::new();
    let mut roots_out = Vec::new();
    let mut errors = Vec::new();
    for (source, root) in candidate_roots() {
        let versions_dir = root.join("versions");
        let entries = match fs::read_dir(&versions_dir) {
            Ok(entries) => entries,
            Err(err) => {
                errors.push(format!("{}：{}", versions_dir.display(), err));
                continue;
            }
        };
        let mut version_count = 0usize;
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            version_count += 1;
            match inspect_version(&root, &source, &dir) {
                Some(game) => games.push(game),
                None => errors.push(format!("{}：缺少可读取的版本 JSON", dir.display())),
            }
        }
        roots_out.push(ScannedRoot {
            source: source.clone(),
            path: root.display().to_string(),
            versions: version_count,
        });
    }
    games.sort_by(|a, b| {
        a.source
            .cmp(&b.source)
            .then_with(|| a.mc_version.cmp(&b.mc_version))
    });
    games.dedup_by(|a, b| a.key == b.key);
    ScanReport {
        games,
        roots: roots_out,
        errors,
    }
}

/// 扫描所有已知启动器目录，返回可读取的游戏列表。
#[tauri::command]
pub fn scan_other_launchers() -> Vec<FoundGame> {
    scan_all().games
}

/// 扫描并返回诊断信息：检查了哪些根目录、每个目录有多少版本、哪些版本读不出来。
#[tauri::command]
pub fn scan_other_launchers_report() -> ScanReport {
    scan_all()
}

/// 生成不冲突的实例 id。
fn unique_id(base: &str, suffix: &str) -> String {
    let clean: String = base
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == ':' {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim();
    let clean = if clean.is_empty() { "imported" } else { clean };
    if !versions::instance_dir(clean).exists() {
        return clean.to_string();
    }
    let candidate = format!("{clean}-{suffix}");
    if !versions::instance_dir(&candidate).exists() {
        return candidate;
    }
    for i in 2..1000 {
        let candidate = format!("{clean}-{suffix}{i}");
        if !versions::instance_dir(&candidate).exists() {
            return candidate;
        }
    }
    format!(
        "{clean}-{suffix}-{}",
        crate::versions::chrono_like_now_reexport()
    )
}

/// 递归复制目录（外部版本目录通常不大：json + jar + 少量配置）。
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let src = entry.path();
        let dest = to.join(entry.file_name());
        if src.is_dir() {
            copy_dir(&src, &dest)?;
        } else {
            fs::copy(&src, &dest).map_err(|e| format!("复制 {} 失败：{e}", src.display()))?;
        }
    }
    Ok(())
}

/// 把一个外部游戏接入本启动器。
///
/// `mode`：`link` 原地登记 / `copy` 复制导入。
#[tauri::command]
pub fn import_external_game(
    root: String,
    id: String,
    mode: String,
) -> Result<LocalVersion, String> {
    let root_path = PathBuf::from(&root);
    let src_dir = root_path.join("versions").join(&id);
    if !src_dir.is_dir() {
        return Err(format!("找不到版本目录：{}", src_dir.display()));
    }
    let source = source_for_root(&root_path);
    let game = inspect_version(&root_path, &source, &src_dir)
        .ok_or_else(|| "该版本缺少可读取的 JSON 或客户端 jar".to_string())?;
    // 实际 jar 可能来自父版本目录（Fabric/Quilt 子版本自身没有 jar）。
    let json_path = version_json_path(&src_dir, &id)
        .ok_or_else(|| "该版本缺少可读取的版本 JSON".to_string())?;
    let json_text = fs::read_to_string(&json_path).map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_str(&json_text).map_err(|e| e.to_string())?;
    let inherits = json
        .get("inheritsFrom")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let jar_abs = find_jar(&root_path, &id, &src_dir, &inherits).ok_or_else(|| {
        "该版本没有客户端 jar，可能未下载完整；请先在原启动器补全游戏文件".to_string()
    })?;

    let now = crate::versions::chrono_like_now_reexport();
    let new_id = unique_id(&id, if mode == "link" { "ext" } else { "copy" });
    let local = LocalVersion {
        id: new_id.clone(),
        name: game.name.clone(),
        version_type: {
            let low = id.to_lowercase();
            if low.contains("snapshot")
                || low.contains("-pre")
                || low.contains("-rc")
                || game.mc_version.contains('w')
            {
                "snapshot".into()
            } else {
                "release".into()
            }
        },
        mc_version: game.mc_version.clone(),
        loader: game.loader.clone(),
        loader_version: game.loader_version.clone(),
        java: String::new(),
        installed_at: now,
        external: mode == "link",
        source: game.source.clone(),
        ..Default::default()
    };

    let main_class = json
        .get("mainClass")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if mode == "link" {
        // 原地登记：只写一份指向对方目录的元数据，什么都不复制。
        let meta = InstanceMeta {
            local,
            jar: game.jar.clone(),
            external_jar: jar_abs.display().to_string(),
            external_json: json_path.display().to_string(),
            external_version_dir: src_dir.display().to_string(),
            game_root: root_path.display().to_string(),
            main_class,
            ..Default::default()
        };
        versions::save_instance(&meta)?;
        return Ok(meta.local);
    }

    // 复制导入：复制版本目录，父版本（原版）也一并复制，保证继承链可解析。
    let dest_dir = versions::instance_dir(&new_id);
    copy_dir(&src_dir, &dest_dir)?;
    fs::copy(&json_path, dest_dir.join("version.json")).map_err(|e| e.to_string())?;

    // 子版本没有自己的 jar 时（Fabric/Quilt），把父版本 jar 复制到实例目录。
    let mut jar_name = game.jar.clone();
    if !dest_dir.join(&jar_name).is_file() {
        let source_jar = src_dir.join(&jar_name);
        if source_jar.is_file() {
            fs::copy(&source_jar, dest_dir.join(&jar_name)).map_err(|e| e.to_string())?;
        } else {
            jar_name = format!("{new_id}.jar");
            let parent_jar = root_path
                .join("versions")
                .join(&game.mc_version)
                .join(format!("{}.jar", game.mc_version));
            fs::copy(&parent_jar, dest_dir.join(&jar_name))
                .map_err(|e| format!("复制客户端 jar 失败：{e}"))?;
        }
    }

    // 复制父版本目录（只复制 json 与 jar，避免把对方 assets 也拖进来）。
    if game.mc_version != id {
        let parent_src = root_path.join("versions").join(&game.mc_version);
        let parent_dst = versions::instance_dir(&game.mc_version);
        if parent_src.is_dir() && !parent_dst.is_dir() {
            fs::create_dir_all(&parent_dst).map_err(|e| e.to_string())?;
            let parent_json = parent_src.join(format!("{}.json", game.mc_version));
            if parent_json.is_file() {
                let _ = fs::copy(&parent_json, parent_dst.join("version.json"));
            }
            let parent_jar = parent_src.join(format!("{}.jar", game.mc_version));
            if parent_jar.is_file() {
                let _ = fs::copy(
                    &parent_jar,
                    parent_dst.join(format!("{}.jar", game.mc_version)),
                );
            }
        }
    }

    let meta = InstanceMeta {
        local,
        jar: jar_name,
        main_class,
        // 复制导入的实例必须独立，不能和原启动器共用游戏目录。
        shared: false,
        ..Default::default()
    };
    versions::save_instance(&meta)?;
    Ok(meta.local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_inference() {
        let json =
            serde_json::json!({"mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient"});
        let (loader, _) = infer_loader("1.20.4-fabric0.15.7", &json);
        assert_eq!(loader, "Fabric");
        let (loader, _) = infer_loader("1.20.1-forge-47.2.0", &serde_json::json!({}));
        assert_eq!(loader, "Forge");
        let (loader, _) = infer_loader("1.21.1", &serde_json::json!({}));
        assert_eq!(loader, "Vanilla");
    }

    #[test]
    fn inspect_external_version() {
        let root = std::env::temp_dir().join(format!("mc-ext-scan-{}", std::process::id()));
        let dir = root.join("versions").join("1.20.4-fabric0.15.7");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("1.20.4-fabric0.15.7.json"),
            r#"{"id":"1.20.4-fabric0.15.7","inheritsFrom":"1.20.4","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient"}"#,
        ).unwrap();
        std::fs::write(dir.join("1.20.4-fabric0.15.7.jar"), b"fake").unwrap();
        let game = inspect_version(&root, "Prism Launcher", &dir).expect("应识别");
        assert_eq!(game.mc_version, "1.20.4");
        assert_eq!(game.loader, "Fabric");
        assert_eq!(game.id, "1.20.4-fabric0.15.7");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn finds_json_when_dir_name_differs() {
        let root = std::env::temp_dir().join(format!("mc-ext-json-{}", std::process::id()));
        let dir = root.join("versions").join("1.20.4-fabric");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("fabric-loader-0.15.7.json"),
            r#"{"id":"fabric-loader-0.15.7","inheritsFrom":"1.20.4","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient"}"#,
        ).unwrap();
        std::fs::write(dir.join("1.20.4-fabric.jar"), b"fake").unwrap();
        let game = inspect_version(&root, "Prism Launcher", &dir).expect("应识别");
        assert_eq!(game.id, "1.20.4-fabric");
        assert_eq!(game.mc_version, "1.20.4");
        assert_eq!(game.loader, "Fabric");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unique_id_avoids_collision() {
        let first = unique_id("绝不存在的版本-测试", "ext");
        assert_eq!(first, "绝不存在的版本-测试");
    }

    #[test]
    fn custom_root_accepts_game_root_and_instance_dir() {
        let base = std::env::temp_dir().join(format!("mc-custom-root-{}", std::process::id()));
        let game = base.join(".minecraft");
        std::fs::create_dir_all(game.join("versions")).unwrap();
        assert_eq!(
            expand_custom_root(game.to_str().unwrap()),
            vec![game.clone()]
        );
        // 从文件管理器复制路径时常见的引号也应被接受。
        let quoted = format!("\"{}\"", game.to_string_lossy());
        assert_eq!(expand_custom_root(&quoted), vec![game.clone()]);

        let prism = base.join("PrismLauncher").join("instances").join("fabric");
        std::fs::create_dir_all(prism.join("minecraft").join("versions")).unwrap();
        let expanded = expand_custom_root(prism.to_str().unwrap());
        assert_eq!(expanded, vec![prism.join("minecraft")]);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn custom_root_finds_nested_portable_launcher() {
        let base = std::env::temp_dir().join(format!("mc-nested-root-{}", std::process::id()));
        let game = base.join("HMCL-3.17.3").join(".minecraft");
        let version = game.join("versions").join("1.20.1");
        std::fs::create_dir_all(&version).unwrap();
        std::fs::write(
            version.join("1.20.1.json"),
            r#"{"id":"1.20.1","mainClass":"net.minecraft.client.main.Main"}"#,
        )
        .unwrap();
        std::fs::write(version.join("1.20.1.jar"), b"fake").unwrap();

        let expanded = expand_custom_root(base.to_str().unwrap());
        assert!(
            expanded
                .iter()
                .any(|p| fs::canonicalize(p).ok() == fs::canonicalize(&game).ok()),
            "应找到便携启动器里嵌套的 .minecraft：{expanded:?}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_jar_is_listed_but_not_runnable() {
        let root = std::env::temp_dir().join(format!("mc-no-jar-{}", std::process::id()));
        let dir = root.join("versions").join("1.20.1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("1.20.1.json"),
            r#"{"id":"1.20.1","mainClass":"net.minecraft.client.main.Main"}"#,
        )
        .unwrap();

        let game = inspect_version(&root, "自定义目录", &dir).expect("至少应列出该版本");
        assert!(!game.has_jar);
        assert_eq!(game.size_mb, 0);

        let _ = std::fs::remove_dir_all(&root);
    }
}
