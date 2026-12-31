//! Swatches and Recolor bridge (Req 21, 22): the swatch list, open swatch books (import and
//! export as JSON), applying a swatch to a node's fill or stroke, and Recolor with a harmony
//! wheel move and an optional contrast lock.
//!
//! The app holds a scene graph, not a `DocumentModel`, so the swatch list is session state in
//! [`SwatchState`] and is not written to the `.lamina` file. What is saved is the effect: node
//! colours and the swatch bindings on nodes. Edits to bound colours go through `Command`s, so
//! they undo. After Undo or Redo the list colours are re-read from the bound nodes.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_color::{
    builtin_books, contrast_ratio, harmony_hues, recolor_palette, relative_luminance, BookSwatch, ContrastPair,
    Harmony, HarmonyMove, Rgb, SwatchBook, SwatchKind,
};
use lamina_doc::color_edit::{bound_color, bound_node_count, collect_palette, BindSwatch, Recolor, SetSwatchColor};
use lamina_scene::{NodeId, Rgba, Swatch, SwatchId};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, NodeIdDto, RgbaDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

/// Longest swatch or book name accepted.
const MAX_NAME_CHARS: usize = 200;
/// Contrast lock considers pairs among the first colours of the palette only.
const LOCK_PALETTE_LIMIT: usize = 32;
/// The lock keeps pairs that start at or above this ratio (WCAG large-text AA).
const LOCK_MIN_RATIO: f64 = 3.0;

/// Session swatch list and imported books. Reset when a document is opened or created.
#[derive(Default)]
pub(crate) struct SwatchState {
    items: Vec<Swatch>,
    next_id: u64,
    imported: Vec<SwatchBook>,
}

impl SwatchState {
    /// Fresh state whose ids start above `floor`, so stale bindings in an opened file cannot
    /// match a new swatch.
    pub(crate) fn starting_after(floor: u64) -> Self {
        Self { items: Vec::new(), next_id: floor + 1, imported: Vec::new() }
    }

    fn alloc(&mut self) -> SwatchId {
        self.next_id = self.next_id.max(1);
        let id = SwatchId(self.next_id);
        self.next_id += 1;
        id
    }
}

/// One entry of the swatch list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SwatchDto {
    pub id: u32,
    pub name: String,
    pub color: RgbaDto,
    /// Edits to a global swatch update every node bound to it.
    pub global: bool,
    /// Number of nodes bound to the swatch.
    pub bound: u32,
}

/// One entry of a swatch book.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BookSwatchDto {
    pub name: String,
    pub spot: bool,
    /// Screen colour derived from the stored Lab value.
    pub color: RgbaDto,
    /// `[l, a, b]`, D50.
    pub lab: Vec<f64>,
    /// `[c, m, y, k]`, each `0..=1`. The fallback of a spot swatch.
    pub cmyk: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SwatchBookDto {
    pub name: String,
    /// Shipped with Lamina, not imported.
    pub builtin: bool,
    pub swatches: Vec<BookSwatchDto>,
}

/// Where a harmony move shifts every colour of the palette.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct HarmonyMoveDto {
    /// Hue rotation in degrees.
    pub hue_delta: f64,
    /// Multiplier on chroma.
    pub chroma_scale: f64,
    /// Added to OKLCH lightness, `-1..=1`.
    pub lightness_delta: f64,
}

/// Contrast of one locked pair before and after the move.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ContrastReadingDto {
    /// Palette indices of the colour the lock may adjust and the colour it holds.
    pub fg: u32,
    pub bg: u32,
    pub before: f64,
    pub after: f64,
}

/// Recolor preview: the palette of the selection and what each colour becomes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RecolorPreviewDto {
    pub palette: Vec<RgbaDto>,
    pub mapped: Vec<RgbaDto>,
    /// Empty when the contrast lock is off.
    pub contrast: Vec<ContrastReadingDto>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum HarmonyDto {
    Complementary,
    SplitComplementary,
    Analogous,
    Triadic,
    Tetradic,
}

