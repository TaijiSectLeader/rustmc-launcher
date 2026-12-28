//! HMCL 风格的实例管理操作：重命名、复制、删除（启动器回收站）、清理日志、打开目录。
//!
//! 设计原则与 HMCL 的实例菜单保持一致：
//! - 复制实例会带上 mods / config / 资源包 / 光影和独立设置，默认不带存档，可勾选一并复制；
//! - 删除本地实例不直接抹掉世界，而是移动到启动器目录下的 `trash/`，用户还能手动找回；
//! - 外部登记的实例只移除本启动器的登记信息，绝不修改、删除原启动器的文件；
//! - 游戏进程尚未退出时禁止重命名 / 复制 / 删除，避免把正在运行的游戏目录搬走。

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

use crate::model::LocalVersion;
use crate::versions::{self, InstanceMeta};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteInstanceResult {
    pub name: String,
    /// 是否是外部登记实例（只移除登记，不删除原目录）。
    pub external: bool,
    /// 本地实例被移入启动器回收站后的绝对路径；外部实例为空。
    pub trashed_to: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanInstanceLogsResult {
    pub removed_files: usize,
    pub freed_bytes: u64,
}

fn ensure_not_running(instance_id: &str) -> Result<(), String> {
    if crate::launch::is_instance_running(instance_id) {
        return Err("该实例的游戏正在运行，请先退出游戏再操作".into());
    }
    Ok(())
}

fn instance_dir_at(versions_root: &Path, id: &str) -> PathBuf {
    versions_root.join(id)
}

fn load_instance_at(versions_root: &Path, id: &str) -> Option<InstanceMeta> {
    let text = fs::read_to_string(instance_dir_at(versions_root, id).join("instance.json")).ok()?;
    serde_json::from_str::<InstanceMeta>(&text).ok()
}

fn save_instance_at(versions_root: &Path, meta: &InstanceMeta) -> Result<(), String> {
    let dir = instance_dir_at(versions_root, &meta.local.id);
    fs::create_dir_all(&dir).map_err(|e| format!("创建实例目录失败：{e}"))?;
    let text = serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?;
    fs::write(dir.join("instance.json"), text).map_err(|e| format!("写入实例信息失败：{e}"))
}

fn now_secs() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string()
}

fn copy_dir_with_skip(
    src: &Path,
    dst: &Path,
    skip_top: &[&str],
    skip_saves: bool,
) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建目录失败：{e}"))?;
    let entries = fs::read_dir(src).map_err(|e| format!("读取目录失败：{e}"))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if skip_top.iter().any(|n| *n == name) || (skip_saves && name == "saves") {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        let file_type = entry
            .file_type()
            .map_err(|e| format!("读取文件类型失败：{e}"))?;
        if file_type.is_symlink() {
            // 不跟随符号链接，避免把外部目录或循环链接一起复制。
            continue;
        }
        if file_type.is_dir() {
            copy_dir_with_skip(&src_path, &dst_path, &[], false)?;
        } else if file_type.is_file() {
            fs::copy(&src_path, &dst_path)
                .map_err(|e| format!("复制 {} 失败：{e}", src_path.display()))?;
        }
    }
    Ok(())
}

fn rename_instance_in(
    versions_root: &Path,
    instance_id: &str,
    raw_new_name: &str,
) -> Result<LocalVersion, String> {
    let mut meta = load_instance_at(versions_root, instance_id).ok_or("实例不存在")?;
    let new_name = versions::validate_instance_name(raw_new_name)?;
    let old_name = meta.local.name.clone();
    if new_name == meta.local.id && new_name == old_name {
        return Ok(meta.local);
    }

    // 只有“目录 ID 与显示名一致”的本启动器实例才同步重命名文件夹；
    // 外部登记实例、整合包实例（目录带随机后缀）和复制导入实例只改显示名，
    // 避免破坏外部目录和版本继承关系。
    let folder_matches_name = !meta.is_external() && meta.local.id == old_name;
    if folder_matches_name && new_name != meta.local.id {
        let old_dir = instance_dir_at(versions_root, instance_id);
        let new_dir = instance_dir_at(versions_root, &new_name);
        if new_dir.exists() {
            return Err(format!("已存在同名实例或文件夹「{new_name}」，换一个名字"));
        }
        fs::rename(&old_dir, &new_dir).map_err(|e| format!("重命名实例目录失败：{e}"))?;
        meta.local.id = new_name.clone();
        meta.local.name = new_name.clone();
        if let Err(e) = save_instance_at(versions_root, &meta) {
            meta.local.id = instance_id.to_string();
            meta.local.name = old_name;
            // 尽力回滚目录，避免留下“目录名和实例 ID 不一致”的中间状态。
            let _ = fs::rename(&new_dir, &old_dir);
            return Err(e);
        }
        // 实例内 jar 文件名保持不变：Forge / NeoForge 的 ignoreList 依赖安装器
        // 生成的 jar 名，改 jar 名会让 Forge 误把原版 jar 也放进类路径而崩溃。
    } else {
        meta.local.name = new_name;
        save_instance_at(versions_root, &meta)?;
    }
    Ok(meta.local)
}

