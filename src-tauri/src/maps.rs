//! 实例地图（存档）管理：列出 `saves/` 下的世界，支持导入 / 导出 / 重命名 / 删除。
//!
//! - 列表读取 `level.dat`（gzip NBT）里的版本、游戏模式、硬核标记和最近游玩时间；
//! - 导入支持 `.zip` / `.mcworld` 压缩包和世界文件夹，自动识别外层是否多套了一层目录，
//!   同名存档自动追加 ` (2)` 之类的后缀，不会覆盖现有地图；
//! - 导出把世界目录打包成 zip（顶层带地图文件夹名），可直接分享或再次导入；
//! - 所有文件操作都限制在当前实例的 `saves/` 目录内，拒绝路径穿越。

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

use crate::content::{ContentImportResult, safe_file_name};

const MAX_LEVEL_DAT_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MapEntry {
    /// `saves/` 下的文件夹名（也是游戏里的存档目录名）。
    pub name: String,
    pub size_bytes: u64,
    pub file_count: u64,
    /// 最近修改时间（Unix 秒）。
    pub modified: Option<u64>,
    /// `level.dat` 里记录的 MC 版本名，例如 `1.20.1`。
    pub mc_version: Option<String>,
    /// survival / creative / adventure / spectator。
    pub game_mode: Option<String>,
    pub hardcore: bool,
    /// `level.dat` 里的 LastPlayed（毫秒转 Unix 秒）。
    pub last_played: Option<u64>,
}

fn instance_run_dir(instance_id: &str) -> Result<PathBuf, String> {
    let meta = crate::versions::load_instance(instance_id)
        .ok_or_else(|| format!("找不到实例：{instance_id}"))?;
    Ok(meta.run_dir())
}

fn saves_dir(instance_id: &str) -> Result<PathBuf, String> {
    Ok(instance_run_dir(instance_id)?.join("saves"))
}

/// 校验用户输入的地图文件夹名，拒绝路径分隔符、控制字符和 `.` / `..`。
fn validate_map_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("地图名称不能为空".into());
    }
    if name == "." || name == ".." {
        return Err("地图名称无效".into());
    }
    if name.chars().count() > 120 {
        return Err("地图名称太长（最多 120 个字符）".into());
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return Err("地图名称不能包含 \\ / : * ? \" < > | 等字符".into());
    }
    if name.ends_with('.') || name.starts_with('.') {
        return Err("地图名称不能以点号开头或结尾".into());
    }
    Ok(name.to_string())
}

fn unique_world_dest(saves: &Path, folder: &str) -> PathBuf {
    let base = safe_file_name(folder, "world");
    let mut dest = saves.join(&base);
    let mut suffix = 2;
    while dest.exists() {
        dest = saves.join(format!("{base} ({suffix})"));
        suffix += 1;
    }
    dest
}

fn dir_stats(dir: &Path) -> (u64, u64, Option<u64>) {
    let mut size = 0u64;
    let mut files = 0u64;
    let mut modified: Option<u64> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(reader) = fs::read_dir(&current) else {
            continue;
        };
        for entry in reader.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                size = size.saturating_add(meta.len());
                files += 1;
                if let Some(sec) = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                {
                    modified = Some(modified.map_or(sec, |m| m.max(sec)));
                }
            }
        }
    }
    (size, files, modified)
}

/* ---------------- level.dat（gzip NBT）解析 ---------------- */

#[derive(Debug, Default, PartialEq, Eq)]
struct LevelInfo {
    mc_version: Option<String>,
    game_mode: Option<String>,
    hardcore: bool,
    last_played: Option<u64>,
}

