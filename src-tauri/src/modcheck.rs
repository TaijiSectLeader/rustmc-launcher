//! 启动前模组预检：重复模组、缺失前置、加载器错装、声明冲突。
//!
//! 只读 jar 里的轻量元数据（fabric.mod.json / quilt.mod.json /
//! META-INF/mods.toml），不加载模组代码，因此不会因为模组本身报错而拖慢启动。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModIssue {
    /// error：建议不要启动；warning：可以启动但可能出问题。
    pub severity: String,
    /// duplicate / missing-dependency / loader-mismatch / incompatible。
    pub kind: String,
    pub message: String,
    /// 相关的 jar 文件名。
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PreflightReport {
    pub mod_count: usize,
    pub issues: Vec<ModIssue>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ModMeta {
    file: String,
    name: String,
    /// 当前 jar 顶层声明的 mod id（Forge 一个 jar 可能声明多个 [[mods]]）。
    /// 只用于重复安装检测，不包含 Jar-in-Jar 里的依赖。
    own_ids: Vec<String>,
    /// 当前 jar 及内置 jar 能提供的全部 mod id，用于判断前置是否存在。
    provided_ids: Vec<String>,
    /// required 依赖的 mod id。
    depends: Vec<String>,
    /// 明确声明不兼容的 mod id。
    breaks: Vec<String>,
    /// fabric / quilt / forge。
    style: String,
}

const MOD_CACHE_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedModMeta {
    size: u64,
    modified: u64,
    meta: ModMeta,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModCacheFile {
    version: u32,
    entries: HashMap<String, CachedModMeta>,
}

impl Default for ModCacheFile {
    fn default() -> Self {
        Self {
            version: MOD_CACHE_VERSION,
            entries: HashMap::new(),
        }
    }
}

fn mod_cache_path(mods_dir: &Path) -> PathBuf {
    // 缓存放实例根目录，避免在用户的 mods 文件夹里多出一个 JSON。
    mods_dir
        .parent()
        .unwrap_or(mods_dir)
        .join(".mcw-modmeta-cache.json")
}

fn mod_stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(u64::MAX as u128) as u64)
        .unwrap_or(0);
    Some((meta.len(), modified))
}

fn load_mod_cache(mods_dir: &Path) -> ModCacheFile {
    let Ok(text) = std::fs::read_to_string(mod_cache_path(mods_dir)) else {
        return ModCacheFile::default();
    };
    let Ok(file) = serde_json::from_str::<ModCacheFile>(&text) else {
        return ModCacheFile::default();
    };
    if file.version != MOD_CACHE_VERSION {
        return ModCacheFile::default();
    }
    file
}

fn save_mod_cache(mods_dir: &Path, cache: &ModCacheFile) {
    if let Ok(text) = serde_json::to_string(cache) {
        let _ = std::fs::write(mod_cache_path(mods_dir), text);
    }
}

/// 这些不是 mods 目录里的模组，缺失是正常的。
fn is_builtin(id: &str) -> bool {
    matches!(
        id.to_lowercase().as_str(),
        "minecraft"
            | "java"
            | "forge"
            | "neoforge"
            | "fabricloader"
            | "fabric-loader"
            | "quilt_loader"
            | "quilt-loader"
            | "liteloader"
            | "optifine"
    )
}

fn clean_id(raw: &str) -> String {
    raw.trim().to_lowercase()
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !value.is_empty() && !list.iter().any(|x| x == &value) {
        list.push(value);
    }
}

fn read_entry<R: Read + Seek>(archive: &mut zip::ZipArchive<R>, name: &str) -> Option<String> {
    let mut entry = archive.by_name(name).ok()?;
    let mut text = String::new();
    entry.read_to_string(&mut text).ok()?;
    Some(text)
}

fn read_entry_bytes<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
) -> Option<Vec<u8>> {
    let mut entry = archive.by_name(name).ok()?;
    if entry.size() > 64 * 1024 * 1024 {
        return None;
    }
    let mut data = Vec::new();
    entry.read_to_end(&mut data).ok()?;
    Some(data)
}

