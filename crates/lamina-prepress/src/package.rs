//! Package: the `.lamina` file, linked files and used fonts in a folder or zip, plus a report
//! (Req 40.6). Fonts whose OS/2 `fsType` forbids embedding are not copied and are listed in the
//! report.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use lamina_scene::{ContentRef, DocumentModel, NodeKind};
use lamina_text::FontStore;

#[derive(Debug)]
pub enum PackageError {
    Io(std::io::Error),
    Zip(zip::result::ZipError),
    /// The caller asked to stop. Files written so far were removed.
    Cancelled,
}

impl std::fmt::Display for PackageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackageError::Cancelled => write!(f, "packaging was cancelled"),
            PackageError::Io(e) => write!(f, "package I/O error: {e}"),
            PackageError::Zip(e) => write!(f, "package zip error: {e}"),
        }
    }
}

impl std::error::Error for PackageError {}

impl From<std::io::Error> for PackageError {
    fn from(e: std::io::Error) -> Self {
        PackageError::Io(e)
    }
}

impl From<zip::result::ZipError> for PackageError {
    fn from(e: zip::result::ZipError) -> Self {
        PackageError::Zip(e)
    }
}

/// A font left out of the package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontSkip {
    pub family: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageReport {
    pub linked_copied: Vec<String>,
    pub linked_missing: Vec<String>,
    pub fonts_included: Vec<String>,
    /// Fonts whose licence forbids embedding.
    pub fonts_skipped: Vec<FontSkip>,
    /// Families used in the document that are not installed.
    pub fonts_missing: Vec<String>,
    /// Extra files added by the caller, such as design token files, as archive paths.
    pub extras_included: Vec<String>,
}

impl PackageReport {
    /// Plain-text form written to `report.txt` inside the package.
    pub fn to_text(&self) -> String {
        let mut s = String::from("Lamina package report\n\n");
        let mut section = |title: &str, items: Vec<String>| {
            s.push_str(&format!("{title} ({})\n", items.len()));
            for i in items {
                s.push_str(&format!("  - {i}\n"));
            }
            s.push('\n');
        };
        section("Linked files copied", self.linked_copied.clone());
        section("Linked files missing", self.linked_missing.clone());
        section("Fonts included", self.fonts_included.clone());
        section(
            "Fonts skipped (licence forbids embedding)",
            self.fonts_skipped.iter().map(|f| format!("{}: {}", f.family, f.reason)).collect(),
        );
        section("Fonts not installed", self.fonts_missing.clone());
        section("Token and other files", self.extras_included.clone());
        s
    }
}

enum Source {
    File(PathBuf),
    Bytes(Vec<u8>),
}

struct Plan {
    entries: Vec<(String, Source)>,
    report: PackageReport,
}

/// Whether the font's OS/2 `fsType` has the restricted-licence bit (no embedding allowed).
pub fn embedding_forbidden(data: &[u8], index: u32) -> bool {
    ttf_parser::Face::parse(data, index)
        .ok()
        .and_then(|f| f.permissions())
        .is_some_and(|p| p == ttf_parser::Permissions::Restricted)
}

fn unique_name(used: &mut BTreeSet<String>, folder: &str, file: &str) -> String {
    let mut name = format!("{folder}/{file}");
    let mut n = 1;
    while !used.insert(name.clone()) {
        n += 1;
        name = format!("{folder}/{n}-{file}");
    }
    name
}

/// Sanitises each segment of a relative folder path and drops empty and `..` segments.
fn sanitize_path(p: &str) -> String {
    let parts: Vec<String> = p.split('/').filter(|s| !s.is_empty() && *s != "." && *s != "..").map(sanitize).collect();
    if parts.is_empty() { "extras".to_string() } else { parts.join("/") }
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect()
}

/// Extra files for a package: archive path (for example `tokens/colors.tokens.json`) and bytes.
pub type Extras<'a> = &'a [(String, Vec<u8>)];