struct NbtReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> NbtReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], ()> {
        let end = self.pos.checked_add(len).ok_or(())?;
        if end > self.data.len() {
            return Err(());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, ()> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, ()> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn i32(&mut self) -> Result<i32, ()> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i64(&mut self) -> Result<i64, ()> {
        let b = self.take(8)?;
        Ok(i64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn string(&mut self) -> Result<String, ()> {
        let len = self.u16()? as usize;
        let bytes = self.take(len)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    /// 跳过一个指定类型的 NBT payload（用于跳过不关心的字段）。
    fn skip(&mut self, tag: u8) -> Result<(), ()> {
        match tag {
            1 => {
                self.take(1)?;
            }
            2 => {
                self.take(2)?;
            }
            3 | 5 => {
                self.take(4)?;
            }
            4 | 6 => {
                self.take(8)?;
            }
            7 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(());
                }
                self.take(len as usize)?;
            }
            8 => {
                let len = self.u16()? as usize;
                self.take(len)?;
            }
            9 => {
                let elem = self.u8()?;
                let len = self.i32()?;
                if len < 0 {
                    return Err(());
                }
                for _ in 0..len {
                    if elem == 0 {
                        break;
                    }
                    self.skip(elem)?;
                }
            }
            10 => loop {
                let t = self.u8()?;
                if t == 0 {
                    break;
                }
                let _ = self.string()?;
                self.skip(t)?;
            },
            11 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(());
                }
                self.take((len as usize).checked_mul(4).ok_or(())?)?;
            }
            12 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(());
                }
                self.take((len as usize).checked_mul(8).ok_or(())?)?;
            }
            _ => return Err(()),
        }
        Ok(())
    }
}

fn game_mode_name(value: i32) -> Option<String> {
    match value {
        0 => Some("survival".into()),
        1 => Some("creative".into()),
        2 => Some("adventure".into()),
        3 => Some("spectator".into()),
        _ => None,
    }
}

fn parse_version_compound(reader: &mut NbtReader<'_>, info: &mut LevelInfo) -> Result<(), ()> {
    loop {
        let t = reader.u8()?;
        if t == 0 {
            return Ok(());
        }
        let name = reader.string()?;
        if name == "Name" && t == 8 {
            let value = reader.string()?;
            if !value.trim().is_empty() {
                info.mc_version = Some(value.trim().to_string());
            }
        } else {
            reader.skip(t)?;
        }
    }
}

fn parse_data_compound(reader: &mut NbtReader<'_>, info: &mut LevelInfo) -> Result<(), ()> {
    loop {
        let t = reader.u8()?;
        if t == 0 {
            return Ok(());
        }
        let name = reader.string()?;
        match (name.as_str(), t) {
            ("GameType", 3) => {
                info.game_mode = game_mode_name(reader.i32()?);
            }
            ("Hardcore", 1) => {
                info.hardcore = reader.u8()? != 0;
            }
            ("LastPlayed", 4) => {
                let ms = reader.i64()?;
                if ms > 0 {
                    info.last_played = Some((ms / 1000) as u64);
                }
            }
            ("Version", 10) => parse_version_compound(reader, info)?,
            _ => reader.skip(t)?,
        }
    }
}

fn parse_level_nbt(data: &[u8]) -> Option<LevelInfo> {
    let mut reader = NbtReader::new(data);
    if reader.u8().ok()? != 10 {
        return None;
    }
    let _root_name = reader.string().ok()?;
    let mut info = LevelInfo::default();
    loop {
        let t = reader.u8().ok()?;
        if t == 0 {
            break;
        }
        let name = reader.string().ok()?;
        if name == "Data" && t == 10 {
            parse_data_compound(&mut reader, &mut info).ok()?;
            break;
        }
        reader.skip(t).ok()?;
    }
    Some(info)
}

fn read_level_info(level_dat: &Path) -> Option<LevelInfo> {
    let file = fs::File::open(level_dat).ok()?;
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(file)
        .take(MAX_LEVEL_DAT_BYTES)
        .read_to_end(&mut data)
        .ok()?;
    parse_level_nbt(&data)
}

/* ---------------- 列出 / 导入 / 导出 ---------------- */

fn list_maps_sync(instance_id: &str) -> Result<Vec<MapEntry>, String> {
    let saves = saves_dir(instance_id)?;
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&saves) else {
        return Ok(out);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let level_dat = path.join("level.dat");
        if !level_dat.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let (size_bytes, file_count, modified) = dir_stats(&path);
        let info = read_level_info(&level_dat).unwrap_or_default();
        out.push(MapEntry {
            name,
            size_bytes,
            file_count,
            modified,
            mc_version: info.mc_version,
            game_mode: info.game_mode,
            hardcore: info.hardcore,
            last_played: info.last_played,
        });
    }
    out.sort_by(|a, b| {
        let ta = a.last_played.or(a.modified).unwrap_or(0);
        let tb = b.last_played.or(b.modified).unwrap_or(0);
        tb.cmp(&ta)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

/// 列出实例 `saves/` 下的所有地图。
#[tauri::command]
pub async fn list_instance_maps(instance_id: String) -> Result<Vec<MapEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || list_maps_sync(&instance_id))
        .await
        .map_err(|e| format!("读取地图列表失败：{e}"))?
}