/// Fabric 的 `provides` 可能是字符串数组，也可能被写成对象。
fn json_id_list(value: Option<&serde_json::Value>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(list) = value.and_then(|v| v.as_array()) {
        for item in list {
            if let Some(id) = item.as_str() {
                push_unique(&mut out, clean_id(id));
            } else if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                push_unique(&mut out, clean_id(id));
            }
        }
    } else if let Some(obj) = value.and_then(|v| v.as_object()) {
        for id in obj.keys() {
            push_unique(&mut out, clean_id(id));
        }
    }
    out
}

fn parse_fabric(text: &str) -> Option<ModMeta> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let id = clean_id(v.get("id")?.as_str()?);
    if id.is_empty() {
        return None;
    }
    let name = v
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or(&id)
        .to_string();
    let depends = v
        .get("depends")
        .and_then(|d| d.as_object())
        .map(|o| o.keys().map(|k| clean_id(k)).collect())
        .unwrap_or_default();
    let breaks = v
        .get("breaks")
        .and_then(|d| d.as_object())
        .map(|o| o.keys().map(|k| clean_id(k)).collect())
        .unwrap_or_default();
    let mut provided_ids = vec![id.clone()];
    for provided in json_id_list(v.get("provides")) {
        push_unique(&mut provided_ids, provided);
    }
    Some(ModMeta {
        file: String::new(),
        name,
        own_ids: vec![id],
        provided_ids,
        depends,
        breaks,
        style: "fabric".into(),
    })
}

fn parse_quilt(text: &str) -> Option<ModMeta> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let loader = v.get("quilt_loader")?;
    let id = clean_id(loader.get("id")?.as_str()?);
    if id.is_empty() {
        return None;
    }
    let name = loader
        .get("metadata")
        .and_then(|m| m.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or(&id)
        .to_string();
    let mut depends = Vec::new();
    if let Some(list) = loader.get("depends").and_then(|d| d.as_array()) {
        for entry in list {
            if let Some(dep) = entry.as_str() {
                push_unique(&mut depends, clean_id(dep));
            } else if let Some(dep) = entry.get("id").and_then(|d| d.as_str()) {
                push_unique(&mut depends, clean_id(dep));
            }
        }
    }
    let breaks = json_id_list(loader.get("breaks").or_else(|| v.get("breaks")));
    let mut provided_ids = vec![id.clone()];
    for provided in json_id_list(loader.get("provides")) {
        push_unique(&mut provided_ids, provided);
    }
    Some(ModMeta {
        file: String::new(),
        name,
        own_ids: vec![id],
        provided_ids,
        depends,
        breaks,
        style: "quilt".into(),
    })
}

/// 解析 Forge / NeoForge 的 `mods.toml`。
///
/// 这里直接用 TOML 解析器，避免手写逐行解析时把 `modId="jei" #mandatory`
/// 这种行内注释一起当成 mod id。一个 jar 可以声明多个 `[[mods]]`
/// （例如 Embeddium 同时提供 rubidium 兼容 id），这些 id 都要算作已安装。
fn parse_forge(text: &str) -> Option<ModMeta> {
    let v: toml::Value = toml::from_str(text).ok()?;
    let mods = v.get("mods")?.as_array()?;
    let mut own_ids = Vec::new();
    let mut name = String::new();
    for m in mods {
        let Some(id) = m.get("modId").and_then(|v| v.as_str()) else {
            continue;
        };
        let id = clean_id(id);
        if id.is_empty() {
            continue;
        }
        if name.is_empty() {
            name = m
                .get("displayName")
                .and_then(|v| v.as_str())
                .unwrap_or(&id)
                .to_string();
        }
        push_unique(&mut own_ids, id);
    }
    let id = own_ids.first()?.clone();
    if name.is_empty() {
        name = id.clone();
    }

    let mut depends = Vec::new();
    let mut breaks = Vec::new();
    if let Some(deps) = v.get("dependencies").and_then(|v| v.as_table()) {
        for list in deps.values() {
            let Some(list) = list.as_array() else {
                continue;
            };
            for dep in list {
                let Some(dep_id) = dep.get("modId").and_then(|v| v.as_str()) else {
                    continue;
                };
                let dep_id = clean_id(dep_id);
                if dep_id.is_empty() {
                    continue;
                }
                let kind = dep.get("type").and_then(|v| v.as_str()).unwrap_or_default();
                let side = dep.get("side").and_then(|v| v.as_str()).unwrap_or("BOTH");
                if side.eq_ignore_ascii_case("SERVER") {
                    continue;
                }
                let required = dep
                    .get("mandatory")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                    || kind.eq_ignore_ascii_case("required");
                if kind.eq_ignore_ascii_case("incompatible") {
                    push_unique(&mut breaks, dep_id);
                } else if required {
                    push_unique(&mut depends, dep_id);
                }
            }
        }
    }

    Some(ModMeta {
        file: String::new(),
        name,
        own_ids: own_ids.clone(),
        provided_ids: own_ids,
        depends,
        breaks,
        style: "forge".into(),
    })
}

