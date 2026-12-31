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

/// Every format Save As and Export can write. The extension of the picked file decides which
/// one runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
pub enum SaveFormatDto {
    Lamina,
    Png,
    Jpeg,
    WebP,
    Avif,
    Svg,
    Pdf,
}

impl SaveFormatDto {
    /// Order of the filters in the dialog. The first one is the default.
    pub const ALL: [SaveFormatDto; 7] = [
        SaveFormatDto::Lamina,
        SaveFormatDto::Png,
        SaveFormatDto::Jpeg,
        SaveFormatDto::WebP,
        SaveFormatDto::Avif,
        SaveFormatDto::Svg,
        SaveFormatDto::Pdf,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SaveFormatDto::Lamina => "Lamina document",
            SaveFormatDto::Png => "PNG image",
            SaveFormatDto::Jpeg => "JPEG image",
            SaveFormatDto::WebP => "WebP image",
            SaveFormatDto::Avif => "AVIF image",
            SaveFormatDto::Svg => "SVG image",
            SaveFormatDto::Pdf => "PDF document",
        }
    }

    /// Extensions of the filter, lower case. The first is the one appended.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            SaveFormatDto::Lamina => &["lamina"],
            SaveFormatDto::Png => &["png"],
            SaveFormatDto::Jpeg => &["jpg", "jpeg"],
            SaveFormatDto::WebP => &["webp"],
            SaveFormatDto::Avif => &["avif"],
            SaveFormatDto::Svg => &["svg"],
            SaveFormatDto::Pdf => &["pdf"],
        }
    }

    /// True for the raster formats written by the slice exporter.
    pub fn is_image(self) -> bool {
        matches!(self, SaveFormatDto::Png | SaveFormatDto::Jpeg | SaveFormatDto::WebP | SaveFormatDto::Avif)
    }

    pub fn from_extension(ext: &str) -> Option<SaveFormatDto> {
        let ext = ext.trim_start_matches('.');
        SaveFormatDto::ALL.into_iter().find(|f| f.extensions().iter().any(|e| e.eq_ignore_ascii_case(ext)))
    }

    pub fn from_path(path: &Path) -> Option<SaveFormatDto> {
        path.extension().and_then(|e| e.to_str()).and_then(SaveFormatDto::from_extension)
    }
}

/// Formats offered by the dialog: all of them for Save As, without `.lamina` for Export.
pub fn save_formats(include_document: bool) -> Vec<SaveFormatDto> {
    SaveFormatDto::ALL.into_iter().filter(|f| include_document || *f != SaveFormatDto::Lamina).collect()
}

/// Picks the format of a path returned by the dialog. A path without a known extension gets the
/// extension of `fallback` (the first filter) appended.
pub fn resolve_save_path(path: PathBuf, fallback: SaveFormatDto) -> (PathBuf, SaveFormatDto) {
    match SaveFormatDto::from_path(&path) {
        Some(f) => (path, f),
        None => {
            let mut s = path.into_os_string();
            s.push(".");
            s.push(fallback.extensions()[0]);
            (PathBuf::from(s), fallback)
        }
    }
}

/// Asks the user for a file path. `None` means the user cancelled.
pub trait FileDialog {
    fn open(&self) -> Option<PathBuf>;
    fn save(&self, default: &Path, kind: FileKind) -> Option<PathBuf>;
    /// Save dialog with a filter for each of `formats`.
    fn save_any(&self, default: &Path, formats: &[SaveFormatDto]) -> Option<PathBuf>;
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
    fn save_any(&self, _default: &Path, _formats: &[SaveFormatDto]) -> Option<PathBuf> {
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

    fn save_any(&self, default: &Path, formats: &[SaveFormatDto]) -> Option<PathBuf> {
        use tauri_plugin_dialog::DialogExt as _;
        let mut d = self.0.dialog().file();
        for f in formats {
            d = d.add_filter(f.label(), f.extensions());
        }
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

/// A destination chosen in the Save As or Export dialog, with the format its extension selects.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct SavePickDto {
    pub path: String,
    pub format: SaveFormatDto,
}

/// Shows the Save As dialog (`include_document`) or the Export dialog and resolves the format
/// from the extension of the answer. `document_default` is the `.lamina` path to offer; Export
/// offers the same name as a PNG. `None` means cancelled.
pub fn pick_save_path(dialog: &dyn FileDialog, document_default: &Path, include_document: bool) -> Option<SavePickDto> {
    let formats = save_formats(include_document);
    let default = if include_document { document_default.to_path_buf() } else { document_default.with_extension("png") };
    let picked = dialog.save_any(&default, &formats)?;
    let (path, format) = resolve_save_path(picked, formats[0]);
    Some(SavePickDto { path: path.to_string_lossy().into_owned(), format })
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
    fn save_any(&self, default: &Path, _formats: &[SaveFormatDto]) -> Option<PathBuf> {
        self.offered.borrow_mut().push((default.to_path_buf(), FileKind::Document));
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
    fn extension_routes_to_the_format() {
        let f = |p: &str| SaveFormatDto::from_path(Path::new(p));
        assert_eq!(f("a.lamina"), Some(SaveFormatDto::Lamina));
        assert_eq!(f("a.PNG"), Some(SaveFormatDto::Png));
        assert_eq!(f("a.jpg"), Some(SaveFormatDto::Jpeg));
        assert_eq!(f("a.JPEG"), Some(SaveFormatDto::Jpeg));
        assert_eq!(f("a.webp"), Some(SaveFormatDto::WebP));
        assert_eq!(f("a.avif"), Some(SaveFormatDto::Avif));
        assert_eq!(f("a.svg"), Some(SaveFormatDto::Svg));
        assert_eq!(f("a.pdf"), Some(SaveFormatDto::Pdf));
        assert_eq!(f("a.txt"), None);
        assert_eq!(f("a"), None);
        assert!(SaveFormatDto::Avif.is_image() && !SaveFormatDto::Svg.is_image() && !SaveFormatDto::Pdf.is_image());
        // Unknown or missing extensions get the first filter's extension.
        let (p, fmt) = resolve_save_path("x/doc.v2".into(), SaveFormatDto::Lamina);
        assert_eq!((p, fmt), (PathBuf::from("x/doc.v2.lamina"), SaveFormatDto::Lamina));
        let (p, fmt) = resolve_save_path("x/pic.JPG".into(), SaveFormatDto::Lamina);
        assert_eq!((p, fmt), (PathBuf::from("x/pic.JPG"), SaveFormatDto::Jpeg));
    }

    #[test]
    fn save_as_lists_every_format_and_export_leaves_out_lamina() {
        assert_eq!(save_formats(true), SaveFormatDto::ALL.to_vec());
        assert!(!save_formats(false).contains(&SaveFormatDto::Lamina));
        let dialog = MockDialog { save_answer: Some(PathBuf::from("d/out.webp")), ..Default::default() };
        let pick = pick_save_path(&dialog, Path::new("Untitled.lamina"), true).unwrap();
        assert_eq!((pick.path.as_str(), pick.format), ("d/out.webp", SaveFormatDto::WebP));
        let dialog = MockDialog { save_answer: Some(PathBuf::from("d/out")), ..Default::default() };
        let pick = pick_save_path(&dialog, Path::new("Untitled.lamina"), false).unwrap();
        assert_eq!(pick.format, SaveFormatDto::Png);
        assert!(pick.path.ends_with("out.png"));
        assert_eq!(dialog.offered.borrow()[0].0, PathBuf::from("Untitled.png"));
        assert!(pick_save_path(&MockDialog::default(), Path::new("x.lamina"), true).is_none());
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
