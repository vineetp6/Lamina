//! Brand guidelines generator (Req 39.1).
//!
//! [`GenerateBrandGuidelines`] is one undoable command that appends spec-sheet Pages (through
//! [`AddPage`]) built from the document's Swatches, swatch books, Tokens, text styles and logo
//! Symbols. Every section is laid out with a Frame, text labels and colour chips. Swatch chips
//! stay bound to their global Swatch, so the sheet follows later swatch edits.
//!
//! The command only sees the scene graph, so the entity tables (swatches, tokens, styles) are
//! captured up front in a [`BrandSource`]. Symbols are read from the graph's symbol library when
//! the command applies. A section with nothing to show is skipped and reported by
//! [`GenerateBrandGuidelines::skipped`]; text styles are the named paragraph, character and
//! object styles of the document (`DocumentModel::styles`).

use lamina_color::SwatchBook;
use lamina_scene::kurbo::{Affine, BezPath, Point, Rect, Shape, Size};
use lamina_scene::symbols::{master, symbol_defs};
use lamina_scene::{
    DocumentModel, Fill, FillRule, Node, NodeId, NodeKind, Rgba, SceneGraph, Stroke, StoryId, StyleKind,
    SwatchBinding, SwatchId, SymbolId, TextContent, TextMode, TokenValue,
};
use lamina_scene::lamina_geom::{to_bez_path, Anchor, SubPath};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode, SubtreeData};
use crate::page_cmd::AddPage;
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_GENERATE_BRAND_GUIDELINES: u16 = 570;

/// Default page: A4 portrait in points.
pub const DEFAULT_SHEET_SIZE: Size = Size::new(595.0, 842.0);

const MARGIN: f64 = 40.0;
const TITLE_H: f64 = 50.0;
const CHIP_W: f64 = 100.0;
const CHIP_H: f64 = 60.0;
const LABEL_H: f64 = 36.0;
const GAP: f64 = 16.0;
const ROW_H: f64 = 20.0;
const SYMBOL_W: f64 = 100.0;
const SYMBOL_H: f64 = 80.0;

/// A guideline section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrandSection {
    Swatches,
    TextStyles,
    Tokens,
    Symbols,
}

impl BrandSection {
    pub fn title(self) -> &'static str {
        match self {
            BrandSection::Swatches => "Colour Swatches",
            BrandSection::TextStyles => "Text Styles",
            BrandSection::Tokens => "Design Tokens",
            BrandSection::Symbols => "Logos and Symbols",
        }
    }
}

/// A section that produced no pages, with the reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedSection {
    pub section: BrandSection,
    pub reason: String,
}

/// One colour chip of the swatch section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChipSpec {
    pub name: String,
    pub color: Rgba,
    pub detail: String,
    /// Global swatch the chip stays linked to.
    pub swatch: Option<SwatchId>,
}

/// One row of the token and text style sections.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RowSpec {
    pub text: String,
    pub color: Option<Rgba>,
    pub heading: bool,
}

/// Document data the generator turns into pages.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrandSource {
    pub swatches: Vec<ChipSpec>,
    pub style_rows: Vec<RowSpec>,
    pub token_rows: Vec<RowSpec>,
}

fn hex(c: Rgba) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02X}{:02X}{:02X}", b(c.r), b(c.g), b(c.b))
}