fn read_meta_from_archive<R: Read + Seek>(archive: &mut zip::ZipArchive<R>) -> Option<ModMeta> {
    if let Some(text) = read_entry(archive, "fabric.mod.json") {
        return parse_fabric(&text);
    }
    if let Some(text) = read_entry(archive, "quilt.mod.json") {
        return parse_quilt(&text);
    }
    if let Some(text) = read_entry(archive, "META-INF/neoforge.mods.toml") {
        return parse_forge(&text);
    }
    if let Some(text) = read_entry(archive, "META-INF/mods.toml") {
        return parse_forge(&text);
    }
    None
}

/// 找出 jar 内部的 Jar-in-Jar 文件。Forge 用 META-INF/jarjar，
/// Fabric / Quilt 用 META-INF/jars。
fn nested_jar_names<R: Read + Seek>(archive: &mut zip::ZipArchive<R>) -> Vec<String> {
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        let Ok(name) = entry.name() else {
            continue;
        };
        let name = name.to_string();
        let lower = name.to_lowercase();
        if lower.ends_with(".jar")
            && (lower.starts_with("meta-inf/jarjar/") || lower.starts_with("meta-inf/jars/"))
        {
            out.push(name);
        }
    }
    out
}

/// 读取内置 jar 的 mod id，最多递归三层。内置依赖同样会被加载器注册，
/// 因此它们也能满足其他模组声明的 required 前置。
fn collect_nested_ids<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    depth: usize,
) -> Vec<String> {
    if depth == 0 {
        return Vec::new();
    }
    let mut ids = Vec::new();
    for name in nested_jar_names(archive) {
        let Some(bytes) = read_entry_bytes(archive, &name) else {
            continue;
        };
        let Ok(mut nested) = zip::ZipArchive::new(Cursor::new(bytes)) else {
            continue;
        };
        if let Some(meta) = read_meta_from_archive(&mut nested) {
            for id in meta.provided_ids {
                push_unique(&mut ids, id);
            }
        }
        for id in collect_nested_ids(&mut nested, depth - 1) {
            push_unique(&mut ids, id);
        }
    }
    ids
}

fn read_mod_meta(path: &Path) -> Option<ModMeta> {
    let file = File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut meta = read_meta_from_archive(&mut archive)?;
    meta.file = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    for id in collect_nested_ids(&mut archive, 2) {
        push_unique(&mut meta.provided_ids, id);
    }
    Some(meta)
}

fn scan_mods_dir(mods_dir: &Path) -> Vec<ModMeta> {
    let Ok(entries) = std::fs::read_dir(mods_dir) else {
        return Vec::new();
    };
    let old = load_mod_cache(mods_dir);
    let mut next = ModCacheFile::default();
    let mut mods = Vec::new();
    let mut dirty = false;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        if !name.ends_with(".jar") {
            continue;
        }
        let Some((size, modified)) = mod_stamp(&path) else {
            continue;
        };
        let cached = old
            .entries
            .get(&name)
            .filter(|c| c.size == size && c.modified == modified)
            .map(|c| c.meta.clone());
        let meta = match cached {
            Some(meta) => meta,
            None => {
                dirty = true;
                match read_mod_meta(&path) {
                    Some(meta) => meta,
                    None => continue,
                }
            }
        };
        next.entries.insert(
            name,
            CachedModMeta {
                size,
                modified,
                meta: meta.clone(),
            },
        );
        mods.push(meta);
    }
    // 缓存条目数量变化、或本次有重新解析，都写回；否则跳过磁盘写入。
    if dirty || next.entries.len() != old.entries.len() {
        save_mod_cache(mods_dir, &next);
    }
    mods.sort_by(|a, b| a.file.cmp(&b.file));
    mods
}

