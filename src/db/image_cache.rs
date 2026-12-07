//! Downloaded images as files, already resized for the UI, kept under a size limit: when it is
//! exceeded the least recently used images go first. Files rather than a database so the space
//! on disk is exactly what is stored and freed space is returned right away.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

pub const DEFAULT_LIMIT: u64 = 300 * 1024 * 1024;
/// Eviction goes down to this share of the limit, so it doesn't run on every save.
const LOW_WATER_PERCENT: u64 = 90;
/// Reads refresh a file's age at most this often, to keep reads cheap.
const TOUCH_AFTER: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone)]
pub struct ImageCache {
    dir: PathBuf,
    limit: u64,
    /// Bytes on disk, counted on first use.
    total: Arc<Mutex<Option<u64>>>,
}

impl ImageCache {
    pub fn new(dir: &Path) -> Self {
        Self::with_limit(dir, DEFAULT_LIMIT)
    }

    pub fn with_limit(dir: &Path, limit: u64) -> Self {
        log::info!("[IMAGES] Cache in {}", dir.display());
        if let Err(err) = std::fs::create_dir_all(dir) {
            log::error!("[IMAGES] Could not create {}: {err}", dir.display());
        }
        ImageCache {
            dir: dir.to_path_buf(),
            limit,
            total: Default::default(),
        }
    }

    /// Where the image for `key` is (or would be) stored.
    pub fn path(&self, key: &str) -> PathBuf {
        self.file(key)
    }

    fn file(&self, key: &str) -> PathBuf {
        let hash = Sha256::digest(key.as_bytes());
        let name: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
        self.dir.join(name)
    }

    pub fn load_image(&self, key: &str) -> Option<Vec<u8>> {
        let path = self.file(key);
        let bytes = std::fs::read(&path).ok()?;
        let stale = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > TOUCH_AFTER);
        if stale {
            if let Ok(file) = std::fs::File::options().append(true).open(&path) {
                let _ = file.set_modified(SystemTime::now());
            }
        }
        Some(bytes)
    }

    pub fn save_image(&self, key: &str, bytes: &[u8]) {
        let path = self.file(key);
        let partial = path.with_extension("part");
        let previous = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if let Err(err) = std::fs::write(&partial, bytes).and_then(|()| std::fs::rename(&partial, &path)) {
            log::warn!("[IMAGES] Could not cache {key}: {err}");
            let _ = std::fs::remove_file(&partial);
            return;
        }
        let mut total = self.total.lock().unwrap();
        let used = total.get_or_insert_with(|| self.scan().iter().map(|f| f.1).sum());
        *used = (*used + bytes.len() as u64).saturating_sub(previous);
        if *used > self.limit {
            *used = self.evict();
        }
    }

    /// Cached files with their size and last use.
    fn scan(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|entry| {
                let meta = entry.metadata().ok()?;
                meta.is_file()
                    .then(|| (entry.path(), meta.len(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
            })
            .collect()
    }

    /// Removes the least recently used files until the cache is below the low-water mark, and
    /// returns the bytes left.
    fn evict(&self) -> u64 {
        let mut files = self.scan();
        let mut used: u64 = files.iter().map(|f| f.1).sum();
        let target = self.limit / 100 * LOW_WATER_PERCENT;
        files.sort_by_key(|f| f.2);
        let mut removed = 0;
        for (path, len, _) in files {
            if used <= target {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                used -= len;
                removed += 1;
            }
        }
        log::info!("[IMAGES] Freed space: removed {removed} images, {} MB left", used / (1024 * 1024));
        used
    }
}

/// Deletes the cache of versions before 0.5 (a database of full-size downloads) in the background.
pub fn remove_legacy(dir: PathBuf) {
    if dir.exists() {
        std::thread::spawn(move || match std::fs::remove_dir_all(&dir) {
            Ok(()) => log::info!("[IMAGES] Removed the old image cache {}", dir.display()),
            Err(err) => log::warn!("[IMAGES] Could not remove {}: {err}", dir.display()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xtream_images_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn stores_and_reads_back() {
        let cache = ImageCache::with_limit(&scratch("roundtrip"), 1024);
        assert!(cache.load_image("a").is_none());
        cache.save_image("a", b"hello");
        assert_eq!(cache.load_image("a").as_deref(), Some(&b"hello"[..]));
    }

    #[test]
    fn evicts_least_recently_used_first() {
        let dir = scratch("evict");
        let cache = ImageCache::with_limit(&dir, 1000);
        let old = SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
        for key in ["oldest", "middle"] {
            cache.save_image(key, &[0u8; 300]);
            let file = std::fs::File::options().append(true).open(cache.file(key)).unwrap();
            file.set_modified(if key == "oldest" { old } else { old + Duration::from_secs(60) }).unwrap();
        }
        // Reading "oldest" makes it recent again, so "middle" goes first.
        assert!(cache.load_image("oldest").is_some());
        cache.save_image("new", &[0u8; 300]);
        cache.save_image("newer", &[0u8; 300]);
        assert!(cache.load_image("middle").is_none());
        assert!(cache.load_image("oldest").is_some());
        assert!(cache.load_image("newer").is_some());
        let used: u64 = cache.scan().iter().map(|f| f.1).sum();
        assert!(used <= 900, "{used}");
    }
}