impl From<HarmonyDto> for Harmony {
    fn from(h: HarmonyDto) -> Self {
        match h {
            HarmonyDto::Complementary => Self::Complementary,
            HarmonyDto::SplitComplementary => Self::SplitComplementary,
            HarmonyDto::Analogous => Self::Analogous,
            HarmonyDto::Triadic => Self::Triadic,
            HarmonyDto::Tetradic => Self::Tetradic,
        }
    }
}

fn rgba_in(c: RgbaDto) -> Result<Rgba> {
    let ok = [c.r, c.g, c.b, c.a].iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v));
    if ok {
        Ok(Rgba::new(c.r, c.g, c.b, c.a))
    } else {
        Err(BridgeError::invalid("colour components must be finite and within 0..=1"))
    }
}

fn rgb_out(c: Rgb) -> RgbaDto {
    let c = c.clamped();
    RgbaDto { r: c.r as f32, g: c.g as f32, b: c.b as f32, a: 1.0 }
}

fn name_in(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(BridgeError::invalid("a name must be 1 to 200 characters"));
    }
    Ok(name.to_owned())
}

fn book_dto(book: &SwatchBook, builtin: bool) -> SwatchBookDto {
    SwatchBookDto {
        name: book.name.clone(),
        builtin,
        swatches: book
            .swatches
            .iter()
            .map(|s| BookSwatchDto {
                name: s.name.clone(),
                spot: s.kind == SwatchKind::Spot,
                color: rgb_out(s.to_rgb()),
                lab: vec![s.lab.l, s.lab.a, s.lab.b],
                cmyk: vec![s.cmyk.c, s.cmyk.m, s.cmyk.y, s.cmyk.k],
            })
            .collect(),
    }
}

fn move_in(m: HarmonyMoveDto) -> Result<HarmonyMove> {
    let ok = [m.hue_delta, m.chroma_scale, m.lightness_delta].iter().all(|v| v.is_finite())
        && m.chroma_scale >= 0.0
        && (-1.0..=1.0).contains(&m.lightness_delta);
    if !ok {
        return Err(BridgeError::invalid("hue must be finite, chroma scale at least 0 and lightness within -1..=1"));
    }
    Ok(HarmonyMove { hue_delta: m.hue_delta, chroma_scale: m.chroma_scale, lightness_delta: m.lightness_delta })
}

/// Pairs of palette colours whose contrast the lock keeps. The lighter colour of a pair is held
/// as the background and the darker one may move.
fn lock_pairs(palette: &[Rgb]) -> Vec<ContrastPair> {
    let n = palette.len().min(LOCK_PALETTE_LIMIT);
    let mut out = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            if contrast_ratio(palette[i], palette[j]) < LOCK_MIN_RATIO {
                continue;
            }
            let (fg, bg) = if relative_luminance(palette[i]) <= relative_luminance(palette[j]) { (i, j) } else { (j, i) };
            out.push(ContrastPair { fg, bg });
        }
    }
    out
}

impl AppCore {
    fn swatch_dto(&self, s: &Swatch) -> SwatchDto {
        SwatchDto {
            id: u32::try_from(s.id.0).unwrap_or(u32::MAX),
            name: s.name.clone(),
            color: s.color.into(),
            global: s.global,
            bound: u32::try_from(bound_node_count(&self.doc.graph, s.id)).unwrap_or(u32::MAX),
        }
    }

    fn swatch_index(&self, id: u32) -> Result<usize> {
        self.swatches
            .items
            .iter()
            .position(|s| s.id.0 == u64::from(id))
            .ok_or_else(|| BridgeError::invalid(format!("swatch {id} does not exist")))
    }

    /// Refuses a swatch whose name and colour match one already in the document.
    fn refuse_duplicate(&self, name: &str, color: Rgba) -> Result<()> {
        if self.swatches.items.iter().any(|s| s.name == name && s.color == color) {
            return Err(BridgeError::invalid(format!("\"{name}\" is already in the document swatches")));
        }
        Ok(())
    }

    /// The session swatch list, for the brand guideline generator.
    pub(super) fn swatch_items(&self) -> Vec<Swatch> {
        self.swatches.items.clone()
    }