/// 纯分析：输入已解析的模组元数据，输出问题列表。
fn analyze(mods: &[ModMeta], loader: &str) -> Vec<ModIssue> {
    let mut issues = Vec::new();
    let loader = loader.to_lowercase();
    let installed: HashSet<String> = mods
        .iter()
        .flat_map(|m| m.provided_ids.iter().cloned())
        .collect();

    // 1. 重复 mod id：同一个模组装了多个顶层版本。
    // 内置 jar 可能被多个模组各自打包一次，不算重复安装。
    let mut by_id: HashMap<String, Vec<String>> = HashMap::new();
    for m in mods {
        for id in &m.own_ids {
            by_id.entry(id.clone()).or_default().push(m.file.clone());
        }
    }
    for files in by_id.values_mut() {
        files.sort();
        files.dedup();
    }
    for (id, files) in &by_id {
        if files.len() > 1 {
            issues.push(ModIssue {
                severity: "error".into(),
                kind: "duplicate".into(),
                message: format!("模组 {id} 安装了 {} 个版本，游戏可能直接崩溃", files.len()),
                files: files.clone(),
            });
        }
    }

    // 2. 加载器错装：Fabric 模组放进 Forge 实例，反之亦然。
    for m in mods {
        if m.own_ids.is_empty() {
            continue;
        }
        let mismatch = matches!(
            (loader.as_str(), m.style.as_str()),
            ("forge" | "neoforge", "fabric" | "quilt")
                | ("fabric" | "quilt", "forge")
                | ("vanilla", _)
        );
        if mismatch {
            issues.push(ModIssue {
                severity: "error".into(),
                kind: "loader-mismatch".into(),
                message: format!(
                    "{} 是 {} 模组，但实例加载器是 {}",
                    m.file,
                    m.style,
                    if loader.is_empty() {
                        "未知"
                    } else {
                        loader.as_str()
                    }
                ),
                files: vec![m.file.clone()],
            });
        }
    }

    // 3. 必需前置缺失。按 mod id 判断，不要求版本号完全一致；
    // Jar-in-Jar 中提供的依赖也算已安装。
    let mut reported: HashSet<(String, String)> = HashSet::new();
    for m in mods {
        for dep in &m.depends {
            if is_builtin(dep) || installed.contains(dep) {
                continue;
            }
            if !reported.insert((m.file.clone(), dep.clone())) {
                continue;
            }
            issues.push(ModIssue {
                severity: "warning".into(),
                kind: "missing-dependency".into(),
                message: format!(
                    "{}（{}）需要前置 {}，但 mods 目录里没有",
                    m.name, m.file, dep
                ),
                files: vec![m.file.clone()],
            });
        }
    }

    // 4. 模组明确声明的不兼容项。
    let mut providers: HashMap<String, Vec<String>> = HashMap::new();
    for m in mods {
        for id in &m.provided_ids {
            providers
                .entry(id.clone())
                .or_default()
                .push(m.file.clone());
        }
    }
    for files in providers.values_mut() {
        files.sort();
        files.dedup();
    }
    for m in mods {
        for broken in &m.breaks {
            if is_builtin(broken) || !installed.contains(broken) {
                continue;
            }
            let files = providers.get(broken).cloned().unwrap_or_default();
            issues.push(ModIssue {
                severity: "error".into(),
                kind: "incompatible".into(),
                message: format!("{} 声明与 {} 不兼容", m.name, broken),
                files: std::iter::once(m.file.clone()).chain(files).collect(),
            });
        }
    }

    issues
}