fn duplicate_instance_in(
    versions_root: &Path,
    instance_id: &str,
    raw_new_name: &str,
    copy_saves: bool,
) -> Result<LocalVersion, String> {
    let meta = load_instance_at(versions_root, instance_id).ok_or("实例不存在")?;
    if meta.is_external() {
        return Err(
            "外部登记的实例不支持直接复制；请在「实例管理 → 其他启动器游戏」里用「复制导入」创建本地副本"
                .into(),
        );
    }
    let new_name = versions::validate_instance_name(raw_new_name)?;
    let old_dir = instance_dir_at(versions_root, instance_id);
    let new_dir = instance_dir_at(versions_root, &new_name);
    if new_dir.exists() {
        return Err(format!("已存在同名实例或文件夹「{new_name}」，换一个名字"));
    }
    copy_dir_with_skip(
        &old_dir,
        &new_dir,
        &["logs", "crash-reports", "natives"],
        !copy_saves,
    )?;
    let mut dup = meta;
    dup.local.id = new_name.clone();
    dup.local.name = new_name.clone();
    dup.local.installed_at = now_secs();
    if !new_dir.join(&dup.jar).is_file() {
        let _ = fs::remove_dir_all(&new_dir);
        return Err("实例缺少客户端 jar，无法复制；请先重新补全游戏文件".into());
    }
    if let Err(e) = save_instance_at(versions_root, &dup) {
        let _ = fs::remove_dir_all(&new_dir);
        return Err(e);
    }
    Ok(dup.local)
}

fn delete_instance_in(
    versions_root: &Path,
    trash_root: &Path,
    instance_id: &str,
) -> Result<DeleteInstanceResult, String> {
    let meta = load_instance_at(versions_root, instance_id).ok_or("实例不存在")?;
    let name = meta.local.name.clone();
    let dir = instance_dir_at(versions_root, instance_id);
    if meta.is_external() {
        // 只删除本启动器 versions/ 下的登记目录；外部游戏目录原样保留。
        fs::remove_dir_all(&dir).map_err(|e| format!("移除实例登记失败：{e}"))?;
        return Ok(DeleteInstanceResult {
            name,
            external: true,
            trashed_to: String::new(),
        });
    }
    fs::create_dir_all(trash_root).map_err(|e| format!("创建回收站目录失败：{e}"))?;
    let stamp = now_secs();
    let mut dest = trash_root.join(format!("{instance_id}-{stamp}"));
    let mut n = 1;
    while dest.exists() {
        dest = trash_root.join(format!("{instance_id}-{stamp}-{n}"));
        n += 1;
    }
    fs::rename(&dir, &dest).map_err(|e| format!("删除实例失败（文件可能被占用）：{e}"))?;
    Ok(DeleteInstanceResult {
        name,
        external: false,
        trashed_to: dest.to_string_lossy().into_owned(),
    })
}

/// 统计目录下的文件数与总字节数（不跟随符号链接）。
fn dir_stats(dir: &Path) -> (usize, u64) {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            let (f, b) = dir_stats(&path);
            files += f;
            bytes += b;
        } else if ft.is_file() {
            files += 1;
            bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    (files, bytes)
}

fn clear_dir_children(dir: &Path) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取目录失败：{e}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() || ft.is_file() {
            fs::remove_file(&path)
                .map_err(|e| format!("清理文件 {} 失败：{e}", path.display()))?;
        } else if ft.is_dir() {
            fs::remove_dir_all(&path)
                .map_err(|e| format!("清理目录 {} 失败：{e}", path.display()))?;
        }
    }
    Ok(())
}

fn clean_logs_in(run_dir: &Path) -> Result<CleanInstanceLogsResult, String> {
    let mut removed_files = 0usize;
    let mut freed_bytes = 0u64;
    for sub in ["logs", "crash-reports"] {
        let dir = run_dir.join(sub);
        if !dir.is_dir() {
            continue;
        }
        let (files, bytes) = dir_stats(&dir);
        clear_dir_children(&dir)?;
        removed_files += files;
        freed_bytes += bytes;
    }
    Ok(CleanInstanceLogsResult {
        removed_files,
        freed_bytes,
    })
}