/// 把世界压缩包解压到 `saves/`。
///
/// `remove_source` 为 true 时用于内容下载的临时压缩包；用户主动导入时传 false，
/// 保留原始压缩包。会自动识别“根目录直接是 level.dat”和“顶层套了一个世界文件夹”
/// 两种结构；压缩包里必须包含 `level.dat`。
pub(crate) fn install_world_archive(
    archive: &Path,
    run_dir: &Path,
    remove_source: bool,
) -> Result<PathBuf, String> {
    let file = fs::File::open(archive).map_err(|e| format!("打开地图压缩包失败：{e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("解析地图压缩包失败：{e}"))?;
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|s| s.ok().map(|name| name.to_string()))
        .collect();
    if names.is_empty() {
        return Err("地图压缩包是空的".into());
    }

    // 只有一个顶层目录且根目录没有散文件时，把它当作真正的存档目录。
    let mut tops: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut has_root_file = false;
    for name in &names {
        match name.split_once('/') {
            Some((top, rest)) => {
                if !top.is_empty() {
                    tops.insert(top);
                }
                if rest.is_empty() {
                    continue;
                }
            }
            None => has_root_file = true,
        }
    }
    let fallback = archive
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "world".into());
    let strip_top = if tops.len() == 1 && !has_root_file {
        tops.into_iter().next().map(str::to_string)
    } else {
        None
    };
    let has_level_dat = names.iter().any(|name| {
        let rest = name.trim_end_matches('/');
        match strip_top.as_deref() {
            Some(top) => rest == format!("{top}/level.dat"),
            None => rest == "level.dat",
        }
    });
    if !has_level_dat {
        return Err("压缩包里没有找到 level.dat，不是有效的 Minecraft 地图存档".into());
    }

    let folder = strip_top.clone().unwrap_or(fallback);
    let saves = run_dir.join("saves");
    fs::create_dir_all(&saves).map_err(|e| format!("创建 saves 目录失败：{e}"))?;
    let dest = unique_world_dest(&saves, &folder);

    let mut extract = || -> Result<(), String> {
        fs::create_dir_all(&dest).map_err(|e| format!("创建存档目录失败：{e}"))?;
        for i in 0..zip.len() {
            let mut entry = zip
                .by_index(i)
                .map_err(|e| format!("读取压缩包条目失败：{e}"))?;
            let Some(mut rel) = entry.enclosed_name() else {
                return Err("压缩包包含非法路径".into());
            };
            if let Some(top) = strip_top.as_deref() {
                match rel.strip_prefix(top) {
                    Ok(stripped) => {
                        if stripped.as_os_str().is_empty() {
                            continue;
                        }
                        rel = stripped.to_path_buf();
                    }
                    Err(_) => return Err("压缩包目录结构异常".into()),
                }
            }
            let out = dest.join(rel);
            if entry.is_dir() {
                fs::create_dir_all(&out).map_err(|e| format!("创建目录失败：{e}"))?;
                continue;
            }
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
            }
            let mut target =
                fs::File::create(&out).map_err(|e| format!("写入存档文件失败：{e}"))?;
            std::io::copy(&mut entry, &mut target).map_err(|e| format!("解压存档文件失败：{e}"))?;
        }
        Ok(())
    };
    if let Err(e) = extract() {
        let _ = fs::remove_dir_all(&dest);
        return Err(e);
    }
    if remove_source {
        let _ = fs::remove_file(archive);
    }
    Ok(dest)
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("创建存档目录失败：{e}"))?;
    let entries = fs::read_dir(src).map_err(|e| format!("读取世界文件夹失败：{e}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let out = dest.join(&name);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_dir_recursive(&path, &out)?;
        } else if meta.is_file() {
            fs::copy(&path, &out).map_err(|e| format!("复制存档文件失败：{e}"))?;
        }
    }
    Ok(())
}

/// 找到用户选中文件夹里真正的世界目录：自身含 level.dat，或只有一个子目录含 level.dat。
fn locate_world_folder(src: &Path) -> Option<PathBuf> {
    if src.join("level.dat").is_file() {
        return Some(src.to_path_buf());
    }
    let mut found: Option<PathBuf> = None;
    let entries = fs::read_dir(src).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.join("level.dat").is_file() {
            if found.is_some() {
                return None;
            }
            found = Some(path);
        }
    }
    found
}

