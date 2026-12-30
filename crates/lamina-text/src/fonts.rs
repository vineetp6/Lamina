//! Font discovery: the [`FontProvider`] trait, an in-memory provider, a system font scan and a
//! bundled fallback font (Req 36.7).
//!
//! The bundled fallback is Noto Sans (variable `wght` and `wdth`), subset to Latin, under the
//! SIL Open Font License 1.1 (`fonts/OFL.txt`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

static BUNDLED_TTF: &[u8] = include_bytes!("../fonts/NotoSans-Subset.ttf");
/// Family name of the bundled fallback font.
pub const FALLBACK_FAMILY: &str = "Noto Sans";

static NEXT_FACE_ID: AtomicU64 = AtomicU64::new(1);

/// One font face with its file data.
pub struct FontFace {
    pub id: u64,
    pub family: String,
    pub weight: u16,
    pub italic: bool,
    pub index: u32,
    data: Arc<Vec<u8>>,
}

impl std::fmt::Debug for FontFace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontFace").field("id", &self.id).field("family", &self.family).finish()
    }
}

impl FontFace {
    /// Builds a face from font file bytes. Returns `None` when the data is not a usable font.
    pub fn from_data(data: Vec<u8>, index: u32) -> Option<Arc<FontFace>> {
        let (family, weight, italic) = {
            let face = rustybuzz::Face::from_slice(&data, index)?;
            let name = face
                .names()
                .into_iter()
                .filter(|n| n.name_id == 16 || n.name_id == 1)
                .filter_map(|n| n.to_string().map(|s| (n.name_id, s)))
                .min_by_key(|(id, _)| if *id == 16 { 0 } else { 1 })
                .map(|(_, s)| s)?;
            (name, face.weight().to_number(), face.is_italic())
        };
        Some(Arc::new(FontFace {
            id: NEXT_FACE_ID.fetch_add(1, Ordering::Relaxed),
            family,
            weight,
            italic,
            index,
            data: Arc::new(data),
        }))
    }

    /// The raw font file.
    pub fn data(&self) -> &Arc<Vec<u8>> {
        &self.data
    }

    /// Parses the face for shaping and outline access.
    pub fn parse(&self) -> Option<rustybuzz::Face<'_>> {
        rustybuzz::Face::from_slice(&self.data, self.index)
    }

    /// Whether the font maps `c` to a real glyph.
    pub fn has_glyph(&self, c: char) -> bool {
        self.parse().is_some_and(|f| f.glyph_index(c).is_some())
    }
}

/// A source of font faces.
pub trait FontProvider: Send + Sync {
    /// Finds the face of `family` closest to `weight` and `italic`. Family match ignores case.
    fn find(&self, family: &str, weight: u16, italic: bool) -> Option<Arc<FontFace>>;
    /// A face that has a glyph for `c`, used when the chosen font lacks it.
    fn fallback_for(&self, _c: char) -> Option<Arc<FontFace>> {
        None
    }
}

fn pick<'a>(faces: impl Iterator<Item = &'a Arc<FontFace>>, family: &str, weight: u16, italic: bool) -> Option<Arc<FontFace>> {
    faces
        .filter(|f| f.family.eq_ignore_ascii_case(family))
        .min_by_key(|f| {
            let w = (i32::from(f.weight) - i32::from(weight)).unsigned_abs();
            (f.italic != italic, w)
        })
        .cloned()
}

/// Faces registered from memory or from a directory.
#[derive(Default)]
pub struct MemoryFonts {
    faces: RwLock<Vec<Arc<FontFace>>>,
}

impl MemoryFonts {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a font file and returns its face, or `None` when it cannot be parsed.
    pub fn add_data(&self, data: Vec<u8>) -> Option<Arc<FontFace>> {
        let face = FontFace::from_data(data, 0)?;
        self.faces.write().ok()?.push(face.clone());
        Some(face)
    }

