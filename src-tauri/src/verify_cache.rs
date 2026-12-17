//! 已校验文件的 SHA-1 结果缓存。
//!
//! 启动器每次启动前都要确认依赖库与资源文件完整；没有缓存时，只能把上 GB
//! 的文件逐个重新读一遍算 SHA-1（1.20.1 的依赖库 + 资源对象约 1.4GB、近万个
//! 文件，机械盘或双核机器上要十几到几十秒，而且这段时间都发生在拉起 Java 之前）。
//!
//! 这里按「路径 + 文件大小 + 修改时间」记住已经校验过的 SHA-1：
//! - 文件没被动过：只做一次 stat 就能命中，不再读文件；
//! - 文件大小或修改时间变了（被替换、被编辑）：重新读取并校验；
//! - 下载落盘的新文件本身刚校验过，直接记入缓存。
//!
//! 与下载校验共用同一套结果，因此只在文件真的变化时才会重新算哈希。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 缓存文件格式版本；不匹配时丢弃重建。
const CACHE_VERSION: u32 = 1;
/// 新增记录达到该数量就落盘一次，避免每次校验都写文件。
const FLUSH_EVERY: usize = 256;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Entry {
    size: u64,
    mtime: u64,
    sha1: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CacheFile {
    version: u32,
    entries: HashMap<String, Entry>,
}

struct Cache {
    path: PathBuf,
    entries: HashMap<String, Entry>,
    /// 自上次落盘以来新增/更新的记录数。
    pending: usize,
}

impl Cache {
    fn load(path: PathBuf) -> Self {
        let entries = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<CacheFile>(&text).ok())
            .filter(|file| file.version == CACHE_VERSION)
            .map(|file| file.entries)
            .unwrap_or_default();
        Self {
            path,
            entries,
            pending: 0,
        }
    }

    fn matches(&self, key: &str, size: u64, mtime: u64, expected_sha1: &str) -> bool {
        self.entries.get(key).is_some_and(|entry| {
            entry.size == size
                && entry.mtime == mtime
                && entry.sha1.eq_ignore_ascii_case(expected_sha1)
        })
    }

    fn insert(&mut self, key: String, size: u64, mtime: u64, sha1: &str) {
        let sha1 = sha1.to_ascii_lowercase();
        let changed = self.entries.get(&key).is_none_or(|old| {
            old.size != size || old.mtime != mtime || old.sha1 != sha1
        });
        if !changed {
            return;
        }
        self.entries.insert(key, Entry { size, mtime, sha1 });
        self.pending += 1;
        if self.pending >= FLUSH_EVERY {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.pending == 0 {
            return;
        }
        self.pending = 0;
        let file = CacheFile {
            version: CACHE_VERSION,
            entries: self.entries.clone(),
        };
        let Ok(text) = serde_json::to_string(&file) else {
            return;
        };
        let tmp = self.path.with_extension("json.tmp");
        if fs::write(&tmp, text).is_err() {
            return;
        }
        #[cfg(windows)]
        let _ = fs::remove_file(&self.path);
        let _ = fs::rename(&tmp, &self.path);
    }
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn cache_file() -> PathBuf {
    crate::paths::cache_dir().join("sha1-cache.json")
}

fn with_cache<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(Cache::load(cache_file()));
    }
    f(guard.as_mut().expect("缓存已初始化"))
}

/// 文件大小与修改时间（纳秒），用来判断文件是否还是校验时的那个文件。
fn meta_measured(meta: &fs::Metadata) -> Option<(u64, u64)> {
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos()
        .min(u64::MAX as u128) as u64;
    Some((meta.len(), mtime))
}

fn key_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 缓存里是否有「这个文件（大小、修改时间一致）已校验过、且结果等于期望 SHA-1」的记录。
pub fn matches_expected(path: &Path, meta: &fs::Metadata, expected_sha1: &str) -> bool {
    let Some((size, mtime)) = meta_measured(meta) else {
        return false;
    };
    let key = key_of(path);
    with_cache(|cache| cache.matches(&key, size, mtime, expected_sha1))
}

/// 记录一次通过校验的 SHA-1。
pub fn remember(path: &Path, meta: &fs::Metadata, sha1: &str) {
    let Some((size, mtime)) = meta_measured(meta) else {
        return;
    };
    let key = key_of(path);
    with_cache(|cache| cache.insert(key, size, mtime, sha1));
}

/// 下载刚落盘、已经校验过的文件：按落盘后的 stat 记入缓存。
pub fn remember_written(path: &Path, sha1: &str) {
    if sha1.is_empty() {
        return;
    }
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.is_file() {
        remember(path, &meta, sha1);
    }
}

/// 把待写记录落盘（启动供给结束等时机调用一次）。
pub fn flush() {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(cache) = guard.as_mut() {
        cache.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mcw-vcache-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cache_hits_only_while_file_is_unchanged() {
        let dir = temp_dir("hit");
        let file = dir.join("a.bin");
        let cache_path = dir.join("cache.json");
        fs::write(&file, b"hello world").unwrap();

        let meta = fs::metadata(&file).unwrap();
        let sha1 = crate::download::file_sha1(&file).unwrap();
        let mut cache = Cache::load(cache_path.clone());
        assert!(!cache.matches("a.bin", meta.len(), meta_measured(&meta).unwrap().1, &sha1));
        cache.insert("a.bin".into(), meta.len(), meta_measured(&meta).unwrap().1, &sha1);
        assert!(cache.matches("a.bin", meta.len(), meta_measured(&meta).unwrap().1, &sha1));
        // 期望的哈希不同（例如同名文件换成另一个版本）不能命中。
        assert!(!cache.matches("a.bin", meta.len(), meta_measured(&meta).unwrap().1, "deadbeef"));
        cache.flush();
        assert!(cache_path.exists());

        // 重新加载后仍然命中。
        let reloaded = Cache::load(cache_path.clone());
        assert!(reloaded.matches("a.bin", meta.len(), meta_measured(&meta).unwrap().1, &sha1));

        // 改动文件（大小变化）后再加载就不能命中。
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&file, b"hello world, changed").unwrap();
        let meta2 = fs::metadata(&file).unwrap();
        let reloaded2 = Cache::load(cache_path);
        assert!(!reloaded2.matches("a.bin", meta2.len(), meta_measured(&meta2).unwrap().1, &sha1));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_misses_when_mtime_changes_with_same_size() {
        let dir = temp_dir("mtime");
        let file = dir.join("b.bin");
        fs::write(&file, b"AAAA").unwrap();
        let cache_path = dir.join("cache.json");
        let meta1 = fs::metadata(&file).unwrap();
        let m1 = meta_measured(&meta1).unwrap();
        let mut cache = Cache::load(cache_path.clone());
        cache.insert("b.bin".into(), m1.0, m1.1, &"a".repeat(40));
        cache.flush();

        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&file, b"BBBB").unwrap();
        let meta2 = fs::metadata(&file).unwrap();
        let m2 = meta_measured(&meta2).unwrap();
        let cache2 = Cache::load(cache_path);
        assert!(!cache2.matches("b.bin", m2.0, m2.1, &"a".repeat(40)));
        let _ = fs::remove_dir_all(&dir);
    }
}