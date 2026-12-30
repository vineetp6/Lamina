//! Native file dialogs behind the [`FileDialog`] trait (Requirement 4.1 to 4.3).
//!
//! [`AppCore`] never opens a dialog itself. The Tauri commands ask a `FileDialog` for a path
//! and then hand the answer (`None` when the user cancels) to the core, so the flows are tested
//! with [`MockDialog`] and the default [`NoDialog`] keeps the app usable without a dialog plugin.

use std::path::{Path, PathBuf};

/// Which kind of file a dialog is for. Decides the filter and the extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Document,
    Svg,
}

impl FileKind {
    pub fn extension(self) -> &'static str {
        match self {
            FileKind::Document => "lamina",
            FileKind::Svg => "svg",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FileKind::Document => "Lamina document",
            FileKind::Svg => "SVG image",
        }
    }
}

/// Asks the user for a file path. `None` means the user cancelled.
pub trait FileDialog {
    fn open(&self) -> Option<PathBuf>;
    fn save(&self, default: &Path, kind: FileKind) -> Option<PathBuf>;
}

/// Dialog that always cancels. Used where no dialog backend is available.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoDialog;

impl FileDialog for NoDialog {
    fn open(&self) -> Option<PathBuf> {
        None
    }
    fn save(&self, _default: &Path, _kind: FileKind) -> Option<PathBuf> {
        None
    }
}

/// Operating system dialogs through `tauri-plugin-dialog`. Blocks the calling thread, so call it
/// from an async command and never while the core lock is held.
pub struct TauriDialog<R: tauri::Runtime = tauri::Wry>(pub tauri::AppHandle<R>);

impl<R: tauri::Runtime> FileDialog for TauriDialog<R> {
    fn open(&self) -> Option<PathBuf> {
        use tauri_plugin_dialog::DialogExt as _;
        let k = FileKind::Document;
        let picked = self.0.dialog().file().add_filter(k.label(), &[k.extension()]).blocking_pick_file()?;
        picked.into_path().ok()
    }

    fn save(&self, default: &Path, kind: FileKind) -> Option<PathBuf> {
        use tauri_plugin_dialog::DialogExt as _;
        let mut d = self.0.dialog().file().add_filter(kind.label(), &[kind.extension()]);
        if let Some(dir) = default.parent().filter(|p| !p.as_os_str().is_empty()) {
            d = d.set_directory(dir);
        }
        if let Some(name) = default.file_name().and_then(|n| n.to_str()) {
            d = d.set_file_name(name);
        }
        d.blocking_save_file()?.into_path().ok()
    }
}

/// Adds `kind`'s extension when the picked path has none that matches (case-insensitive).
pub fn with_extension(path: PathBuf, kind: FileKind) -> PathBuf {
    let matches = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(kind.extension()));
    if matches {
        path
    } else {
        let mut s = path.into_os_string();
        s.push(".");
        s.push(kind.extension());
        PathBuf::from(s)
    }
}

/// Suggested save path: the current file, else `<name>.<ext>`.
pub fn default_save_path(current: Option<&Path>, name: &str, kind: FileKind) -> PathBuf {
    match current {
        Some(p) => p.with_extension(kind.extension()),
        None => {
            let stem = if name.is_empty() { "Untitled" } else { name };
            PathBuf::from(format!("{stem}.{}", kind.extension()))
        }
    }
}

/// Test double that returns canned answers and records the defaults it was offered.
#[derive(Debug, Default)]
pub struct MockDialog {
    pub open_answer: Option<PathBuf>,
    pub save_answer: Option<PathBuf>,
    pub offered: std::cell::RefCell<Vec<(PathBuf, FileKind)>>,
}

impl FileDialog for MockDialog {
    fn open(&self) -> Option<PathBuf> {
        self.open_answer.clone()
    }
    fn save(&self, default: &Path, kind: FileKind) -> Option<PathBuf> {
        self.offered.borrow_mut().push((default.to_path_buf(), kind));
        self.save_answer.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::AppCore;
    use crate::dto::SvgOptionsDto;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lamina-dialog-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn extension_is_appended_only_when_missing() {
        assert_eq!(with_extension("a/b".into(), FileKind::Document), PathBuf::from("a/b.lamina"));
        assert_eq!(with_extension("a/b.LAMINA".into(), FileKind::Document), PathBuf::from("a/b.LAMINA"));
        assert_eq!(with_extension("a/b.v2".into(), FileKind::Svg), PathBuf::from("a/b.v2.svg"));
    }

    #[test]
    fn defaults_follow_the_document() {
        assert_eq!(default_save_path(None, "", FileKind::Svg), PathBuf::from("Untitled.svg"));
        assert_eq!(default_save_path(Some(Path::new("x/y.lamina")), "y", FileKind::Svg), PathBuf::from("x/y.svg"));
    }

    #[test]
    fn save_as_passes_the_picked_path_and_open_loads_it() {
        let dir = temp("roundtrip");
        let target = dir.join("doc.lamina");
        let dialog = MockDialog { save_answer: Some(target.clone()), open_answer: Some(target.clone()), ..Default::default() };
        let mut core = AppCore::new();

        let default = core.save_dialog_default(FileKind::Document);
        let picked = dialog.save(&default, FileKind::Document);
        let info = core.save_picked(picked).unwrap().expect("saved");
        assert_eq!(info.path.as_deref(), Some(target.to_string_lossy().as_ref()));
        assert!(target.exists());

        let info = core.open_picked(dialog.open()).unwrap().expect("opened");
        assert_eq!(info.path.as_deref(), Some(target.to_string_lossy().as_ref()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_leaves_the_document_unchanged() {
        let dialog = MockDialog::default();
        let mut core = AppCore::new();
        let layers = core.get_layers().unwrap();
        assert!(core.open_picked(dialog.open()).unwrap().is_none());
        assert!(core.save_picked(dialog.save(Path::new("x.lamina"), FileKind::Document)).unwrap().is_none());
        let opts = SvgOptionsDto { minify: false, precision: 2, pixel_snap: false, preserve_ids: false, outline_text: false };
        assert!(core.export_picked(None, None, &opts).unwrap().is_none());
        assert_eq!(core.get_layers().unwrap(), layers);
        assert!(core.current_path().is_none());
        assert!(!core.is_dirty());
        assert!(core.take_events().is_empty());
    }

    #[test]
    fn export_writes_the_picked_svg_path() {
        let dir = temp("export");
        let dialog = MockDialog { save_answer: Some(dir.join("out")), ..Default::default() };
        let mut core = AppCore::new();
        let default = core.save_dialog_default(FileKind::Svg);
        assert_eq!(default, PathBuf::from("Untitled.svg"));
        let opts = SvgOptionsDto { minify: false, precision: 2, pixel_snap: false, preserve_ids: false, outline_text: false };
        let out = core.export_picked(None, dialog.save(&default, FileKind::Svg), &opts).unwrap().expect("exported");
        assert!(out.ends_with("out.svg"));
        assert!(dir.join("out.svg").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_dialog_always_cancels() {
        assert!(NoDialog.open().is_none());
        assert!(NoDialog.save(Path::new("a.lamina"), FileKind::Document).is_none());
    }
}