/// 重命名实例。
///
/// 下载安装 / 加载器安装的本启动器实例（目录名与显示名相同）会同时重命名
/// 游戏目录；外部实例、整合包实例只改显示名。名称规则与安装向导一致。
#[tauri::command]
pub fn rename_instance(instance_id: String, new_name: String) -> Result<LocalVersion, String> {
    ensure_not_running(&instance_id)?;
    rename_instance_in(&crate::paths::versions_dir(), &instance_id, &new_name)
}

/// 复制游戏实例（默认不复制存档，可勾选一并复制）。
#[tauri::command]
pub fn duplicate_instance(
    instance_id: String,
    new_name: String,
    copy_saves: bool,
) -> Result<LocalVersion, String> {
    ensure_not_running(&instance_id)?;
    duplicate_instance_in(
        &crate::paths::versions_dir(),
        &instance_id,
        &new_name,
        copy_saves,
    )
}

/// 删除实例：本地实例移动到启动器 `trash/` 回收站，外部实例只移除登记。
#[tauri::command]
pub fn delete_instance(instance_id: String) -> Result<DeleteInstanceResult, String> {
    ensure_not_running(&instance_id)?;
    delete_instance_in(
        &crate::paths::versions_dir(),
        &crate::paths::root_dir().join("trash"),
        &instance_id,
    )
}

/// 清理实例的 logs/ 与 crash-reports/（HMCL 的「清理游戏文件夹」）。
#[tauri::command]
pub fn clean_instance_logs(instance_id: String) -> Result<CleanInstanceLogsResult, String> {
    let meta = versions::load_instance(&instance_id).ok_or("实例不存在")?;
    clean_logs_in(&meta.run_dir())
}

/// 在系统文件管理器中打开实例运行目录（mods、saves、logs 所在目录）。
#[tauri::command]
pub fn open_instance_dir(instance_id: String) -> Result<(), String> {
    let meta = versions::load_instance(&instance_id).ok_or("实例不存在")?;
    let dir = meta.run_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建实例目录失败：{e}"))?;
    crate::content::open_folder(&dir)
}