impl BrandSource {
    /// Captures the active swatches, tokens and text styles of `m`. Token colours use each
    /// token's first mode.
    pub fn from_model(m: &DocumentModel) -> Self {
        let swatches = m
            .swatches
            .iter()
            .map(|s| {
                let uses = crate::color_edit::bound_node_count(&m.graph, s.id);
                let scope = if s.global { "global" } else { "local" };
                ChipSpec {
                    name: s.name.clone(),
                    color: s.color,
                    detail: format!("{} · {scope} · {uses} bound", hex(s.color)),
                    swatch: Some(s.id),
                }
            })
            .collect();

        let style_rows = m
            .styles
            .styles
            .iter()
            .map(|s| {
                let kind = match s.kind {
                    StyleKind::Paragraph => "Paragraph",
                    StyleKind::Character => "Character",
                    StyleKind::Object => "Object",
                };
                let base = s
                    .based_on
                    .and_then(|b| m.styles.styles.iter().find(|x| x.id == b))
                    .map(|b| format!(" (based on {})", b.name))
                    .unwrap_or_default();
                RowSpec { text: format!("{}: {kind}{base}", s.name), color: None, heading: false }
            })
            .collect();

        let mut token_rows = Vec::new();
        for c in &m.token_collections {
            if c.tokens.is_empty() {
                continue;
            }
            token_rows.push(RowSpec { text: c.name.clone(), color: None, heading: true });
            for t in &c.tokens {
                let Some((_, v)) = t.values.first() else {
                    token_rows.push(RowSpec { text: format!("{}: (no value)", t.name), color: None, heading: false });
                    continue;
                };
                let (value, color) = match v {
                    TokenValue::Color(col) => (hex(*col), Some(*col)),
                    TokenValue::Number(n) => (format!("{n}"), None),
                    TokenValue::Text(s) => (s.clone(), None),
                    TokenValue::Alias(id) => {
                        let target = m.token_collections.iter().flat_map(|c| &c.tokens).find(|x| x.id == *id);
                        (format!("alias of {}", target.map_or("(missing)", |x| x.name.as_str())), None)
                    }
                    TokenValue::AliasPath(p) => (format!("alias of {p}"), None),
                    other => (other.token_type().map_or("value", |t| t.dtcg_name()).to_string(), None),
                };
                token_rows.push(RowSpec { text: format!("{}: {value}", t.name), color, heading: false });
            }
        }
        Self { swatches, style_rows, token_rows }
    }

    /// Adds the swatches of `books` (for example `lamina_color::builtin_books()`), one chip per
    /// entry, labelled with the book name.
    pub fn with_books(mut self, books: &[SwatchBook]) -> Self {
        for b in books {
            for s in &b.swatches {
                let rgb = s.to_rgb();
                let color = Rgba::new(rgb.r as f32, rgb.g as f32, rgb.b as f32, 1.0);
                let kind = match s.kind {
                    lamina_color::SwatchKind::Spot => "spot",
                    lamina_color::SwatchKind::Process => "process",
                };
                self.swatches.push(ChipSpec {
                    name: s.name.clone(),
                    color,
                    detail: format!("{} · {} · {kind}", hex(color), b.name),
                    swatch: None,
                });
            }
        }
        self
    }
}

// ---- layout plan -----------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Item {
    Chip { rect: Rect, color: Rgba, swatch: Option<SwatchId> },
    Label { at: Point, width: f64, text: String, size: f64 },
    Symbol { symbol: SymbolId, rect: Rect },
}

#[derive(Clone, Debug, PartialEq)]
struct PlannedPage {
    title: String,
    items: Vec<Item>,
}

/// Size of the content frame under the title.
fn frame_size(page: Size) -> Size {
    Size::new((page.width - 2.0 * MARGIN).max(1.0), (page.height - 2.0 * MARGIN - TITLE_H).max(1.0))
}

fn grid(frame: Size, cell_w: f64, cell_h: f64) -> (usize, usize) {
    let cols = (((frame.width + GAP) / (cell_w + GAP)).floor() as usize).max(1);
    let rows = (((frame.height + GAP) / (cell_h + GAP)).floor() as usize).max(1);
    (cols, rows)
}

fn page_title(section: BrandSection, n: usize, total: usize) -> String {
    if total > 1 {
        format!("{} ({n}/{total})", section.title())
    } else {
        section.title().to_string()
    }
}

fn plan_chips(chips: &[ChipSpec], frame: Size) -> Vec<Vec<Item>> {
    let (cols, rows) = grid(frame, CHIP_W, CHIP_H + LABEL_H);
    chips
        .chunks(cols * rows)
        .map(|page| {
            let mut items = Vec::new();
            for (i, c) in page.iter().enumerate() {
                let (col, row) = (i % cols, i / cols);
                let x = col as f64 * (CHIP_W + GAP);
                let y = row as f64 * (CHIP_H + LABEL_H + GAP);
                items.push(Item::Chip { rect: Rect::new(x, y, x + CHIP_W, y + CHIP_H), color: c.color, swatch: c.swatch });
                items.push(Item::Label {
                    at: Point::new(x, y + CHIP_H + 4.0),
                    width: CHIP_W + GAP * 0.5,
                    text: format!("{}\n{}", c.name, c.detail),
                    size: 9.0,
                });
            }
            items
        })
        .collect()
}

