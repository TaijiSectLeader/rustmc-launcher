//! 启动前模组预检：重复模组、缺失前置、加载器错装、声明冲突。
//!
//! 只读 jar 里的轻量元数据（fabric.mod.json / quilt.mod.json /
//! META-INF/mods.toml），不加载模组代码，因此不会因为模组本身报错而拖慢启动。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde::Serialize;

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

#[derive(Debug, Clone, Default)]
struct ModMeta {
    file: String,
    id: String,
    name: String,
    /// required 依赖的 mod id。
    depends: Vec<String>,
    /// 明确声明不兼容的 mod id。
    breaks: Vec<String>,
    /// fabric / quilt / forge。
    style: String,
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

fn read_entry(archive: &mut zip::ZipArchive<File>, name: &str) -> Option<String> {
    let mut entry = archive.by_name(name).ok()?;
    let mut text = String::new();
    entry.read_to_string(&mut text).ok()?;
    Some(text)
}

fn parse_fabric(text: &str) -> Option<ModMeta> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let id = v.get("id")?.as_str()?.trim().to_string();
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
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    let breaks = v
        .get("breaks")
        .and_then(|d| d.as_object())
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    Some(ModMeta {
        file: String::new(),
        id,
        name,
        depends,
        breaks,
        style: "fabric".into(),
    })
}

fn parse_quilt(text: &str) -> Option<ModMeta> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let id = v
        .get("quilt_loader")?
        .get("id")?
        .as_str()?
        .trim()
        .to_string();
    if id.is_empty() {
        return None;
    }
    let name = v
        .get("quilt_loader")
        .and_then(|q| q.get("metadata"))
        .and_then(|m| m.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or(&id)
        .to_string();
    let mut depends = Vec::new();
    if let Some(list) = v.get("quilt_loader").and_then(|q| q.get("depends")).and_then(|d| d.as_array()) {
        for entry in list {
            if let Some(dep) = entry.as_str() {
                depends.push(dep.to_string());
            } else if let Some(dep) = entry.get("id").and_then(|d| d.as_str()) {
                depends.push(dep.to_string());
            }
        }
    }
    Some(ModMeta {
        file: String::new(),
        id,
        name,
        depends,
        breaks: Vec::new(),
        style: "quilt".into(),
    })
}

/// 轻量解析 Forge/NeoForge 的 `mods.toml`。
///
/// 只取 `[[mods]]` 里的第一个 modId 作为主 mod，`[[dependencies.*]]`
/// 里 `mandatory=true` 的 modId 作为必需前置；不引入完整 TOML 解析器。
fn parse_forge(text: &str) -> Option<ModMeta> {
    let mut in_mods = false;
    let mut in_dependencies = false;
    let mut id = String::new();
    let mut name = String::new();
    let mut depends = Vec::new();
    let mut pending_dep: Option<String> = None;
    let mut pending_mandatory = false;

    let flush_dep = |depends: &mut Vec<String>, pending: &mut Option<String>, mandatory: &mut bool| {
        if *mandatory
            && let Some(dep) = pending.take()
        {
            depends.push(dep);
        }
        *pending = None;
        *mandatory = false;
    };

    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("[[mods]]") {
            flush_dep(&mut depends, &mut pending_dep, &mut pending_mandatory);
            in_mods = true;
            in_dependencies = false;
            continue;
        }
        if line.starts_with("[[dependencies") {
            flush_dep(&mut depends, &mut pending_dep, &mut pending_mandatory);
            in_dependencies = true;
            in_mods = false;
            continue;
        }
        if line.starts_with('[') {
            flush_dep(&mut depends, &mut pending_dep, &mut pending_mandatory);
            in_mods = false;
            in_dependencies = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix("modId") {
            if let Some(value) = rest.split('=').nth(1) {
                let value = value.trim().trim_matches('"').trim();
                if in_mods && id.is_empty() {
                    id = value.to_string();
                } else if in_dependencies {
                    flush_dep(&mut depends, &mut pending_dep, &mut pending_mandatory);
                    pending_dep = Some(value.to_string());
                }
            }
        } else if in_mods
            && name.is_empty()
            && let Some(rest) = line.strip_prefix("displayName")
            && let Some(value) = rest.split('=').nth(1)
        {
            name = value.trim().trim_matches('"').trim().to_string();
        } else if in_dependencies
            && let Some(rest) = line.strip_prefix("mandatory")
            && let Some(value) = rest.split('=').nth(1)
        {
            pending_mandatory = value.trim().eq_ignore_ascii_case("true");
        }
    }
    flush_dep(&mut depends, &mut pending_dep, &mut pending_mandatory);

    if id.is_empty() {
        return None;
    }
    Some(ModMeta {
        file: String::new(),
        name: if name.is_empty() { id.clone() } else { name },
        id,
        depends,
        breaks: Vec::new(),
        style: "forge".into(),
    })
}