    /// Shipped and imported swatch books, for the brand guideline generator.
    pub(super) fn swatch_books(&self) -> Vec<SwatchBook> {
        builtin_books().into_iter().chain(self.swatches.imported.iter().cloned()).collect()
    }

    /// Resets the swatch list for a newly loaded document.
    pub(super) fn reset_swatches(&mut self) {
        let floor = self
            .doc
            .graph
            .iter()
            .flat_map(|n| n.swatch_bindings.iter().map(|b| b.swatch.0))
            .max()
            .unwrap_or(0);
        self.swatches = SwatchState::starting_after(floor);
    }

    /// Re-reads each swatch colour from the nodes bound to it, after Undo or Redo.
    pub(super) fn resync_swatches(&mut self) {
        for s in &mut self.swatches.items {
            if let Some(c) = bound_color(&self.doc.graph, s.id) {
                s.color = c;
            }
        }
    }

    pub fn list_swatches(&self) -> Vec<SwatchDto> {
        self.swatches.items.iter().map(|s| self.swatch_dto(s)).collect()
    }

    /// Adds a swatch to the list.
    pub fn create_swatch(&mut self, name: &str, color: RgbaDto, global: bool) -> Result<SwatchDto> {
        let name = name_in(name)?;
        let color = rgba_in(color)?;
        self.refuse_duplicate(&name, color)?;
        let id = self.swatches.alloc();
        let sw = Swatch { id, name, color, global };
        let dto = self.swatch_dto(&sw);
        self.swatches.items.push(sw);
        Ok(dto)
    }

    /// Renames a swatch and or changes its colour. A colour change of a global swatch recolours
    /// every bound node as one undoable step (Req 21.1). A local swatch only changes its list
    /// colour.
    pub fn edit_swatch(&mut self, id: u32, name: Option<&str>, color: Option<RgbaDto>) -> Result<SwatchDto> {
        let idx = self.swatch_index(id)?;
        let name = name.map(name_in).transpose()?;
        let color = color.map(rgba_in).transpose()?;
        let (sid, global) = (self.swatches.items[idx].id, self.swatches.items[idx].global);
        if let Some(c) = color {
            if global {
                self.run_edit(Box::new(SetSwatchColor::new(sid, c)))?;
            }
            self.swatches.items[idx].color = c;
        }
        if let Some(n) = name {
            self.swatches.items[idx].name = n;
        }
        Ok(self.swatch_dto(&self.swatches.items[idx]))
    }

    /// Removes a swatch that no node uses.
    pub fn delete_swatch(&mut self, id: u32) -> Result<()> {
        let idx = self.swatch_index(id)?;
        let used = bound_node_count(&self.doc.graph, self.swatches.items[idx].id);
        if used > 0 {
            return Err(BridgeError::invalid(format!("the swatch is applied to {used} node(s); apply another colour first")));
        }
        self.swatches.items.remove(idx);
        Ok(())
    }

    /// Sets the `fill` or `stroke` of a vector path to the swatch colour and links them, so
    /// later edits of a global swatch follow (Req 21.1). One undo step.
    pub fn apply_swatch(&mut self, id: u32, node: NodeIdDto, property: &str) -> Result<()> {
        let idx = self.swatch_index(id)?;
        let sw = &self.swatches.items[idx];
        let (sid, color) = (sw.id, sw.color);
        let cmd = BindSwatch::new(node_id_in(node), property, sid, color);
        self.run_edit(Box::new(cmd))
    }

    /// The shipped books followed by the imported ones.
    pub fn list_swatch_books(&self) -> Vec<SwatchBookDto> {
        let shipped = builtin_books();
        let mut out: Vec<SwatchBookDto> = shipped.iter().map(|b| book_dto(b, true)).collect();
        out.extend(self.swatches.imported.iter().map(|b| book_dto(b, false)));
        out
    }

    fn find_book(&self, name: &str) -> Result<SwatchBook> {
        builtin_books()
            .into_iter()
            .chain(self.swatches.imported.iter().cloned())
            .find(|b| b.name == name)
            .ok_or_else(|| BridgeError::invalid(format!("swatch book \"{name}\" does not exist")))
    }