fn plan_rows(rows: &[RowSpec], frame: Size) -> Vec<Vec<Item>> {
    let per_page = ((frame.height / ROW_H).floor() as usize).max(1);
    rows.chunks(per_page)
        .map(|page| {
            let mut items = Vec::new();
            for (i, r) in page.iter().enumerate() {
                let y = i as f64 * ROW_H;
                let mut x = 0.0;
                if let Some(color) = r.color {
                    items.push(Item::Chip { rect: Rect::new(0.0, y, 14.0, y + 14.0), color, swatch: None });
                    x = 22.0;
                }
                let size = if r.heading { 13.0 } else { 11.0 };
                items.push(Item::Label { at: Point::new(x, y), width: frame.width - x, text: r.text.clone(), size });
            }
            items
        })
        .collect()
}

fn plan_symbols(symbols: &[(SymbolId, String)], frame: Size) -> Vec<Vec<Item>> {
    let (cols, rows) = grid(frame, SYMBOL_W, SYMBOL_H + LABEL_H);
    symbols
        .chunks(cols * rows)
        .map(|page| {
            let mut items = Vec::new();
            for (i, (id, name)) in page.iter().enumerate() {
                let (col, row) = (i % cols, i / cols);
                let x = col as f64 * (SYMBOL_W + GAP);
                let y = row as f64 * (SYMBOL_H + LABEL_H + GAP);
                items.push(Item::Symbol { symbol: *id, rect: Rect::new(x, y, x + SYMBOL_W, y + SYMBOL_H) });
                items.push(Item::Label {
                    at: Point::new(x, y + SYMBOL_H + 4.0),
                    width: SYMBOL_W + GAP * 0.5,
                    text: name.clone(),
                    size: 9.0,
                });
            }
            items
        })
        .collect()
}

fn paginate(section: BrandSection, pages: Vec<Vec<Item>>, out: &mut Vec<PlannedPage>) {
    let total = pages.len();
    for (i, items) in pages.into_iter().enumerate() {
        out.push(PlannedPage { title: page_title(section, i + 1, total), items });
    }
}

/// Pages for `source` and the logo symbols of `g`, plus the sections that were skipped.
fn plan(source: &BrandSource, g: &SceneGraph, page: Size) -> (Vec<PlannedPage>, Vec<SkippedSection>) {
    let frame = frame_size(page);
    let mut pages = Vec::new();
    let mut skipped = Vec::new();
    let mut skip = |section, reason: &str| skipped.push(SkippedSection { section, reason: reason.into() });

    if source.swatches.is_empty() {
        skip(BrandSection::Swatches, "the document has no swatches");
    } else {
        paginate(BrandSection::Swatches, plan_chips(&source.swatches, frame), &mut pages);
    }
    if source.style_rows.is_empty() {
        skip(BrandSection::TextStyles, "the document has no text styles");
    } else {
        paginate(BrandSection::TextStyles, plan_rows(&source.style_rows, frame), &mut pages);
    }
    if source.token_rows.is_empty() {
        skip(BrandSection::Tokens, "the document has no tokens");
    } else {
        paginate(BrandSection::Tokens, plan_rows(&source.token_rows, frame), &mut pages);
    }
    let symbols: Vec<(SymbolId, String)> = symbol_defs(g).into_iter().map(|d| (d.id, d.name)).collect();
    if symbols.is_empty() {
        skip(BrandSection::Symbols, "the document has no symbols");
    } else {
        paginate(BrandSection::Symbols, plan_symbols(&symbols, frame), &mut pages);
    }
    (pages, skipped)
}

// ---- building nodes --------------------------------------------------------------------------