fn plan(doc: &DocumentModel, lamina_file: &Path, fonts: &FontStore, extras: Extras<'_>) -> Plan {
    let base = lamina_file.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut used = BTreeSet::new();
    let mut entries = Vec::new();
    let mut report = PackageReport::default();

    let name = lamina_file.file_name().map_or_else(|| "document.lamina".to_string(), |n| n.to_string_lossy().into_owned());
    used.insert(name.clone());
    entries.push((name, Source::File(lamina_file.to_path_buf())));

    let mut links: Vec<String> = Vec::new();
    for n in doc.graph.iter() {
        if let NodeKind::SmartContainer { content: ContentRef::Linked(p), .. } = &n.kind {
            links.push(p.clone());
        }
    }
    links.extend(doc.assets.assets.iter().filter_map(|a| a.link_path.clone()));
    let mut seen = BTreeSet::new();
    for l in links {
        if !seen.insert(l.clone()) {
            continue;
        }
        let p = Path::new(&l);
        let full = if p.is_relative() { base.join(p) } else { p.to_path_buf() };
        if full.is_file() {
            let file = full.file_name().map_or_else(|| "file".to_string(), |n| n.to_string_lossy().into_owned());
            entries.push((unique_name(&mut used, "links", &file), Source::File(full)));
            report.linked_copied.push(l);
        } else {
            report.linked_missing.push(l);
        }
    }

    let mut families: BTreeSet<String> = BTreeSet::new();
    for n in doc.graph.iter() {
        if let Some(t) = &n.text {
            families.insert(t.base.family.clone());
            families.extend(t.runs.iter().filter_map(|r| r.patch.family.clone()));
        }
    }
    let mut seen_faces = BTreeSet::new();
    for fam in families {
        let r = fonts.resolve(&fam, 400, false);
        if r.substituted {
            report.fonts_missing.push(fam);
            continue;
        }
        if !seen_faces.insert(r.face.id) {
            continue;
        }
        let data = r.face.data();
        if embedding_forbidden(data, r.face.index) {
            report.fonts_skipped.push(FontSkip { family: fam, reason: "OS/2 fsType restricted licence".into() });
            continue;
        }
        let ext = if data.starts_with(b"OTTO") { "otf" } else { "ttf" };
        let file = format!("{}.{ext}", sanitize(&fam));
        entries.push((unique_name(&mut used, "fonts", &file), Source::Bytes(data.to_vec())));
        report.fonts_included.push(fam);
    }

    for (path, bytes) in extras {
        let (folder, file) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
        let file = sanitize(file);
        let name = if folder.is_empty() { unique_name(&mut used, "extras", &file) } else { unique_name(&mut used, &sanitize_path(folder), &file) };
        report.extras_included.push(name.clone());
        entries.push((name, Source::Bytes(bytes.clone())));
    }

    entries.push(("report.txt".into(), Source::Bytes(report.to_text().into_bytes())));
    Plan { entries, report }
}

/// Callback for long loops: receives the progress (0..1) and returns `false` to stop.
pub type Checkpoint<'a> = &'a dyn Fn(f64) -> bool;

/// Writes the package into the folder `dest` (created if needed).
pub fn package_to_folder(
    doc: &DocumentModel,
    lamina_file: &Path,
    fonts: &FontStore,
    dest: &Path,
) -> Result<PackageReport, PackageError> {
    package_to_folder_with(doc, lamina_file, fonts, dest, &|_| true)
}

/// Like [`package_to_folder`], and asks `checkpoint` before each file. When it returns
/// `false` the files and folders this call created are removed and the result is
/// [`PackageError::Cancelled`]. Files that already existed and were overwritten stay.
pub fn package_to_folder_with(
    doc: &DocumentModel,
    lamina_file: &Path,
    fonts: &FontStore,
    dest: &Path,
    checkpoint: Checkpoint<'_>,
) -> Result<PackageReport, PackageError> {
    package_to_folder_with_extras(doc, lamina_file, fonts, dest, &[], checkpoint)
}

/// Like [`package_to_folder_with`], and also writes `extras` (for example token files).
pub fn package_to_folder_with_extras(
    doc: &DocumentModel,
    lamina_file: &Path,
    fonts: &FontStore,
    dest: &Path,
    extras: Extras<'_>,
    checkpoint: Checkpoint<'_>,
) -> Result<PackageReport, PackageError> {
    if !checkpoint(0.0) {
        return Err(PackageError::Cancelled);
    }
    let plan = plan(doc, lamina_file, fonts, extras);
    let mut made_files: Vec<PathBuf> = Vec::new();
    let mut made_dirs: Vec<PathBuf> = Vec::new();
    let total = plan.entries.len().max(1) as f64;
    let result = (|| {
        for (i, (name, src)) in plan.entries.iter().enumerate() {
            if !checkpoint(0.1 + 0.9 * i as f64 / total) {
                return Err(PackageError::Cancelled);
            }
            let target = dest.join(name);
            if let Some(parent) = target.parent() {
                let mut missing: Vec<PathBuf> = parent.ancestors().take_while(|a| !a.exists()).map(Path::to_path_buf).collect();
                fs::create_dir_all(parent)?;
                made_dirs.append(&mut missing);
            }
            let existed = target.exists();
            match src {
                Source::File(p) => {
                    fs::copy(p, &target)?;
                }
                Source::Bytes(b) => fs::write(&target, b)?,
            }
            if !existed {
                made_files.push(target);
            }
        }
        Ok(())
    })();
    if result.is_err() {
        for f in &made_files {
            let _ = fs::remove_file(f);
        }
        // Deepest first; a folder that still holds other files stays.
        made_dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for d in &made_dirs {
            let _ = fs::remove_dir(d);
        }
    }
    result?;
    Ok(plan.report)
}