fn read_mod_meta(path: &Path) -> Option<ModMeta> {
    let file = File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut meta = if let Some(text) = read_entry(&mut archive, "fabric.mod.json") {
        parse_fabric(&text)
    } else if let Some(text) = read_entry(&mut archive, "quilt.mod.json") {
        parse_quilt(&text)
    } else if let Some(text) = read_entry(&mut archive, "META-INF/neoforge.mods.toml") {
        parse_forge(&text)
    } else if let Some(text) = read_entry(&mut archive, "META-INF/mods.toml") {
        parse_forge(&text)
    } else {
        None
    }?;
    meta.file = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(meta)
}

/// 纯分析：输入已解析的模组元数据，输出问题列表。
fn analyze(mods: &[ModMeta], loader: &str) -> Vec<ModIssue> {
    let mut issues = Vec::new();
    let loader = loader.to_lowercase();
    let installed: HashSet<String> = mods.iter().map(|m| m.id.to_lowercase()).collect();

    // 1. 重复 mod id：同一个模组装了多个版本。
    let mut by_id: HashMap<String, Vec<String>> = HashMap::new();
    for m in mods {
        by_id.entry(m.id.to_lowercase()).or_default().push(m.file.clone());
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
                    if loader.is_empty() { "未知" } else { loader.as_str() }
                ),
                files: vec![m.file.clone()],
            });
        }
    }

    // 3. 必需前置缺失。
    for m in mods {
        for dep in &m.depends {
            let dep_l = dep.to_lowercase();
            if is_builtin(&dep_l) || installed.contains(&dep_l) {
                continue;
            }
            // Fabric API 在 jar 里的 mod id 是 fabric-api；有些模组写 fabric，
            // 这里不强行映射，保持保守提示，避免误报太多。
            issues.push(ModIssue {
                severity: "warning".into(),
                kind: "missing-dependency".into(),
                message: format!("{}（{}）需要前置 {}，但 mods 目录里没有", m.name, m.file, dep),
                files: vec![m.file.clone()],
            });
        }
    }

    // 4. 模组明确声明的不兼容项。
    for m in mods {
        for broken in &m.breaks {
            let broken_l = broken.to_lowercase();
            if is_builtin(&broken_l) || !installed.contains(&broken_l) {
                continue;
            }
            let files = by_id.get(&broken_l).cloned().unwrap_or_default();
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

/// 扫描实例的 mods 目录并做启动前预检。
#[tauri::command]
pub fn preflight_instance(version_id: String) -> Result<PreflightReport, String> {
    let meta = crate::versions::load_instance(&version_id)
        .ok_or_else(|| format!("找不到实例：{version_id}"))?;
    let mods_dir = meta.run_dir().join("mods");
    let Ok(entries) = std::fs::read_dir(&mods_dir) else {
        return Ok(PreflightReport::default());
    };
    let mut mods = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or_default();
        if !name.ends_with(".jar") {
            continue;
        }
        if let Some(meta) = read_mod_meta(&path) {
            mods.push(meta);
        }
    }
    let issues = analyze(&mods, &meta.local.loader);
    Ok(PreflightReport {
        mod_count: mods.len(),
        issues,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &str, file: &str, style: &str) -> ModMeta {
        ModMeta {
            id: id.into(),
            file: file.into(),
            name: id.into(),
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
        assert_eq!(m.id, "sodium");
        assert!(m.depends.contains(&"fabric-api".to_string()));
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
        assert_eq!(m.id, "jei");
        assert!(m.depends.contains(&"forge".to_string()));
        assert!(m.depends.contains(&"mezzconfig".to_string()));
        assert!(!m.depends.contains(&"optionalmod".to_string()));
    }
}