/// 实例已安装模组：返回每个 jar 的文件名与它能提供的全部 mod id。
///
/// 供「游戏优化」页判断性能优化模组是否已经装好（包含 jar-in-jar）。
pub fn instance_mod_entries(version_id: &str) -> Vec<(String, Vec<String>)> {
    let Some(meta) = crate::versions::load_instance(version_id) else {
        return Vec::new();
    };
    scan_mods_dir(&meta.run_dir().join("mods"))
        .into_iter()
        .map(|m| (m.file, m.provided_ids))
        .collect()
}

/// 扫描实例的 mods 目录并做启动前预检。
///
/// 放到阻塞线程池里跑（`async` 命令不会占住主线程）：以前同步命令跑在主线程上，
/// 模组多或磁盘慢时会把整个界面卡住，表现出来就是点「启动游戏」没有任何反应。
/// 另外用 `catch_unwind` 兜住 panic：预检只是提示，绝不能阻断启动。
#[tauri::command]
pub async fn preflight_instance(version_id: String) -> Result<PreflightReport, String> {
    crate::diag_log::write(&format!("[preflight] 开始 version={version_id}"));
    let id = version_id.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| preflight_sync(&id)))
    })
    .await;
    let result = match joined {
        Ok(Ok(res)) => res,
        Ok(Err(_)) => Err("启动前预检异常（已跳过预检）".to_string()),
        Err(err) => Err(format!("启动前预检任务异常：{err}")),
    };
    match &result {
        Ok(report) => crate::diag_log::write(&format!(
            "[preflight] 完成 mods={} issues={}",
            report.mod_count,
            report.issues.len()
        )),
        Err(err) => crate::diag_log::write(&format!("[preflight] 失败：{err}")),
    }
    result
}

