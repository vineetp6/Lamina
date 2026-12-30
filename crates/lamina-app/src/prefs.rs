//! Persisted user preferences kept in the app data directory (Requirements 8.8, 8.9).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

/// The active Workspace. Every Workspace edits the same document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum Workspace {
    #[default]
    Vector,
    Pixel,
    Layout,
    UiPrototype,
    InspectPrepress,
}

impl Workspace {
    fn as_str(self) -> &'static str {
        match self {
            Workspace::Vector => "Vector",
            Workspace::Pixel => "Pixel",
            Workspace::Layout => "Layout",
            Workspace::UiPrototype => "UiPrototype",
            Workspace::InspectPrepress => "InspectPrepress",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [Self::Vector, Self::Pixel, Self::Layout, Self::UiPrototype, Self::InspectPrepress]
            .into_iter()
            .find(|w| w.as_str() == s)
    }
}

/// Name of the preferences file inside the app data directory.
pub const PREFS_FILE: &str = "prefs.txt";

/// Default scratch cache quota in megabytes.
pub const DEFAULT_SCRATCH_QUOTA_MB: u64 = 2048;

/// Scratch cache settings (Requirement 9.4). An empty path means the system temp folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ScratchPrefs {
    pub path: String,
    pub quota_mb: u32,
}

impl Default for ScratchPrefs {
    fn default() -> Self {
        Self { path: String::new(), quota_mb: DEFAULT_SCRATCH_QUOTA_MB as u32 }
    }
}

fn read_value(dir: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(PREFS_FILE)).ok()?;
    let prefix = format!("{key}=");
    text.lines().find_map(|l| l.strip_prefix(prefix.as_str()).map(|v| v.trim().to_owned()))
}

/// Sets one key, keeping every other line of the file.
fn write_value(dir: &Path, key: &str, value: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let prefix = format!("{key}=");
    let old = std::fs::read_to_string(dir.join(PREFS_FILE)).unwrap_or_default();
    let mut out: String = old
        .lines()
        .filter(|l| !l.starts_with(prefix.as_str()))
        .map(|l| format!("{l}\n"))
        .collect();
    out.push_str(&format!("{key}={value}\n"));
    std::fs::write(dir.join(PREFS_FILE), out)
}

/// Reads the saved Workspace. A missing or unreadable file gives the default.
pub fn load_workspace(dir: &Path) -> Workspace {
    read_value(dir, "workspace").and_then(|v| Workspace::parse(&v)).unwrap_or_default()
}

/// Writes the Workspace to `dir`, creating it if needed.
pub fn save_workspace(dir: &Path, w: Workspace) -> std::io::Result<()> {
    write_value(dir, "workspace", w.as_str())
}

/// Reads the scratch cache path and quota. Missing or invalid values give the defaults.
pub fn load_scratch(dir: &Path) -> ScratchPrefs {
    let d = ScratchPrefs::default();
    ScratchPrefs {
        path: read_value(dir, "scratch_path").unwrap_or(d.path),
        quota_mb: read_value(dir, "scratch_quota_mb")
            .and_then(|v| v.parse().ok())
            .filter(|q| *q > 0)
            .unwrap_or(d.quota_mb),
    }
}

/// Writes the scratch cache path and quota. Paths containing a line break are rejected.
pub fn save_scratch(dir: &Path, s: &ScratchPrefs) -> std::io::Result<()> {
    if s.path.contains(['\n', '\r']) || s.quota_mb == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid scratch settings"));
    }
    write_value(dir, "scratch_path", s.path.trim())?;
    write_value(dir, "scratch_quota_mb", &s.quota_mb.to_string())
}
/// Directory used when the app data directory is unknown.
pub fn fallback_dir() -> PathBuf {
    std::env::temp_dir().join("lamina-prefs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_round_trips_and_defaults() {
        let dir = std::env::temp_dir().join(format!("lamina-prefs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load_workspace(&dir), Workspace::Vector);
        for w in [Workspace::Pixel, Workspace::Layout, Workspace::UiPrototype, Workspace::InspectPrepress] {
            save_workspace(&dir, w).unwrap();
            assert_eq!(load_workspace(&dir), w);
        }
        std::fs::write(dir.join(PREFS_FILE), "workspace=Bogus\n").unwrap();
        assert_eq!(load_workspace(&dir), Workspace::Vector);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scratch_prefs_round_trip_and_keep_workspace() {
        let dir = std::env::temp_dir().join(format!("lamina-prefs-scratch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load_scratch(&dir), ScratchPrefs::default());
        save_workspace(&dir, Workspace::Pixel).unwrap();
        let s = ScratchPrefs { path: "D:/cache".into(), quota_mb: 512 };
        save_scratch(&dir, &s).unwrap();
        assert_eq!(load_scratch(&dir), s);
        assert_eq!(load_workspace(&dir), Workspace::Pixel);
        assert!(save_scratch(&dir, &ScratchPrefs { path: "a\nb".into(), quota_mb: 1 }).is_err());
        assert!(save_scratch(&dir, &ScratchPrefs { path: String::new(), quota_mb: 0 }).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