    /// Adds a book from JSON. A book with the same name as an imported one replaces it; the
    /// name of a shipped book is refused.
    pub fn import_swatch_book(&mut self, json: &str) -> Result<SwatchBookDto> {
        let book = SwatchBook::import_json(json).map_err(|e| BridgeError::invalid(e.to_string()))?;
        if builtin_books().iter().any(|b| b.name == book.name) {
            return Err(BridgeError::invalid("that name belongs to a book shipped with Lamina; rename the book"));
        }
        let dto = book_dto(&book, false);
        self.swatches.imported.retain(|b| b.name != book.name);
        self.swatches.imported.push(book);
        Ok(dto)
    }

    /// The JSON of a book, for saving to a file.
    pub fn export_swatch_book(&self, name: &str) -> Result<String> {
        Ok(self.find_book(name)?.export_json())
    }

    /// Adds entry `index` of a book to the swatch list. Spot entries are global, so editing
    /// them updates everything bound to them.
    pub fn add_book_swatch(&mut self, book: &str, index: u32) -> Result<SwatchDto> {
        let book = self.find_book(book)?;
        let entry: &BookSwatch = book
            .swatches
            .get(index as usize)
            .ok_or_else(|| BridgeError::invalid("the swatch book has no such entry"))?;
        let c = entry.to_rgb();
        let color = Rgba::new(c.r as f32, c.g as f32, c.b as f32, 1.0);
        self.refuse_duplicate(&entry.name, color)?;
        let id = self.swatches.alloc();
        let sw = Swatch { id, name: entry.name.clone(), color, global: true };
        let dto = self.swatch_dto(&sw);
        self.swatches.items.push(sw);
        Ok(dto)
    }

    // ----- Recolor (Req 22) -------------------------------------------------------------------

    fn recolor_roots(ids: &[NodeIdDto]) -> Result<Vec<NodeId>> {
        if ids.is_empty() {
            return Err(BridgeError::invalid("select something to recolor"));
        }
        Ok(ids.iter().copied().map(node_id_in).collect())
    }

    /// The distinct colours of the nodes and their descendants, in first-seen order.
    pub fn recolor_palette(&self, ids: &[NodeIdDto]) -> Result<Vec<RgbaDto>> {
        let roots = Self::recolor_roots(ids)?;
        Ok(collect_palette(&self.doc.graph, &roots)?.into_iter().map(rgb_out).collect())
    }

    /// What each palette colour becomes under `mv`. Changes nothing.
    pub fn recolor_preview(&self, ids: &[NodeIdDto], mv: HarmonyMoveDto, lock_contrast: bool) -> Result<RecolorPreviewDto> {
        let roots = Self::recolor_roots(ids)?;
        let mv = move_in(mv)?;
        let palette = collect_palette(&self.doc.graph, &roots)?;
        let lock = if lock_contrast { lock_pairs(&palette) } else { Vec::new() };
        let mapped = recolor_palette(&palette, mv, &lock);
        let contrast = lock
            .iter()
            .map(|p| ContrastReadingDto {
                fg: p.fg as u32,
                bg: p.bg as u32,
                before: contrast_ratio(palette[p.fg], palette[p.bg]),
                after: contrast_ratio(mapped[p.fg], mapped[p.bg]),
            })
            .collect();
        Ok(RecolorPreviewDto {
            palette: palette.into_iter().map(rgb_out).collect(),
            mapped: mapped.into_iter().map(rgb_out).collect(),
            contrast,
        })
    }

    /// Recolors the nodes and their descendants as one undoable step (Req 22.2, 22.3).
    pub fn recolor_apply(&mut self, ids: &[NodeIdDto], mv: HarmonyMoveDto, lock_contrast: bool) -> Result<()> {
        let roots = Self::recolor_roots(ids)?;
        let mv = move_in(mv)?;
        let lock = if lock_contrast { lock_pairs(&collect_palette(&self.doc.graph, &roots)?) } else { Vec::new() };
        self.run_edit(Box::new(Recolor::new(roots, mv, lock)))
    }