fn preflight_sync(version_id: &str) -> Result<PreflightReport, String> {
    let meta = crate::versions::load_instance(version_id)
        .ok_or_else(|| format!("找不到实例：{version_id}"))?;
    let mods_dir = meta.run_dir().join("mods");
    let mods = scan_mods_dir(&mods_dir);
    let issues = analyze(&mods, &meta.local.loader);
    Ok(PreflightReport {
        mod_count: mods.len(),
        issues,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn meta(id: &str, file: &str, style: &str) -> ModMeta {
        ModMeta {
            file: file.into(),
            name: id.into(),
            own_ids: vec![id.into()],
            provided_ids: vec![id.into()],
            style: style.into(),
            ..Default::default()
        }
    }

    #[test]
    fn parses_fabric_dependencies() {
        let m = parse_fabric(
            r#"{"id":"sodium","name":"Sodium","depends":{"minecraft":"*","fabric-api":"*"}}"#,
        )
        .unwrap();
        assert_eq!(m.own_ids, vec!["sodium".to_string()]);
        assert!(m.depends.contains(&"fabric-api".to_string()));
    }

    #[test]
    fn parses_fabric_provides() {
        let m = parse_fabric(
            r#"{"id":"embeddium","name":"Embeddium","provides":["sodium"],"depends":{"minecraft":"*"}}"#,
        )
        .unwrap();
        assert!(m.provided_ids.contains(&"sodium".to_string()));
        assert_eq!(m.own_ids, vec!["embeddium"]);
    }

    #[test]
    fn detects_duplicate_and_missing_dependency() {
        let mut a = meta("jei", "jei-1.jar", "forge");
        a.depends = vec!["forge".into(), "mezzconfig".into()];
        let b = meta("jei", "jei-2.jar", "forge");
        let issues = analyze(&[a, b], "forge");
        assert!(issues.iter().any(|i| i.kind == "duplicate"));
        assert!(issues.iter().any(|i| i.kind == "missing-dependency"));
    }

    #[test]
    fn detects_loader_mismatch() {
        let issues = analyze(&[meta("sodium", "sodium.jar", "fabric")], "forge");
        assert!(issues.iter().any(|i| i.kind == "loader-mismatch"));
    }

    #[test]
    fn parses_forge_required_dependency() {
        let text = r#"
[[mods]]
modId="jei"
displayName="JEI"

[[dependencies.jei]]
modId="forge"
mandatory=true
[[dependencies.jei]]
modId="mezzconfig"
mandatory=true
[[dependencies.jei]]
modId="optionalmod"
mandatory=false
"#;
        let m = parse_forge(text).unwrap();
        assert_eq!(m.own_ids, vec!["jei".to_string()]);
        assert!(m.depends.contains(&"forge".to_string()));
        assert!(m.depends.contains(&"mezzconfig".to_string()));
        assert!(!m.depends.contains(&"optionalmod".to_string()));
    }

    #[test]
    fn parses_forge_inline_comments_without_polluting_ids() {
        let text = r#"
[[mods]] #mandatory
modId="jei" #mandatory
displayName="Just Enough Items" #mandatory

[[dependencies.jeresources]]
modId="jei" #mandatory
mandatory=true
versionRange="[15.2.0,)" #mandatory
"#;
        let m = parse_forge(text).unwrap();
        assert_eq!(m.own_ids, vec!["jei"]);
        assert_eq!(m.name, "Just Enough Items");
        assert!(m.depends.contains(&"jei".to_string()));
        assert!(!m.depends.iter().any(|d| d.contains('#')));
    }

    #[test]
    fn parses_forge_multiple_mod_entries() {
        let text = r#"
[[mods]]
modId="embeddium"
displayName="Embeddium"

[[mods]]
modId="rubidium"
displayName="Rubidium (Embeddium)"
"#;
        let m = parse_forge(text).unwrap();
        assert_eq!(m.own_ids, vec!["embeddium", "rubidium"]);
        assert_eq!(
            m.own_ids,
            vec!["embeddium".to_string(), "rubidium".to_string()]
        );
    }

    #[test]
    fn parses_neoforge_required_type() {
        let text = r#"
[[mods]]
modId="example"
displayName="Example"

[[dependencies.example]]
modId="neoforge"
type="required"
"#;
        let m = parse_forge(text).unwrap();
        assert!(m.depends.contains(&"neoforge".to_string()));
    }

    #[test]
    fn installed_dependency_satisfies_even_if_version_differs() {
        let mut dependent = meta("jer", "jer.jar", "forge");
        dependent.depends = vec!["jei".into()];
        let installed = meta("jei", "jei-15.3.0.4.jar", "forge");
        let issues = analyze(&[dependent, installed], "forge");
        assert!(!issues.iter().any(|i| i.kind == "missing-dependency"));
    }

    #[test]
    fn nested_jar_ids_are_collected() {
        let nested = {
            let mut buf = Cursor::new(Vec::new());
            {
                let mut zip = zip::ZipWriter::new(&mut buf);
                zip.start_file(
                    "META-INF/mods.toml",
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
                zip.write_all(
                    br#"
[[mods]]
modId="flywheel"
displayName="Flywheel"
"#,
                )
                .unwrap();
                zip.finish().unwrap();
            }
            buf.into_inner()
        };

        let outer = {
            let mut buf = Cursor::new(Vec::new());
            {
                let mut zip = zip::ZipWriter::new(&mut buf);
                zip.start_file(
                    "META-INF/jarjar/flywheel-forge-1.20.1-0.6.10-7.jar",
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
                zip.write_all(&nested).unwrap();
                zip.finish().unwrap();
            }
            buf.into_inner()
        };

        let mut archive = zip::ZipArchive::new(Cursor::new(outer)).unwrap();
        let ids = collect_nested_ids(&mut archive, 2);
        assert!(ids.contains(&"flywheel".to_string()));
    }

    #[test]
    fn mod_metadata_cache_reuses_unchanged_jars() {
        let dir = std::env::temp_dir().join(format!(
            "mcw-modcache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let jar = dir.join("demo.jar");
        {
            let file = std::fs::File::create(&jar).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(br#"{"id":"demo","name":"Demo","depends":{"minecraft":"*"}}"#)
                .unwrap();
            zip.finish().unwrap();
        }
        let first = scan_mods_dir(&dir);
        assert_eq!(first.len(), 1);
        assert!(mod_cache_path(&dir).exists());
        let second = scan_mods_dir(&dir);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].own_ids, vec!["demo".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