fn text_node(name: &str, text: &str, size: f64, width: f64, at: Point) -> Node {
    let mut content = TextContent::new(text, TextMode::Area { size: Size::new(width.max(1.0), 1000.0) });
    content.base.size = size;
    let mut n = Node::new(
        name,
        NodeKind::TextFrame {
            story: StoryId(0),
            column: Default::default(),
            auto_size: Default::default(),
            thread_next: None,
        },
    );
    n.transform = Affine::translate(at.to_vec2());
    n.text = Some(content);
    n
}

fn insert_text(g: &mut SceneGraph, parent: NodeId, name: &str, text: &str, size: f64, width: f64, at: Point) -> Result<()> {
    let at_index = g.get(parent).map_or(0, |p| p.children.len());
    let id = g.insert(parent, at_index, text_node(name, text, size, width, at))?;
    if let Some(NodeKind::TextFrame { story, .. }) = g.get_mut(id).map(|n| &mut n.kind) {
        *story = StoryId(id.0);
    }
    Ok(())
}

fn rect_subpath(r: Rect) -> SubPath {
    let pts = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)];
    SubPath::new(pts.iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect(), true)
}

fn chip_node(name: &str, rect: Rect, color: Rgba, swatch: Option<SwatchId>) -> Node {
    let mut n = Node::vector_path(name, vec![rect_subpath(rect)]);
    if let NodeKind::VectorPath { fill, stroke, .. } = &mut n.kind {
        *fill = Some(Fill { color, rule: FillRule::NonZero });
        *stroke = Some(Stroke::new(Rgba::new(0.0, 0.0, 0.0, 0.2), 0.5));
    }
    if let Some(s) = swatch {
        n.swatch_bindings.push(SwatchBinding { property: "fill".into(), swatch: s });
    }
    n
}

/// Bounds of the drawable content of a symbol master, in the master's own space.
fn master_bounds(g: &SceneGraph, symbol: SymbolId) -> Option<Rect> {
    fn walk(g: &SceneGraph, id: NodeId, at: Affine, acc: &mut Option<Rect>) {
        let Some(n) = g.get(id).filter(|n| n.visible) else { return };
        let at = at * n.transform;
        if let NodeKind::VectorPath { subpaths, .. } = &n.kind {
            let mut path = BezPath::new();
            for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                path.extend(to_bez_path(sp).elements().iter().copied());
            }
            if !path.elements().is_empty() {
                let b = (at * path).bounding_box();
                *acc = Some(acc.map_or(b, |a| a.union(b)));
            }
        }
        for c in &n.children {
            walk(g, *c, at, acc);
        }
    }
    let m = g.get(master(g, symbol)?)?;
    let mut acc = None;
    for c in &m.children {
        walk(g, *c, Affine::IDENTITY, &mut acc);
    }
    acc.filter(|r| r.width() > 0.0 || r.height() > 0.0)
}

/// Transform that fits `bounds` inside `target`, centred, keeping the aspect ratio.
fn fit(bounds: Option<Rect>, target: Rect) -> Affine {
    let Some(b) = bounds else { return Affine::translate(target.origin().to_vec2()) };
    let sx = if b.width() > 0.0 { target.width() / b.width() } else { f64::INFINITY };
    let sy = if b.height() > 0.0 { target.height() / b.height() } else { f64::INFINITY };
    let s = sx.min(sy);
    let s = if s.is_finite() && s > 0.0 { s } else { 1.0 };
    let (bc, tc) = (b.center(), target.center());
    Affine::translate((tc.x - bc.x * s, tc.y - bc.y * s)) * Affine::scale(s)
}

fn build_page(g: &mut SceneGraph, page: NodeId, planned: &PlannedPage, size: Size) -> Result<()> {
    if let Some(p) = g.get_mut(page) {
        p.name = planned.title.clone();
    }
    insert_text(g, page, "Title", &planned.title, 24.0, size.width - 2.0 * MARGIN, Point::new(MARGIN, MARGIN))?;
    let fs = frame_size(size);
    let mut frame = Node::new(
        format!("{} frame", planned.title),
        NodeKind::Frame { size: fs, clip: false, constraints: None, layout: None },
    );
    frame.transform = Affine::translate((MARGIN, MARGIN + TITLE_H));
    let at = g.get(page).map_or(0, |p| p.children.len());
    let frame_id = g.insert(page, at, frame)?;
    for item in &planned.items {
        match item {
            Item::Chip { rect, color, swatch } => {
                let at = g.get(frame_id).map_or(0, |p| p.children.len());
                g.insert(frame_id, at, chip_node("Chip", *rect, *color, *swatch))?;
            }
            Item::Label { at, width, text, size } => insert_text(g, frame_id, "Label", text, *size, *width, *at)?,
            Item::Symbol { symbol, rect } => {
                let mut inst =
                    Node::new("Logo", NodeKind::SymbolInstance { symbol: *symbol, tint: None, overrides: vec![] });
                inst.transform = fit(master_bounds(g, *symbol), *rect);
                let at = g.get(frame_id).map_or(0, |p| p.children.len());
                g.insert(frame_id, at, inst)?;
            }
        }
    }
    Ok(())
}