/// Writes the package as a zip archive at `zip_path`.
pub fn package_to_zip(
    doc: &DocumentModel,
    lamina_file: &Path,
    fonts: &FontStore,
    zip_path: &Path,
) -> Result<PackageReport, PackageError> {
    package_to_zip_with(doc, lamina_file, fonts, zip_path, &|_| true)
}

/// Like [`package_to_zip`], and asks `checkpoint` before each entry. The archive is written to
/// a temporary file next to `zip_path` and renamed over it when complete, so a cancelled or
/// failed run leaves no archive and keeps an existing one.
pub fn package_to_zip_with(
    doc: &DocumentModel,
    lamina_file: &Path,
    fonts: &FontStore,
    zip_path: &Path,
    checkpoint: Checkpoint<'_>,
) -> Result<PackageReport, PackageError> {
    package_to_zip_with_extras(doc, lamina_file, fonts, zip_path, &[], checkpoint)
}

/// Like [`package_to_zip_with`], and also adds `extras` (for example token files) to the archive.
pub fn package_to_zip_with_extras(
    doc: &DocumentModel,
    lamina_file: &Path,
    fonts: &FontStore,
    zip_path: &Path,
    extras: Extras<'_>,
    checkpoint: Checkpoint<'_>,
) -> Result<PackageReport, PackageError> {
    if !checkpoint(0.0) {
        return Err(PackageError::Cancelled);
    }
    let plan = plan(doc, lamina_file, fonts, extras);
    let mut part = zip_path.as_os_str().to_owned();
    part.push(format!(".{}.part", std::process::id()));
    let part = PathBuf::from(part);
    let total = plan.entries.len().max(1) as f64;
    let result = (|| {
        let mut zw = zip::ZipWriter::new(fs::File::create(&part)?);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (i, (name, src)) in plan.entries.iter().enumerate() {
            if !checkpoint(0.1 + 0.9 * i as f64 / total) {
                return Err(PackageError::Cancelled);
            }
            zw.start_file(name.as_str(), opts)?;
            match src {
                Source::File(p) => zw.write_all(&fs::read(p)?)?,
                Source::Bytes(b) => zw.write_all(b)?,
            }
        }
        zw.finish()?;
        fs::rename(&part, zip_path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result?;
    Ok(plan.report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{AutoSize, ColumnSpec, Node, TextContent, TextMode, TextStyle};
    use lamina_text::MemoryFonts;
    use std::sync::Arc;

    /// Returns a copy of the font with the OS/2 `fsType` field set to `fs_type`.
    fn with_fs_type(mut data: Vec<u8>, fs_type: u16) -> Vec<u8> {
        let num = u16::from_be_bytes([data[4], data[5]]) as usize;
        for i in 0..num {
            let rec = 12 + i * 16;
            if &data[rec..rec + 4] == b"OS/2" {
                let off = u32::from_be_bytes(data[rec + 8..rec + 12].try_into().unwrap()) as usize;
                data[off + 8..off + 10].copy_from_slice(&fs_type.to_be_bytes());
                return data;
            }
        }
        panic!("no OS/2 table");
    }

    fn doc_with_text(family: &str) -> DocumentModel {
        let mut doc = DocumentModel::new();
        let root = doc.graph.root();
        let ab = doc.graph.insert(root, 0, Node::artboard("ab", Size::new(100.0, 100.0))).unwrap();
        let mut n = Node::new(
            "t",
            NodeKind::TextFrame { story: lamina_scene::StoryId(0), column: ColumnSpec::default(), auto_size: AutoSize::Fixed, thread_next: None },
        );
        let mut t = TextContent::new("x", TextMode::Point);
        t.base = TextStyle { family: family.into(), ..Default::default() };
        n.text = Some(t);
        doc.graph.insert(ab, 0, n).unwrap();
        let sc = Node::new(
            "photo",
            NodeKind::SmartContainer { content: ContentRef::Linked("img.png".into()), filters: vec![], warp: None },
        );
        doc.graph.insert(ab, 1, sc).unwrap();
        let sc = Node::new(
            "gone",
            NodeKind::SmartContainer { content: ContentRef::Linked("gone.png".into()), filters: vec![], warp: None },
        );
        doc.graph.insert(ab, 2, sc).unwrap();
        doc
    }

    fn setup(tag: &str, fs_type: u16) -> (PathBuf, FontStore, DocumentModel) {
        let dir = std::env::temp_dir().join(format!("lamina-prepress-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("doc.lamina"), b"lamina").unwrap();
        fs::write(dir.join("img.png"), b"png").unwrap();
        let store = FontStore::new();
        let mem = Arc::new(MemoryFonts::new());
        mem.add_data(with_fs_type(store.fallback().data().to_vec(), fs_type)).unwrap();
        store.add_provider(mem);
        (dir, store, doc_with_text("Noto Sans"))
    }

    #[test]
    fn folder_package_copies_links_and_fonts() {
        let (dir, store, doc) = setup("ok", 0);
        let out = dir.join("out");
        let r = package_to_folder(&doc, &dir.join("doc.lamina"), &store, &out).unwrap();
        assert_eq!(r.linked_copied, vec!["img.png"]);
        assert_eq!(r.linked_missing, vec!["gone.png"]);
        assert_eq!(r.fonts_included, vec!["Noto Sans"]);
        assert!(out.join("doc.lamina").is_file() && out.join("links/img.png").is_file());
        assert!(out.join("fonts/Noto_Sans.ttf").is_file());
        assert!(fs::read_to_string(out.join("report.txt")).unwrap().contains("gone.png"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restricted_font_is_skipped_and_reported_in_zip() {
        let (dir, store, doc) = setup("zip", 2);
        let z = dir.join("pkg.zip");
        let r = package_to_zip(&doc, &dir.join("doc.lamina"), &store, &z).unwrap();
        assert!(r.fonts_included.is_empty());
        assert_eq!(r.fonts_skipped.len(), 1);
        assert_eq!(r.fonts_skipped[0].family, "Noto Sans");
        let mut ar = zip::ZipArchive::new(fs::File::open(&z).unwrap()).unwrap();
        let names: Vec<String> = ar.file_names().map(str::to_string).collect();
        assert!(names.contains(&"doc.lamina".to_string()) && names.contains(&"links/img.png".to_string()));
        assert!(!names.iter().any(|n| n.starts_with("fonts/")));
        let mut report = String::new();
        std::io::Read::read_to_string(&mut ar.by_name("report.txt").unwrap(), &mut report).unwrap();
        assert!(report.contains("Noto Sans: OS/2 fsType restricted licence"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancelled_folder_and_zip_packages_leave_nothing_behind() {
        let (dir, store, doc) = setup("cancel", 0);
        let out = dir.join("out");
        let calls = std::cell::Cell::new(0);
        // Allow the first files, then stop.
        let stop_late = |_: f64| {
            calls.set(calls.get() + 1);
            calls.get() < 4
        };
        let err = package_to_folder_with(&doc, &dir.join("doc.lamina"), &store, &out, &stop_late).unwrap_err();
        assert!(matches!(err, PackageError::Cancelled));
        assert!(!out.exists(), "created folder and files are removed");
        let z = dir.join("pkg.zip");
        let err = package_to_zip_with(&doc, &dir.join("doc.lamina"), &store, &z, &|f| f < 0.2).unwrap_err();
        assert!(matches!(err, PackageError::Cancelled));
        assert!(!z.exists());
        assert!(fs::read_dir(&dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".part")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extras_are_written_to_folder_and_zip_and_reported() {
        let (dir, store, doc) = setup("extras", 0);
        let extras = vec![
            ("tokens/brand.tokens.json".to_string(), b"{}".to_vec()),
            ("tokens/brand.tokens.json".to_string(), b"{\"b\":1}".to_vec()),
            ("../evil/x.txt".to_string(), b"x".to_vec()),
        ];
        let out = dir.join("out");
        let r = package_to_folder_with_extras(&doc, &dir.join("doc.lamina"), &store, &out, &extras, &|_| true).unwrap();
        assert_eq!(r.extras_included, ["tokens/brand.tokens.json", "tokens/2-brand.tokens.json", "evil/x.txt"]);
        assert_eq!(fs::read(out.join("tokens/2-brand.tokens.json")).unwrap(), b"{\"b\":1}");
        assert!(!dir.join("evil").exists());
        let z = dir.join("pkg.zip");
        package_to_zip_with_extras(&doc, &dir.join("doc.lamina"), &store, &z, &extras, &|_| true).unwrap();
        let ar = zip::ZipArchive::new(fs::File::open(&z).unwrap()).unwrap();
        assert!(ar.file_names().any(|n| n == "tokens/brand.tokens.json"));
        let _ = fs::remove_dir_all(&dir);
    }}