    /// Hues, in degrees, of a harmony rule around `base_hue`, for the wheel.
    pub fn harmony_hues(&self, rule: HarmonyDto, base_hue: f64) -> Result<Vec<f64>> {
        if !base_hue.is_finite() {
            return Err(BridgeError::invalid("the hue must be finite"));
        }
        Ok(harmony_hues(rule.into(), base_hue))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::node_id_out;
    use lamina_scene::kurbo::Rect;
    use lamina_scene::lamina_geom::primitives;
    use lamina_scene::{Fill, FillRule, Node, NodeKind};

    fn rgba(r: f32, g: f32, b: f32) -> RgbaDto {
        RgbaDto { r, g, b, a: 1.0 }
    }

    fn core_with_rects(n: usize) -> (AppCore, Vec<NodeIdDto>) {
        let mut c = AppCore::new();
        let board = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        let mut ids = Vec::new();
        for i in 0..n {
            let mut node = Node::vector_path("R", vec![primitives::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0))]);
            if let NodeKind::VectorPath { fill, .. } = &mut node.kind {
                *fill = Some(Fill { color: Rgba::new(0.8, 0.2, 0.2, 1.0), rule: FillRule::NonZero });
            }
            ids.push(node_id_out(c.doc.graph.insert(board, i, node).unwrap()).unwrap());
        }
        (c, ids)
    }

    fn fill(c: &AppCore, id: NodeIdDto) -> Rgba {
        match &c.doc.graph.get(node_id_in(id)).unwrap().kind {
            NodeKind::VectorPath { fill, .. } => fill.unwrap().color,
            _ => unreachable!(),
        }
    }

    #[test]
    fn global_swatch_edit_recolours_bound_nodes_and_undoes() {
        let (mut c, ids) = core_with_rects(2);
        let sw = c.create_swatch(" Brand ", rgba(0.0, 1.0, 0.0), true).unwrap();
        assert_eq!(sw.name, "Brand");
        c.apply_swatch(sw.id, ids[0], "fill").unwrap();
        c.apply_swatch(sw.id, ids[1], "fill").unwrap();
        assert_eq!(c.list_swatches()[0].bound, 2);
        let depth = c.doc.history.done().len();
        let edited = c.edit_swatch(sw.id, Some("Brand 2"), Some(rgba(0.0, 0.0, 1.0))).unwrap();
        assert_eq!((edited.name.as_str(), edited.color), ("Brand 2", rgba(0.0, 0.0, 1.0)));
        assert_eq!(c.doc.history.done().len(), depth + 1);
        assert_eq!(fill(&c, ids[1]), Rgba::new(0.0, 0.0, 1.0, 1.0));
        c.undo().unwrap();
        assert_eq!(fill(&c, ids[1]), Rgba::new(0.0, 1.0, 0.0, 1.0));
        assert_eq!(c.list_swatches()[0].color, rgba(0.0, 1.0, 0.0), "list follows undo");
        assert!(c.delete_swatch(sw.id).is_err(), "in use");
    }

    #[test]
    fn local_swatch_does_not_recolour_and_unused_swatch_deletes() {
        let (mut c, ids) = core_with_rects(1);
        let sw = c.create_swatch("Local", rgba(0.0, 1.0, 0.0), false).unwrap();
        c.apply_swatch(sw.id, ids[0], "stroke").unwrap();
        let depth = c.doc.history.done().len();
        c.edit_swatch(sw.id, None, Some(rgba(0.0, 0.0, 1.0))).unwrap();
        assert_eq!(c.doc.history.done().len(), depth, "no node edit for a local swatch");
        let free = c.create_swatch("Free", rgba(0.5, 0.5, 0.5), true).unwrap();
        c.delete_swatch(free.id).unwrap();
        assert!(c.delete_swatch(free.id).is_err());
        assert!(c.create_swatch("  ", rgba(0.0, 0.0, 0.0), true).is_err());
        assert!(c.create_swatch("x", rgba(2.0, 0.0, 0.0), true).is_err());
        assert!(c.apply_swatch(sw.id, ids[0], "opacity").is_err());
    }

    #[test]
    fn books_list_import_export_and_add() {
        let (mut c, _) = core_with_rects(0);
        let books = c.list_swatch_books();
        assert_eq!(books.len(), 2);
        assert!(books.iter().all(|b| b.builtin && !b.swatches.is_empty()));
        let json = c.export_swatch_book(&books[0].name).unwrap();
        // A shipped name cannot be imported over; a renamed copy can.
        assert!(c.import_swatch_book(&json).is_err());
        let renamed = json.replace(&books[0].name, "My Book");
        let imported = c.import_swatch_book(&renamed).unwrap();
        assert!(!imported.builtin);
        assert_eq!(c.list_swatch_books().len(), 3);
        assert!(c.export_swatch_book("My Book").unwrap().contains("My Book"));
        assert!(c.import_swatch_book("not json").is_err());
        let sw = c.add_book_swatch("My Book", 0).unwrap();
        assert!(sw.global);
        assert!(c.add_book_swatch("My Book", 999).is_err());
        assert!(c.export_swatch_book("Nope").is_err());
    }

    #[test]
    fn new_and_opened_documents_have_no_swatches_and_duplicates_are_refused() {
        let mut c = AppCore::new();
        let book = c.list_swatch_books()[0].name.clone();
        assert!(c.list_swatches().is_empty(), "a new document starts with no swatches");
        let first = c.add_book_swatch(&book, 0).unwrap();
        assert!(c.add_book_swatch(&book, 0).is_err(), "same name and colour");
        assert!(c.create_swatch(&first.name, first.color, true).is_err());
        assert_eq!(c.list_swatches().len(), 1);
        // Opening a saved file and creating a new document never add swatches.
        let dir = std::env::temp_dir().join(format!("lamina-sw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.lamina");
        c.save_document(Some(&path.to_string_lossy())).unwrap();
        c.open_document(&path.to_string_lossy()).unwrap();
        assert!(c.list_swatches().is_empty(), "opening adds no swatches");
        c.add_book_swatch(&book, 0).unwrap();
        c.new_document().unwrap();
        assert!(c.list_swatches().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recolor_preview_matches_apply_and_lock_holds_contrast() {
        let (mut c, ids) = core_with_rects(2);
        // Make the second rect light so there is a pair worth locking.
        c.edit_style_fill(ids[1], Rgba::new(0.95, 0.95, 0.85, 1.0));
        let palette = c.recolor_palette(&ids).unwrap();
        assert_eq!(palette.len(), 2);
        let mv = HarmonyMoveDto { hue_delta: 90.0, chroma_scale: 1.0, lightness_delta: 0.3 };
        let preview = c.recolor_preview(&ids, mv, true).unwrap();
        assert_eq!(preview.contrast.len(), 1);
        assert!(preview.contrast[0].after >= preview.contrast[0].before - 1e-9);
        assert_ne!(preview.mapped, preview.palette);
        let depth = c.doc.history.done().len();
        c.recolor_apply(&ids, mv, true).unwrap();
        assert_eq!(c.doc.history.done().len(), depth + 1);
        assert_eq!(c.recolor_palette(&ids).unwrap(), preview.mapped);
        c.undo().unwrap();
        assert_eq!(c.recolor_palette(&ids).unwrap(), palette);
        assert!(c.recolor_apply(&[], mv, false).is_err());
        assert!(c.recolor_preview(&ids, HarmonyMoveDto { lightness_delta: 5.0, ..mv }, false).is_err());
        assert_eq!(c.harmony_hues(HarmonyDto::Triadic, 10.0).unwrap().len(), 3);
        assert!(c.harmony_hues(HarmonyDto::Triadic, f64::NAN).is_err());
    }

    impl AppCore {
        fn edit_style_fill(&mut self, id: NodeIdDto, color: Rgba) {
            if let Some(NodeKind::VectorPath { fill, .. }) = self.doc.graph.get_mut(node_id_in(id)).map(|n| &mut n.kind) {
                *fill = Some(Fill { color, rule: FillRule::NonZero });
            }
        }
    }
}