    /// Registers every `.ttf`, `.otf` and `.ttc` file directly inside `dir`. Returns how many
    /// faces were added.
    pub fn scan_dir(&self, dir: &Path) -> usize {
        let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
        let mut n = 0;
        for e in rd.flatten() {
            let p = e.path();
            let ext = p.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase);
            if matches!(ext.as_deref(), Some("ttf" | "otf")) {
                if let Ok(bytes) = std::fs::read(&p) {
                    if self.add_data(bytes).is_some() {
                        n += 1;
                    }
                }
            }
        }
        n
    }

    pub fn len(&self) -> usize {
        self.faces.read().map(|f| f.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl FontProvider for MemoryFonts {
    fn find(&self, family: &str, weight: u16, italic: bool) -> Option<Arc<FontFace>> {
        pick(self.faces.read().ok()?.iter(), family, weight, italic)
    }

    fn fallback_for(&self, c: char) -> Option<Arc<FontFace>> {
        self.faces.read().ok()?.iter().find(|f| f.has_glyph(c)).cloned()
    }
}

/// Installed system fonts, scanned with `fontdb`. Face data loads on first use.
pub struct SystemFonts {
    db: fontdb::Database,
    loaded: Mutex<HashMap<fontdb::ID, Option<Arc<FontFace>>>>,
}

impl SystemFonts {
    /// Scans the operating system's font directories.
    pub fn scan() -> Self {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Self { db, loaded: Mutex::new(HashMap::new()) }
    }

    /// Number of faces found by the scan.
    pub fn len(&self) -> usize {
        self.db.len()
    }

    pub fn is_empty(&self) -> bool {
        self.db.is_empty()
    }

    fn load(&self, id: fontdb::ID) -> Option<Arc<FontFace>> {
        let mut cache = self.loaded.lock().ok()?;
        cache
            .entry(id)
            .or_insert_with(|| self.db.with_face_data(id, |data, index| FontFace::from_data(data.to_vec(), index)).flatten())
            .clone()
    }
}

impl FontProvider for SystemFonts {
    fn find(&self, family: &str, weight: u16, italic: bool) -> Option<Arc<FontFace>> {
        let best = self
            .db
            .faces()
            .filter(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(family)))
            .min_by_key(|f| {
                let is_italic = f.style != fontdb::Style::Normal;
                (is_italic != italic, (i32::from(f.weight.0) - i32::from(weight)).unsigned_abs())
            })?;
        let id = best.id;
        self.load(id)
    }

    fn fallback_for(&self, c: char) -> Option<Arc<FontFace>> {
        let ids: Vec<_> = self.db.faces().map(|f| f.id).collect();
        ids.into_iter().find_map(|id| {
            let face = self.load(id)?;
            face.has_glyph(c).then_some(face)
        })
    }
}

/// Result of resolving a style's font.
#[derive(Clone, Debug)]
pub struct ResolvedFont {
    pub face: Arc<FontFace>,
    /// The requested family was not found and the fallback was substituted (Preflight flag).
    pub substituted: bool,
}

/// Providers plus the bundled fallback.
pub struct FontStore {
    providers: RwLock<Vec<Arc<dyn FontProvider>>>,
    fallback: Arc<FontFace>,
}

impl Default for FontStore {
    fn default() -> Self {
        Self::new()
    }
}

impl FontStore {
    /// A store with only the bundled fallback font.
    pub fn new() -> Self {
        let fallback = FontFace::from_data(BUNDLED_TTF.to_vec(), 0).expect("bundled font parses");
        Self { providers: RwLock::new(Vec::new()), fallback }
    }

    /// Adds a provider. Providers are searched in the order added.
    pub fn add_provider(&self, p: Arc<dyn FontProvider>) {
        if let Ok(mut v) = self.providers.write() {
            v.push(p);
        }
    }

    /// The bundled fallback face.
    pub fn fallback(&self) -> &Arc<FontFace> {
        &self.fallback
    }

    /// Finds the face for `family`. Unknown families resolve to the fallback with
    /// `substituted` set.
    pub fn resolve(&self, family: &str, weight: u16, italic: bool) -> ResolvedFont {
        if let Ok(v) = self.providers.read() {
            for p in v.iter() {
                if let Some(face) = p.find(family, weight, italic) {
                    return ResolvedFont { face, substituted: false };
                }
            }
        }
        let substituted = !family.eq_ignore_ascii_case(FALLBACK_FAMILY);
        ResolvedFont { face: self.fallback.clone(), substituted }
    }

    /// A face other than `not` with a glyph for `c`, searching providers then the fallback.
    pub fn fallback_for(&self, c: char, not: &FontFace) -> Option<Arc<FontFace>> {
        if let Ok(v) = self.providers.read() {
            for p in v.iter() {
                if let Some(f) = p.fallback_for(c).filter(|f| f.id != not.id) {
                    return Some(f);
                }
            }
        }
        (self.fallback.id != not.id && self.fallback.has_glyph(c)).then(|| self.fallback.clone())
    }
}

/// The process-wide store used by commands and the renderer. The app registers providers here.
pub fn global_fonts() -> &'static FontStore {
    static STORE: OnceLock<FontStore> = OnceLock::new();
    STORE.get_or_init(FontStore::new)
}