/// 设置启动后直接进入的世界 / 服务器（HMCL 的「快速游玩」）。
///
/// `kind`：空字符串（关闭）、`singleplayer`（存档文件夹名）、
/// `multiplayer`（服务器地址）、`realms`（Realms ID）。
#[tauri::command]
pub fn set_instance_quick_play(
    instance_id: String,
    kind: String,
    target: String,
) -> Result<LocalVersion, String> {
    let mut meta = versions::load_instance(&instance_id).ok_or("实例不存在")?;
    let kind = kind.trim().to_ascii_lowercase();
    let target = target.trim().to_string();
    if !matches!(kind.as_str(), "" | "singleplayer" | "multiplayer" | "realms") {
        return Err(format!("不支持的快速进入类型：{kind}"));
    }
    if kind.is_empty() {
        meta.local.quick_play_kind.clear();
        meta.local.quick_play_target.clear();
    } else {
        if target.is_empty() {
            return Err("请填写要进入的存档名或服务器地址".into());
        }
        if target.chars().count() > 256 || target.contains('\n') || target.contains('\r') {
            return Err("快速进入目标过长或包含换行符".into());
        }
        meta.local.quick_play_kind = kind;
        meta.local.quick_play_target = target;
    }
    versions::save_instance(&meta)?;
    Ok(meta.local)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mcw-instances-test-{}-{}-{}",
            std::process::id(),
            tag,
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("versions")).unwrap();
        dir
    }

    fn make_instance(versions_root: &Path, id: &str, name: &str, external: bool) {
        let dir = versions_root.join(id);
        fs::create_dir_all(dir.join("mods")).unwrap();
        fs::create_dir_all(dir.join("saves/World1")).unwrap();
        fs::create_dir_all(dir.join("logs")).unwrap();
        fs::create_dir_all(dir.join("crash-reports")).unwrap();
        fs::write(dir.join("mods/demo.jar"), b"mod").unwrap();
        fs::write(dir.join("saves/World1/level.dat"), b"level").unwrap();
        fs::write(dir.join("logs/latest.log"), b"log-line").unwrap();
        fs::write(dir.join("crash-reports/crash.txt"), b"crash").unwrap();
        fs::write(dir.join("options.txt"), b"lang:zh_cn\n").unwrap();
        let jar = if external {
            PathBuf::from("/tmp/external.jar")
        } else {
            let jar_name = format!("{id}.jar");
            fs::write(dir.join(&jar_name), b"jar").unwrap();
            dir.join(&jar_name)
        };
        let meta = InstanceMeta {
            local: LocalVersion {
                id: id.to_string(),
                name: name.to_string(),
                mc_version: "1.20.1".into(),
                loader: "Vanilla".into(),
                installed_at: "1".into(),
                external,
                ..Default::default()
            },
            jar: if external {
                "external.jar".into()
            } else {
                format!("{id}.jar")
            },
            external_jar: if external {
                jar.to_string_lossy().into_owned()
            } else {
                String::new()
            },
            game_root: if external {
                "/tmp/.minecraft".into()
            } else {
                String::new()
            },
            ..Default::default()
        };
        save_instance_at(versions_root, &meta).unwrap();
    }

    #[test]
    fn rename_moves_folder_and_keeps_jar_name() {
        let root = temp_root("rename");
        let versions = root.join("versions");
        make_instance(&versions, "OldName", "OldName", false);
        let renamed = rename_instance_in(&versions, "OldName", "NewName").unwrap();
        assert_eq!(renamed.id, "NewName");
        assert_eq!(renamed.name, "NewName");
        assert!(!versions.join("OldName").exists());
        assert!(versions.join("NewName/instance.json").exists());
        // jar 文件名不能跟着改：Forge 的 ignoreList 依赖安装器生成的 jar 名。
        assert!(versions.join("NewName/OldName.jar").exists());
        let meta = load_instance_at(&versions, "NewName").unwrap();
        assert_eq!(meta.jar, "OldName.jar");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_rejects_invalid_and_duplicate_names() {
        let root = temp_root("rename-bad");
        let versions = root.join("versions");
        make_instance(&versions, "First", "First", false);
        make_instance(&versions, "Second", "Second", false);
        assert!(rename_instance_in(&versions, "First", "-bad").is_err());
        assert!(rename_instance_in(&versions, "First", "Second").is_err());
        assert!(versions.join("First").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_external_only_changes_display_name() {
        let root = temp_root("rename-ext");
        let versions = root.join("versions");
        make_instance(&versions, "external-1", "Old Display", true);
        let renamed = rename_instance_in(&versions, "external-1", "New Display").unwrap();
        assert_eq!(renamed.id, "external-1");
        assert_eq!(renamed.name, "New Display");
        assert!(versions.join("external-1/instance.json").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_copies_mods_but_skips_saves_and_logs_by_default() {
        let root = temp_root("dup");
        let versions = root.join("versions");
        make_instance(&versions, "Base", "Base", false);
        let dup = duplicate_instance_in(&versions, "Base", "CopyA", false).unwrap();
        assert_eq!(dup.id, "CopyA");
        assert!(versions.join("CopyA/mods/demo.jar").exists());
        assert!(versions.join("CopyA/options.txt").exists());
        assert!(versions.join("CopyA/Base.jar").exists());
        assert!(!versions.join("CopyA/saves").exists());
        assert!(!versions.join("CopyA/logs").exists());
        assert!(versions.join("Base/saves/World1/level.dat").exists());

        let dup2 = duplicate_instance_in(&versions, "Base", "CopyB", true).unwrap();
        assert_eq!(dup2.name, "CopyB");
        assert!(versions.join("CopyB/saves/World1/level.dat").exists());
        assert!(!versions.join("CopyB/logs").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_moves_local_instance_to_trash_and_only_unregisters_external() {
        let root = temp_root("delete");
        let versions = root.join("versions");
        let trash = root.join("trash");
        make_instance(&versions, "Local", "Local", false);
        let res = delete_instance_in(&versions, &trash, "Local").unwrap();
        assert!(!res.external);
        assert!(!versions.join("Local").exists());
        let trashed = PathBuf::from(&res.trashed_to);
        assert!(trashed.join("saves/World1/level.dat").exists());
        assert!(trashed.join("instance.json").exists());

        make_instance(&versions, "ext-1", "External", true);
        let res = delete_instance_in(&versions, &trash, "ext-1").unwrap();
        assert!(res.external);
        assert!(res.trashed_to.is_empty());
        assert!(!versions.join("ext-1").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn clean_logs_removes_logs_and_crash_reports_only() {
        let root = temp_root("clean");
        let versions = root.join("versions");
        make_instance(&versions, "CleanMe", "CleanMe", false);
        let run_dir = versions.join("CleanMe");
        let res = clean_logs_in(&run_dir).unwrap();
        assert_eq!(res.removed_files, 2);
        assert_eq!(res.freed_bytes, 8 + 5);
        assert!(run_dir.join("logs").is_dir());
        assert!(run_dir.join("crash-reports").is_dir());
        assert!(fs::read_dir(run_dir.join("logs")).unwrap().next().is_none());
        assert!(run_dir.join("mods/demo.jar").exists());
        assert!(run_dir.join("saves/World1/level.dat").exists());
        let _ = fs::remove_dir_all(&root);
    }
}