// ---- command ---------------------------------------------------------------------------------

/// Appends the brand guideline pages to the document. One undo step removes them all.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GenerateBrandGuidelines {
    pub source: BrandSource,
    pub page_size: Size,
    pages: Vec<NodeId>,
    removed: Vec<SubtreeData>,
    skipped: Vec<SkippedSection>,
}

impl GenerateBrandGuidelines {
    pub fn new(source: BrandSource) -> Self {
        Self { source, page_size: DEFAULT_SHEET_SIZE, pages: vec![], removed: vec![], skipped: vec![] }
    }

    /// Captures `m` (see [`BrandSource::from_model`]).
    pub fn from_model(m: &DocumentModel) -> Self {
        Self::new(BrandSource::from_model(m))
    }

    /// Ids of the generated pages once applied, in document order.
    pub fn pages(&self) -> &[NodeId] {
        &self.pages
    }

    /// Sections left out by the last apply, with the reason.
    pub fn skipped(&self) -> &[SkippedSection] {
        &self.skipped
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }

    fn rollback(g: &mut SceneGraph, ids: &[NodeId]) {
        for id in ids.iter().rev() {
            let _ = g.remove(*id);
        }
    }
}

impl Command for GenerateBrandGuidelines {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if !self.removed.is_empty() {
            for s in &self.removed {
                g.restore(s.clone().into())?;
            }
            self.removed.clear();
            return Ok(());
        }
        let size = self.page_size;
        if !(size.width.is_finite() && size.height.is_finite() && size.width > 2.0 * MARGIN && size.height > 2.0 * MARGIN + TITLE_H)
        {
            return Err(CommandError::Invalid("brand guideline page size is too small".into()));
        }
        let (planned, skipped) = plan(&self.source, g, size);
        if planned.is_empty() {
            return Err(CommandError::Invalid("nothing to generate: no swatches, styles, tokens or symbols".into()));
        }
        let mut ids: Vec<NodeId> = Vec::with_capacity(planned.len());
        for p in &planned {
            let mut add = AddPage::new(size, None, None);
            let built = add.apply(g).and_then(|()| {
                let id = add.page_id().ok_or_else(|| CommandError::Invalid("page was not created".into()))?;
                ids.push(id);
                build_page(g, id, p, size)
            });
            if let Err(e) = built {
                Self::rollback(g, &ids);
                return Err(e);
            }
        }
        self.pages = ids;
        self.skipped = skipped;
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        if self.pages.is_empty() {
            return Err(CommandError::Invalid("command has not been applied".into()));
        }
        let mut removed = Vec::with_capacity(self.pages.len());
        for id in self.pages.iter().rev() {
            removed.push(g.remove(*id)?.into());
        }
        removed.reverse();
        self.removed = removed;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_GENERATE_BRAND_GUIDELINES, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deserialize_command;
    use crate::symbols::create_symbol;
    use lamina_scene::{Style, StyleId, Token, TokenId};

    fn nodes_of(g: &SceneGraph) -> Vec<Node> {
        let mut v: Vec<Node> = g.iter().cloned().collect();
        v.sort_by_key(|n| n.id);
        v
    }