fn import_maps_sync(instance_id: &str, paths: Vec<String>) -> Vec<ContentImportResult> {
    let run_dir = match instance_run_dir(instance_id) {
        Ok(dir) => dir,
        Err(err) => {
            return paths
                .into_iter()
                .map(|path| ContentImportResult {
                    name: file_label(&path),
                    path,
                    ok: false,
                    message: err.clone(),
                })
                .collect();
        }
    };
    let saves = run_dir.join("saves");
    if let Err(err) = fs::create_dir_all(&saves) {
        let msg = format!("创建 saves 目录失败：{err}");
        return paths
            .into_iter()
            .map(|path| ContentImportResult {
                name: file_label(&path),
                path,
                ok: false,
                message: msg.clone(),
            })
            .collect();
    }

    let mut out = Vec::with_capacity(paths.len());
    for raw in paths {
        let src = PathBuf::from(&raw);
        let label = file_label(&raw);
        let result = (|| -> Result<String, String> {
            let meta = fs::metadata(&src).map_err(|e| format!("读取来源失败：{e}"))?;
            if meta.is_dir() {
                let world = locate_world_folder(&src)
                    .ok_or_else(|| "文件夹里没有 level.dat，不是有效的 Minecraft 世界存档".to_string())?;
                let folder = world
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "world".into());
                let dest = unique_world_dest(&saves, &folder);
                if let Err(err) = copy_dir_recursive(&world, &dest) {
                    let _ = fs::remove_dir_all(&dest);
                    return Err(err);
                }
                return Ok(dest.to_string_lossy().into_owned());
            }
            let ext = src
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if ext != "zip" && ext != "mcworld" {
                return Err("只支持 .zip / .mcworld 地图压缩包或世界文件夹".into());
            }
            let dest = install_world_archive(&src, &run_dir, false)?;
            Ok(dest.to_string_lossy().into_owned())
        })();
        match result {
            Ok(dest) => out.push(ContentImportResult {
                name: label,
                path: dest,
                ok: true,
                message: "已导入地图".into(),
            }),
            Err(message) => out.push(ContentImportResult {
                name: label,
                path: raw,
                ok: false,
                message,
            }),
        }
    }
    out
}

fn file_label(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string())
}

/// 导入地图：支持 `.zip` / `.mcworld` 压缩包和世界文件夹，可一次传入多个。
#[tauri::command]
pub async fn import_instance_maps(
    instance_id: String,
    paths: Vec<String>,
) -> Vec<ContentImportResult> {
    tauri::async_runtime::spawn_blocking(move || import_maps_sync(&instance_id, paths))
        .await
        .unwrap_or_else(|e| {
            vec![ContentImportResult {
                name: "导入地图".into(),
                path: String::new(),
                ok: false,
                message: format!("导入地图失败：{e}"),
            }]
        })
}

fn zip_world_dir(
    zip: &mut zip::ZipWriter<fs::File>,
    root: &Path,
    dir: &Path,
    prefix: &str,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取地图目录失败：{e}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|_| "地图路径异常".to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        let zip_name = format!("{prefix}/{rel}");
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        if meta.is_dir() {
            zip.add_directory(format!("{zip_name}/"), opts)
                .map_err(|e| format!("写入地图目录失败：{e}"))?;
            zip_world_dir(zip, root, &path, prefix)?;
        } else if meta.is_file() {
            zip.start_file(zip_name, opts)
                .map_err(|e| format!("写入地图文件失败：{e}"))?;
            let mut file = fs::File::open(&path).map_err(|e| format!("读取地图文件失败：{e}"))?;
            std::io::copy(&mut file, zip).map_err(|e| format!("写入地图文件失败：{e}"))?;
        }
    }
    Ok(())
}

