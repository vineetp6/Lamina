//! Disk scratch cache with a path and a quota (Requirements 9.4 to 9.6).

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug)]
pub enum ScratchError {
    /// The configured path could not be created or written. The cache fell back to the
    /// system temporary folder; the UI should show this to the user.
    Unwritable { path: PathBuf, reason: String },
    /// Keys are file names; only `[A-Za-z0-9._-]` is allowed.
    InvalidKey(String),
    Io(std::io::Error),
}

impl fmt::Display for ScratchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unwritable { path, reason } => {
                write!(f, "scratch path {} is not writable ({reason}); using the temporary folder", path.display())
            }
            Self::InvalidKey(k) => write!(f, "invalid scratch key {k:?}"),
            Self::Io(e) => write!(f, "scratch I/O error: {e}"),
        }
    }
}

impl std::error::Error for ScratchError {}

impl From<std::io::Error> for ScratchError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

struct Item {
    key: String,
    size: u64,
    seq: u64,
}

/// A directory of cached blobs. Entries are evicted oldest-written first when the quota would
/// be exceeded.
pub struct ScratchCache {
    dir: PathBuf,
    quota: u64,
    used: u64,
    next_seq: u64,
    items: Vec<Item>,
}

fn probe_writable(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let probe = dir.join(".lamina-probe");
    fs::write(&probe, b"x").map_err(|e| e.to_string())?;
    let _ = fs::remove_file(probe);
    Ok(())
}

fn valid_key(k: &str) -> bool {
    !k.is_empty()
        && !k.starts_with('.')
        && k.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl ScratchCache {
    /// Opens the cache at `path` with `quota_mb` megabytes. If the path is unwritable, uses
    /// `<system temp>/lamina-scratch` and returns the error to report to the user.
    pub fn open(path: &Path, quota_mb: u64) -> (Self, Option<ScratchError>) {
        Self::open_bytes(path, quota_mb.saturating_mul(1024 * 1024))
    }

    /// Like [`ScratchCache::open`] with the quota in bytes.
    pub fn open_bytes(path: &Path, quota: u64) -> (Self, Option<ScratchError>) {
        let (dir, err) = match probe_writable(path) {
            Ok(()) => (path.to_path_buf(), None),
            Err(reason) => (
                std::env::temp_dir().join("lamina-scratch"),
                Some(ScratchError::Unwritable { path: path.to_path_buf(), reason }),
            ),
        };
        let _ = fs::create_dir_all(&dir);
        let mut cache = Self { dir, quota, used: 0, next_seq: 0, items: Vec::new() };
        cache.scan();
        (cache, err)
    }

    /// Indexes existing files, oldest modification time first.
    fn scan(&mut self) {
        let mut found: Vec<(SystemTime, String, u64)> = Vec::new();
        if let Ok(rd) = fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let Ok(md) = e.metadata() else { continue };
                let name = e.file_name().to_string_lossy().into_owned();
                if md.is_file() && valid_key(&name) {
                    found.push((md.modified().unwrap_or(SystemTime::UNIX_EPOCH), name, md.len()));
                }
            }
        }
        found.sort();
        for (_, key, size) in found {
            self.push(key, size);
        }
    }

    fn push(&mut self, key: String, size: u64) {
        self.items.push(Item { key, size, seq: self.next_seq });
        self.next_seq += 1;
        self.used += size;
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn quota(&self) -> u64 {
        self.quota
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    pub fn keys_oldest_first(&self) -> Vec<String> {
        let mut v: Vec<&Item> = self.items.iter().collect();
        v.sort_by_key(|i| i.seq);
        v.into_iter().map(|i| i.key.clone()).collect()
    }

    /// Evicts oldest entries until `used <= limit`. Returns evicted keys.
    fn evict_to(&mut self, limit: u64) -> Vec<String> {
        let mut out = Vec::new();
        while self.used > limit && !self.items.is_empty() {
            let idx = (0..self.items.len()).min_by_key(|&i| self.items[i].seq).unwrap_or(0);
            let it = self.items.remove(idx);
            let _ = fs::remove_file(self.dir.join(&it.key));
            self.used -= it.size;
            out.push(it.key);
        }
        out
    }

    /// Changes the quota and evicts oldest entries if now over it.
    pub fn set_quota(&mut self, quota: u64) -> Vec<String> {
        self.quota = quota;
        self.evict_to(quota)
    }

    /// Writes an entry, evicting the oldest entries first so the total stays within the quota.
    /// A blob larger than the whole quota is not stored. Returns the evicted keys.
    pub fn put(&mut self, key: &str, data: &[u8]) -> Result<Vec<String>, ScratchError> {
        if !valid_key(key) {
            return Err(ScratchError::InvalidKey(key.to_string()));
        }
        let mut evicted = Vec::new();
        if let Some(i) = self.items.iter().position(|i| i.key == key) {
            let it = self.items.remove(i);
            self.used -= it.size;
        }
        let size = data.len() as u64;
        if size > self.quota {
            let _ = fs::remove_file(self.dir.join(key));
            return Ok(evicted);
        }
        evicted.extend(self.evict_to(self.quota - size));
        fs::write(self.dir.join(key), data)?;
        self.push(key.to_string(), size);
        Ok(evicted)
    }

    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        if !valid_key(key) || !self.items.iter().any(|i| i.key == key) {
            return None;
        }
        fs::read(self.dir.join(key)).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("lamina-raster-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn evicts_oldest_before_writing_over_quota() {
        let dir = tmp("quota");
        let (mut c, err) = ScratchCache::open_bytes(&dir, 100);
        assert!(err.is_none());
        c.put("a", &[0; 40]).unwrap();
        c.put("b", &[0; 40]).unwrap();
        let ev = c.put("c", &[0; 40]).unwrap();
        assert_eq!(ev, vec!["a".to_string()]);
        assert!(c.used() <= c.quota());
        assert!(c.get("a").is_none());
        assert_eq!(c.get("c").unwrap().len(), 40);
        assert_eq!(c.keys_oldest_first(), vec!["b", "c"]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_blob_is_skipped_and_bad_key_rejected() {
        let dir = tmp("big");
        let (mut c, _) = ScratchCache::open_bytes(&dir, 10);
        assert!(c.put("x", &[0; 50]).unwrap().is_empty());
        assert!(c.get("x").is_none());
        assert!(matches!(c.put("../x", &[1]), Err(ScratchError::InvalidKey(_))));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unwritable_path_reports_error_and_falls_back_to_temp() {
        let dir = tmp("file");
        fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("blocker");
        fs::write(&blocker, b"f").unwrap();
        // A path beneath a regular file cannot be created.
        let (mut c, err) = ScratchCache::open_bytes(&blocker.join("sub"), 1000);
        assert!(matches!(err, Some(ScratchError::Unwritable { .. })));
        assert!(c.dir().starts_with(std::env::temp_dir()));
        c.put("fallback-test", &[1, 2, 3]).unwrap();
        assert_eq!(c.get("fallback-test"), Some(vec![1, 2, 3]));
        let _ = fs::remove_file(c.dir().join("fallback-test"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_indexes_existing_files() {
        let dir = tmp("reopen");
        {
            let (mut c, _) = ScratchCache::open_bytes(&dir, 100);
            c.put("a", &[0; 30]).unwrap();
        }
        let (c, _) = ScratchCache::open_bytes(&dir, 100);
        assert_eq!(c.used(), 30);
        let _ = fs::remove_dir_all(dir);
    }
}