    fn model_with_logo() -> DocumentModel {
        let mut m = DocumentModel::new();
        let ab = m.graph.insert(m.graph.root(), 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let logo = Node::vector_path("mark", vec![rect_subpath(Rect::new(0.0, 0.0, 40.0, 20.0))]);
        let id = m.graph.insert(ab, 0, logo).unwrap();
        create_symbol(vec![id], "Logo").apply(&mut m.graph).unwrap();
        m
    }

    fn count_pages(g: &SceneGraph) -> usize {
        lamina_layout::document_pages(g).len()
    }

    #[test]
    fn generates_a_page_per_section_and_undoes_in_one_step() {
        let mut m = model_with_logo();
        let red = m.add_swatch("Red", Rgba::new(1.0, 0.0, 0.0, 1.0));
        m.swatches[0].global = true;
        m.styles.styles.push(Style { id: StyleId(900), name: "Body".into(), kind: StyleKind::Paragraph, based_on: None, def: Default::default() });
        m.add_token_collection("Brand");
        m.token_collections[0].tokens.push(Token::new(
            TokenId(901),
            "primary",
            vec![(lamina_scene::ModeId(902), TokenValue::Color(Rgba::new(0.0, 0.0, 1.0, 1.0)))],
        ));
        let before = nodes_of(&m.graph);

        let mut cmd = GenerateBrandGuidelines::from_model(&m);
        cmd.apply(&mut m.graph).unwrap();
        assert!(cmd.skipped().is_empty());
        assert_eq!(count_pages(&m.graph), 4);
        let titles: Vec<String> =
            cmd.pages().iter().map(|p| m.graph.get(*p).unwrap().name.clone()).collect();
        assert_eq!(titles, ["Colour Swatches", "Text Styles", "Design Tokens", "Logos and Symbols"]);
        m.graph.validate().unwrap();

        // The swatch chip stays linked to its swatch.
        let bound = m.graph.iter().filter(|n| n.swatch_bindings.iter().any(|b| b.swatch == red)).count();
        assert_eq!(bound, 1);
        // The original instance plus the one on the logo page.
        assert_eq!(m.graph.iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count(), 2);

        let after = nodes_of(&m.graph);
        cmd.revert(&mut m.graph).unwrap();
        assert_eq!(nodes_of(&m.graph), before);
        cmd.apply(&mut m.graph).unwrap();
        assert_eq!(nodes_of(&m.graph), after);
    }

    #[test]
    fn empty_sections_are_skipped_and_noted() {
        let mut m = DocumentModel::new();
        m.add_swatch("Red", Rgba::new(1.0, 0.0, 0.0, 1.0));
        let mut cmd = GenerateBrandGuidelines::from_model(&m);
        cmd.apply(&mut m.graph).unwrap();
        assert_eq!(count_pages(&m.graph), 1);
        let skipped: Vec<BrandSection> = cmd.skipped().iter().map(|s| s.section).collect();
        assert_eq!(skipped, [BrandSection::TextStyles, BrandSection::Tokens, BrandSection::Symbols]);
    }

    #[test]
    fn many_swatches_paginate_and_nothing_to_show_is_an_error() {
        let mut m = DocumentModel::new();
        for i in 0..30 {
            m.add_swatch(format!("S{i}"), Rgba::new(0.5, 0.5, 0.5, 1.0));
        }
        let mut cmd = GenerateBrandGuidelines::from_model(&m);
        cmd.apply(&mut m.graph).unwrap();
        assert_eq!(count_pages(&m.graph), 2);

        let mut empty = DocumentModel::new();
        let before = nodes_of(&empty.graph);
        assert!(GenerateBrandGuidelines::from_model(&empty).apply(&mut empty.graph).is_err());
        assert_eq!(nodes_of(&empty.graph), before);
    }

    #[test]
    fn book_swatches_become_chips_and_command_round_trips() {
        let mut g = SceneGraph::new();
        let source = BrandSource::default().with_books(&lamina_color::builtin_books());
        assert!(!source.swatches.is_empty());
        let mut cmd = GenerateBrandGuidelines::new(source);
        cmd.apply(&mut g).unwrap();
        let rec = Command::serialize(&cmd);
        let mut back = deserialize_command(&rec).unwrap();
        cmd.revert(&mut g).unwrap();
        let empty = nodes_of(&g);
        back.apply(&mut g).unwrap();
        assert!(nodes_of(&g).len() > empty.len());
    }
}