fn export_map_sync(instance_id: &str, name: &str, dest: &str) -> Result<String, String> {
    let safe = validate_map_name(name)?;
    let saves = saves_dir(instance_id)?;
    let src = saves.join(&safe);
    if !src.is_dir() || !src.join("level.dat").is_file() {
        return Err("找不到该地图存档".into());
    }
    let dest_trimmed = dest.trim();
    if dest_trimmed.is_empty() {
        return Err("导出路径不能为空".into());
    }
    let mut dest_path = PathBuf::from(dest_trimmed);
    if dest_path.extension().is_none() {
        dest_path.set_extension("zip");
    }
    if dest_path.is_dir() {
        return Err("导出路径是一个文件夹，请填写 .zip 文件路径".into());
    }
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("创建导出目录失败：{e}"))?;
    }
    if let (Ok(canon_src), Some(parent)) = (fs::canonicalize(&src), dest_path.parent())
        && let Ok(canon_parent) = fs::canonicalize(parent)
        && canon_parent.starts_with(&canon_src)
    {
        return Err("不能把地图导出到它自己的文件夹里".into());
    }

    let tmp = dest_path.with_file_name(format!(
        "{}.part",
        dest_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "world.zip".into())
    ));
    let file = fs::File::create(&tmp).map_err(|e| format!("创建导出文件失败：{e}"))?;
    let mut zip = zip::ZipWriter::new(file);
    let write_result = (|| -> Result<(), String> {
        let folder = safe_file_name(&safe, "world");
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.add_directory(format!("{folder}/"), opts)
            .map_err(|e| format!("写入导出文件失败：{e}"))?;
        zip_world_dir(&mut zip, &src, &src, &folder)?;
        zip.finish()
            .map_err(|e| format!("完成导出文件失败：{e}"))?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if dest_path.exists() {
        fs::remove_file(&dest_path).map_err(|e| format!("覆盖导出文件失败：{e}"))?;
    }
    fs::rename(&tmp, &dest_path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存导出文件失败：{e}")
    })?;
    Ok(dest_path.to_string_lossy().into_owned())
}

/// 把指定地图打包成 zip 导出到用户选择的位置。
#[tauri::command]
pub async fn export_instance_map(
    instance_id: String,
    name: String,
    dest: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || export_map_sync(&instance_id, &name, &dest))
        .await
        .map_err(|e| format!("导出地图失败：{e}"))?
}

fn rename_map_sync(instance_id: &str, old_name: &str, new_name: &str) -> Result<String, String> {
    let old_safe = validate_map_name(old_name)?;
    let new_safe = validate_map_name(new_name)?;
    if old_safe == new_safe {
        return Ok(new_safe);
    }
    let saves = saves_dir(instance_id)?;
    let src = saves.join(&old_safe);
    if !src.is_dir() || !src.join("level.dat").is_file() {
        return Err("找不到该地图存档".into());
    }
    let dest = saves.join(&new_safe);
    if dest.exists() {
        return Err("已存在同名地图，请换一个名称".into());
    }
    fs::rename(&src, &dest).map_err(|e| format!("重命名地图失败：{e}"))?;
    Ok(new_safe)
}

/// 重命名地图文件夹（不会覆盖已有同名地图）。
#[tauri::command]
pub async fn rename_instance_map(
    instance_id: String,
    old_name: String,
    new_name: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || rename_map_sync(&instance_id, &old_name, &new_name))
        .await
        .map_err(|e| format!("重命名地图失败：{e}"))?
}

/// 删除地图（委托内容管理，只允许删除 `saves/` 下的单个目录）。
#[tauri::command]
pub fn delete_instance_map(instance_id: String, name: String) -> Result<(), String> {
    crate::content::delete_instance_content(instance_id, "world".into(), name)
}

