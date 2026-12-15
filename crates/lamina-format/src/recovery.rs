//! Autosave recovery files (`<name>.lamina.recovery`) and their detection on launch.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lamina_doc::Document;

use crate::{remove_with_sidecars, save, Result};

/// Interval between autosaves while a document has unsaved changes (requirement: 60 s or less).
pub const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);

/// Recovery file that belongs to the document file at `path`.
pub fn recovery_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".recovery");
    PathBuf::from(name)
}

/// Writes the recovery file for `path` atomically. Does not touch `path` itself.
pub fn write_recovery(doc: &Document, path: &Path) -> Result<PathBuf> {
    let rec = recovery_path(path);
    save(doc, &rec)?;
    Ok(rec)
}

/// Deletes the recovery file for `path`, if any. Call after a successful save or an explicit discard.
pub fn discard_recovery(path: &Path) {
    remove_with_sidecars(&recovery_path(path));
}

/// Returns the recovery file for `path` when it should be offered on launch: it exists and is
/// newer than `path`, or `path` no longer exists.
pub fn find_recovery(path: &Path) -> Option<PathBuf> {
    let rec = recovery_path(path);
    let rec_time = fs::metadata(&rec).ok()?.modified().ok()?;
    match fs::metadata(path).and_then(|m| m.modified()) {
        Ok(doc_time) => (rec_time > doc_time).then_some(rec),
        Err(_) => Some(rec),
    }
}

/// Timer state for autosaving. The caller invokes [`Autosave::tick`] periodically (for example
/// once a second) and the writer only acts when the interval has elapsed and the document is dirty.
#[derive(Debug)]
pub struct Autosave {
    interval: Duration,
    last: Instant,
}

impl Autosave {
    pub fn new(now: Instant) -> Self {
        Self::with_interval(now, AUTOSAVE_INTERVAL)
    }

    pub fn with_interval(now: Instant, interval: Duration) -> Self {
        Autosave { interval, last: now }
    }

    /// Writes a recovery file when `dirty` and the interval has elapsed since the last attempt.
    /// Returns `Ok(true)` if a file was written. A clean document resets the timer.
    pub fn tick(&mut self, now: Instant, dirty: bool, doc: &Document, path: &Path) -> Result<bool> {
        if !dirty {
            self.last = now;
            return Ok(false);
        }
        if now.saturating_duration_since(self.last) < self.interval {
            return Ok(false);
        }
        self.last = now;
        write_recovery(doc, path)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_file(tag: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("lamina-recovery-{}-{tag}-{n}.lamina", std::process::id()))
    }

    #[test]
    fn autosave_writes_only_when_dirty_and_due() {
        let path = temp_file("tick");
        let mut doc = Document::new();
        doc.meta.name = "Recovered".into();
        let t0 = Instant::now();
        let mut a = Autosave::new(t0);
        assert!(!a.tick(t0 + Duration::from_secs(31), false, &doc, &path).unwrap());
        assert!(!a.tick(t0 + Duration::from_secs(40), true, &doc, &path).unwrap());
        assert!(a.tick(t0 + Duration::from_secs(62), true, &doc, &path).unwrap());
        assert!(!a.tick(t0 + Duration::from_secs(63), true, &doc, &path).unwrap());
        assert_eq!(open(&recovery_path(&path)).unwrap().meta.name, "Recovered");
        discard_recovery(&path);
        assert!(!recovery_path(&path).exists());
    }

    #[test]
    fn recovery_is_offered_only_when_newer_than_parent() {
        let path = temp_file("find");
        assert!(find_recovery(&path).is_none());
        save(&Document::new(), &path).unwrap();
        write_recovery(&Document::new(), &path).unwrap();
        // Make the parent clearly newer than the recovery file.
        let rec = recovery_path(&path);
        let old = std::time::SystemTime::now() - Duration::from_secs(100);
        fs::File::options().write(true).open(&rec).unwrap().set_modified(old).unwrap();
        assert!(find_recovery(&path).is_none());
        // Make the recovery file newer.
        fs::File::options().write(true).open(&rec).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(100)).unwrap();
        assert_eq!(find_recovery(&path), Some(rec.clone()));
        // Parent missing: still offered.
        fs::remove_file(&path).unwrap();
        assert_eq!(find_recovery(&path), Some(rec));
        discard_recovery(&path);
    }
}