/// 在系统文件管理器中打开实例的 `saves/` 地图目录。
#[tauri::command]
pub fn open_instance_maps_dir(instance_id: String) -> Result<(), String> {
    crate::content::open_instance_content_dir(instance_id, "world".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn nbt_string(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u16).to_be_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    fn sample_level_nbt() -> Vec<u8> {
        let mut b = Vec::new();
        b.push(10); // root compound
        nbt_string(&mut b, "");
        // 一个无关的根字段，确保跳过逻辑正确
        b.push(8);
        nbt_string(&mut b, "Ignored");
        nbt_string(&mut b, "x");
        // Data compound
        b.push(10);
        nbt_string(&mut b, "Data");
        // LevelName
        b.push(8);
        nbt_string(&mut b, "LevelName");
        nbt_string(&mut b, "我的世界");
        // GameType = 1 (creative)
        b.push(3);
        nbt_string(&mut b, "GameType");
        b.extend_from_slice(&1i32.to_be_bytes());
        // Hardcore = 1
        b.push(1);
        nbt_string(&mut b, "Hardcore");
        b.push(1);
        // LastPlayed = 1700000000_000 ms
        b.push(4);
        nbt_string(&mut b, "LastPlayed");
        b.extend_from_slice(&1_700_000_000_000i64.to_be_bytes());
        // Version compound { Id: 1, Name: "1.20.1" }
        b.push(10);
        nbt_string(&mut b, "Version");
        b.push(3);
        nbt_string(&mut b, "Id");
        b.extend_from_slice(&1i32.to_be_bytes());
        b.push(8);
        nbt_string(&mut b, "Name");
        nbt_string(&mut b, "1.20.1");
        b.push(0); // end Version
        b.push(0); // end Data
        b.push(0); // end root
        b
    }

    #[test]
    fn parses_level_dat_fields() {
        let info = parse_level_nbt(&sample_level_nbt()).expect("NBT 应能解析");
        assert_eq!(info.mc_version.as_deref(), Some("1.20.1"));
        assert_eq!(info.game_mode.as_deref(), Some("creative"));
        assert!(info.hardcore);
        assert_eq!(info.last_played, Some(1_700_000_000));
    }

    #[test]
    fn rejects_garbage_and_truncated_nbt() {
        assert!(parse_level_nbt(b"not nbt").is_none());
        let mut n = sample_level_nbt();
        n.truncate(n.len() / 2);
        assert!(parse_level_nbt(&n).is_none());
    }

    #[test]
    fn validates_map_names() {
        assert!(validate_map_name("我的地图 1").is_ok());
        assert!(validate_map_name("../evil").is_err());
        assert!(validate_map_name("a/b").is_err());
        assert!(validate_map_name("").is_err());
        assert!(validate_map_name("...").is_err());
    }

    #[test]
    fn world_archive_import_keeps_source_and_avoids_double_folder() {
        let root = std::env::temp_dir().join(format!("mc-map-import-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let run = root.join("instance");
        fs::create_dir_all(&run).unwrap();
        let zip_path = root.join("My World.zip");
        let file = fs::File::create(&zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        writer.add_directory("My World/", opts).unwrap();
        writer.start_file("My World/level.dat", opts).unwrap();
        writer.write_all(b"level").unwrap();
        writer.start_file("My World/region/r.0.0.mca", opts).unwrap();
        writer.write_all(b"region").unwrap();
        writer.finish().unwrap();

        let dest = install_world_archive(&zip_path, &run, false).expect("地图应解压成功");
        assert_eq!(dest, run.join("saves").join("My World"));
        assert!(zip_path.exists(), "用户导入时应保留原始压缩包");
        assert_eq!(fs::read(dest.join("level.dat")).unwrap(), b"level");
        assert!(dest.join("region/r.0.0.mca").is_file());

        // 再次导入应自动追加后缀而不是覆盖
        let dest2 = install_world_archive(&zip_path, &run, false).expect("重复导入应成功");
        assert_eq!(dest2, run.join("saves").join("My World (2)"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn world_archive_without_level_dat_is_rejected() {
        let root = std::env::temp_dir().join(format!("mc-map-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let run = root.join("instance");
        fs::create_dir_all(&run).unwrap();
        let zip_path = root.join("bad.zip");
        let file = fs::File::create(&zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("readme.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"hello").unwrap();
        writer.finish().unwrap();
        let err = install_world_archive(&zip_path, &run, false).unwrap_err();
        assert!(err.contains("level.dat"));
        assert!(zip_path.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn folder_import_locates_world_and_copies() {
        let root = std::env::temp_dir().join(format!("mc-map-round-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let instance_id = format!("map-test-{}", std::process::id());
        // 使用临时目录构造一个“实例 run_dir”：直接测试底层函数需要 load_instance；
        // 这里改为直接验证目录复制、导出、重命名用到的独立逻辑。
        let saves = root.join("saves");
        fs::create_dir_all(&saves).unwrap();
        let incoming = root.join("incoming").join("Cool Map");
        fs::create_dir_all(incoming.join("region")).unwrap();
        fs::write(incoming.join("level.dat"), b"level").unwrap();
        fs::write(incoming.join("region/r.0.0.mca"), b"region").unwrap();

        let located = locate_world_folder(incoming.parent().unwrap())
            .expect("应自动定位到唯一世界子目录");
        assert_eq!(located, incoming);
        let dest = unique_world_dest(&saves, "Cool Map");
        copy_dir_recursive(&located, &dest).unwrap();
        assert!(dest.join("level.dat").is_file());
        assert!(dest.join("region/r.0.0.mca").is_file());

        let _ = instance_id;
        let _ = fs::remove_dir_all(&root);
    }
}