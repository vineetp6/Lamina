//! The page model: pages, facing spreads, Parent Pages, numbering and sections
//! (Req 33.1 to 33.5).
//!
//! All state lives in the scene graph so existing commands, undo and persistence apply:
//!
//! * A page is a top-level `Page` node. Its size, grid and section are stored as `Override`
//!   entries with the reserved `layout.` prefix.
//! * A Parent Page is a `Page` node whose `a11y.role` is [`PARENT_PAGE_ROLE`]. A page points at
//!   it with `Page::parent_page`. Parent Pages may themselves have a parent.
//! * A spread is the set of pages that share a `SpreadId`, in document order.
//! * A per-page override of a Parent Page item is keyed by the item's `NodeId`
//!   (`layout.item.<id>`). The key does not depend on the item's content, so overrides
//!   survive edits to the Parent Page.
//! * The document baseline grid is stored on a hidden settings node.
//!
//! Resolution (`resolve_pages`, `resolve_page_content`) is derived data and is never stored.

use std::collections::BTreeSet;
use std::fmt;

use lamina_scene::kurbo::{Affine, Rect, Size};
use lamina_scene::{Node, NodeId, NodeKind, Override, SceneError, SceneGraph, SpreadId};
use serde::{Deserialize, Serialize};

use crate::grid::{BaselineGrid, Grid, Margins, PageSide};

/// `a11y.role` marking a page as a Parent Page.
pub const PARENT_PAGE_ROLE: &str = "lamina.parent-page";
/// `a11y.role` of the hidden node holding document-level layout settings.
pub const SETTINGS_ROLE: &str = "lamina.layout-settings";

pub const KEY_SIZE: &str = "layout.size";
pub const KEY_GRID: &str = "layout.grid";
pub const KEY_SECTION: &str = "layout.section";
const KEY_ITEM_PREFIX: &str = "layout.item.";

/// Size used when a page has no stored size (A4 in points).
pub const DEFAULT_PAGE_SIZE: Size = Size::new(595.0, 842.0);
/// Space between neighbouring spreads and free artboards when new pages are placed.
pub const SPREAD_GAP: f64 = 40.0;
/// Longest Parent Page chain that is followed.
const MAX_CHAIN: usize = 16;

/// Failure of a layout edit.
#[derive(Clone, Debug, PartialEq)]
pub enum LayoutError {
    NotAPage(NodeId),
    NotAParentPage(NodeId),
    Cycle,
    Invalid(String),
    Scene(SceneError),
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LayoutError::NotAPage(id) => write!(f, "node {} is not a page", id.0),
            LayoutError::NotAParentPage(id) => write!(f, "node {} is not a parent page", id.0),
            LayoutError::Cycle => f.write_str("parent pages cannot be their own ancestors"),
            LayoutError::Invalid(s) => f.write_str(s),
            LayoutError::Scene(e) => write!(f, "scene error: {e}"),
        }
    }
}

impl std::error::Error for LayoutError {}

impl From<SceneError> for LayoutError {
    fn from(e: SceneError) -> Self {
        LayoutError::Scene(e)
    }
}

// ---- text codec for override values ------------------------------------------------------

fn nums(s: &str) -> Option<Vec<f64>> {
    s.split_whitespace().map(|t| t.parse::<f64>().ok().filter(|v| v.is_finite())).collect()
}

fn join(vals: &[f64]) -> String {
    vals.iter().map(f64::to_string).collect::<Vec<_>>().join(" ")
}

pub fn encode_size(s: Size) -> String {
    join(&[s.width, s.height])
}

pub fn decode_size(s: &str) -> Option<Size> {
    match nums(s)?[..] {
        [w, h] if w > 0.0 && h > 0.0 => Some(Size::new(w, h)),
        _ => None,
    }
}

pub fn encode_grid(g: &Grid) -> String {
    let m = &g.margins;
    format!(
        "{} {} {} {} {} {} {} {}",
        m.top, m.bottom, m.inside, m.outside, g.columns, g.gutter, g.rows, g.row_gutter
    )
}

pub fn decode_grid(s: &str) -> Option<Grid> {
    let v = nums(s)?;
    if v.len() != 8 || v[4] < 1.0 || v[6] < 1.0 || v[4].fract() != 0.0 || v[6].fract() != 0.0 {
        return None;
    }
    Some(Grid {
        margins: Margins { top: v[0], bottom: v[1], inside: v[2], outside: v[3] },
        columns: v[4] as u32,
        gutter: v[5],
        rows: v[6] as u32,
        row_gutter: v[7],
    })
}

/// A section boundary: numbering restarts at `start` (when set) and the marker text applies
/// from this page until the next section.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub start: Option<i64>,
    pub marker: String,
}

pub fn encode_section(s: &Section) -> String {
    match s.start {
        Some(n) => format!("{n} {}", s.marker),
        None => format!("- {}", s.marker),
    }
}

pub fn decode_section(s: &str) -> Option<Section> {
    let (head, marker) = s.split_once(' ').unwrap_or((s, ""));
    let start = if head == "-" { None } else { Some(head.parse::<i64>().ok()?) };
    Some(Section { start, marker: marker.to_string() })
}

/// Per-page change to one Parent Page item. `transform` is applied after the item's own
/// transform, so a move of the item on the Parent Page still shows through.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemOverride {
    pub transform: Affine,
    pub hidden: bool,
}

pub fn item_key(item: NodeId) -> String {
    format!("{KEY_ITEM_PREFIX}{}", item.0)
}

pub fn encode_item_override(o: &ItemOverride) -> String {
    format!("{} {}", join(&o.transform.as_coeffs()), u8::from(o.hidden))
}

pub fn decode_item_override(s: &str) -> Option<ItemOverride> {
    let v = nums(s)?;
    if v.len() != 7 {
        return None;
    }
    Some(ItemOverride { transform: Affine::new([v[0], v[1], v[2], v[3], v[4], v[5]]), hidden: v[6] != 0.0 })
}

// ---- override access ---------------------------------------------------------------------

fn page_overrides(g: &SceneGraph, page: NodeId) -> Option<&[Override]> {
    match &g.get(page)?.kind {
        NodeKind::Page { overrides, .. } => Some(overrides),
        _ => None,
    }
}

/// The raw override value stored under `key` on `page`.
pub fn get_override(g: &SceneGraph, page: NodeId, key: &str) -> Option<String> {
    page_overrides(g, page)?.iter().find(|o| o.path == key).map(|o| o.value.clone())
}

/// Sets (or with `None` removes) the override `key` on `page`. Returns the previous value.
pub fn put_override(
    g: &mut SceneGraph,
    page: NodeId,
    key: &str,
    value: Option<String>,
) -> Result<Option<String>, LayoutError> {
    let node = g.get_mut(page).ok_or(LayoutError::Scene(SceneError::MissingNode(page)))?;
    let NodeKind::Page { overrides, .. } = &mut node.kind else { return Err(LayoutError::NotAPage(page)) };
    let at = overrides.iter().position(|o| o.path == key);
    Ok(match (at, value) {
        (Some(i), Some(v)) => Some(std::mem::replace(&mut overrides[i].value, v)),
        (Some(i), None) => Some(overrides.remove(i).value),
        (None, Some(v)) => {
            overrides.push(Override { path: key.to_string(), value: v });
            None
        }
        (None, None) => None,
    })
}

// ---- page queries ------------------------------------------------------------------------

pub fn is_page(g: &SceneGraph, id: NodeId) -> bool {
    g.get(id).is_some_and(|n| matches!(n.kind, NodeKind::Page { .. }))
}

pub fn is_parent_page(g: &SceneGraph, id: NodeId) -> bool {
    g.get(id).is_some_and(|n| matches!(n.kind, NodeKind::Page { .. }) && n.a11y.role.as_deref() == Some(PARENT_PAGE_ROLE))
}

/// Document pages (not Parent Pages) in document order.
pub fn document_pages(g: &SceneGraph) -> Vec<NodeId> {
    let Some(root) = g.get(g.root()) else { return Vec::new() };
    root.children.iter().copied().filter(|c| is_page(g, *c) && !is_parent_page(g, *c)).collect()
}

/// The page's own size, or [`DEFAULT_PAGE_SIZE`] when none is stored.
pub fn page_size(g: &SceneGraph, page: NodeId) -> Size {
    get_override(g, page, KEY_SIZE).and_then(|s| decode_size(&s)).unwrap_or(DEFAULT_PAGE_SIZE)
}

/// Page rectangle in document space.
pub fn page_rect(g: &SceneGraph, page: NodeId) -> Option<Rect> {
    let n = g.get(page)?;
    let s = page_size(g, page);
    Some(n.transform.transform_rect_bbox(Rect::new(0.0, 0.0, s.width, s.height)))
}

/// Parent Pages that apply to `page`, root-most first. Stops at a cycle or a missing page.
pub fn parent_chain(g: &SceneGraph, page: NodeId) -> Vec<NodeId> {
    let mut chain = Vec::new();
    let mut seen = BTreeSet::from([page]);
    let mut cur = page;
    while let Some(NodeKind::Page { parent_page: Some(p), .. }) = g.get(cur).map(|n| &n.kind) {
        if !seen.insert(*p) || !is_parent_page(g, *p) || chain.len() >= MAX_CHAIN {
            break;
        }
        chain.push(*p);
        cur = *p;
    }
    chain.reverse();
    chain
}

/// Whether making `parent` the Parent Page of `page` is allowed.
pub fn check_parent(g: &SceneGraph, page: NodeId, parent: NodeId) -> Result<(), LayoutError> {
    if !is_page(g, page) {
        return Err(LayoutError::NotAPage(page));
    }
    if !is_parent_page(g, parent) {
        return Err(LayoutError::NotAParentPage(parent));
    }
    if parent == page || parent_chain(g, parent).contains(&page) {
        return Err(LayoutError::Cycle);
    }
    Ok(())
}

/// The grid of `page`: its own, else the nearest Parent Page's, else the default.
pub fn effective_grid(g: &SceneGraph, page: NodeId) -> Grid {
    std::iter::once(page)
        .chain(parent_chain(g, page).into_iter().rev())
        .find_map(|p| get_override(g, p, KEY_GRID).and_then(|s| decode_grid(&s)))
        .unwrap_or_default()
}

/// Spread ids in use plus one.
pub fn next_spread_id(g: &SceneGraph) -> SpreadId {
    let max = g
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Page { spread: Some(s), .. } => Some(s.0),
            _ => None,
        })
        .max();
    SpreadId(max.map_or(1, |m| m + 1))
}

/// A set of facing pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spread {
    pub id: SpreadId,
    pub pages: Vec<NodeId>,
}

/// Spreads in document order. Pages without a spread are not listed.
pub fn spreads(g: &SceneGraph) -> Vec<Spread> {
    let mut out: Vec<Spread> = Vec::new();
    for p in document_pages(g) {
        if let Some(NodeKind::Page { spread: Some(id), .. }) = g.get(p).map(|n| &n.kind) {
            match out.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.pages.push(p),
                None => out.push(Spread { id: *id, pages: vec![p] }),
            }
        }
    }
    out
}

/// Where the next page or spread goes: right of everything already placed.
pub fn next_page_origin(g: &SceneGraph) -> f64 {
    let right = g
        .get(g.root())
        .into_iter()
        .flat_map(|r| r.children.iter())
        .filter(|c| is_page(g, **c))
        .filter_map(|c| page_rect(g, *c))
        .map(|r| r.x1)
        .fold(f64::NEG_INFINITY, f64::max);
    if right.is_finite() {
        right + SPREAD_GAP
    } else {
        0.0
    }
}

// ---- resolution --------------------------------------------------------------------------

/// One item that appears on a resolved page.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedItem {
    /// The node that is drawn: a Parent Page item or the page's own child.
    pub source: NodeId,
    pub from_parent: bool,
    /// Transform in page coordinates.
    pub transform: Affine,
    pub visible: bool,
}

/// Page content without numbering.
#[derive(Clone, Debug, PartialEq)]
pub struct PageContent {
    pub size: Size,
    pub grid: Grid,
    /// Parent Page items (root-most Parent Page first), then the page's own children.
    pub items: Vec<ResolvedItem>,
}

/// Resolves the Parent Page items, overrides and grid of `page`.
pub fn resolve_page_content(g: &SceneGraph, page: NodeId) -> Option<PageContent> {
    if !is_page(g, page) {
        return None;
    }
    let chain = parent_chain(g, page);
    let mut items: Vec<ResolvedItem> = Vec::new();
    for p in &chain {
        for c in &g.get(*p)?.children {
            let n = g.get(*c)?;
            items.push(ResolvedItem { source: *c, from_parent: true, transform: n.transform, visible: n.visible });
        }
    }
    // Overrides apply root-most first, so the page's own overrides win.
    for owner in chain.iter().copied().chain(std::iter::once(page)) {
        for it in items.iter_mut() {
            let ov = get_override(g, owner, &item_key(it.source)).and_then(|s| decode_item_override(&s));
            if let Some(o) = ov {
                let base = g.get(it.source)?;
                it.transform = o.transform * base.transform;
                it.visible = base.visible && !o.hidden;
            }
        }
    }
    for c in &g.get(page)?.children {
        let n = g.get(*c)?;
        items.push(ResolvedItem { source: *c, from_parent: false, transform: n.transform, visible: n.visible });
    }
    Some(PageContent { size: page_size(g, page), grid: effective_grid(g, page), items })
}

/// A document page with its derived numbering and content.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedPage {
    pub page: NodeId,
    pub spread: Option<SpreadId>,
    /// Page number: its index plus the section start offset.
    pub number: i64,
    pub side: PageSide,
    /// Marker text of the section this page belongs to.
    pub marker: String,
    /// Page rectangle in document space.
    pub rect: Rect,
    pub content: PageContent,
}

impl ResolvedPage {
    pub fn label(&self) -> String {
        self.number.to_string()
    }

    /// Area inside the margins, in page coordinates.
    pub fn content_rect(&self) -> Rect {
        self.content.grid.content_rect(self.content.size, self.side)
    }

    /// Column rectangles in document space. Their edges are the targets the editor's smart
    /// guides use for distribution indicators, so pass them as extra `others` rectangles.
    pub fn column_rects(&self) -> Vec<Rect> {
        let origin = self.rect.origin().to_vec2();
        self.content.grid.column_rects(self.content.size, self.side).into_iter().map(|r| r + origin).collect()
    }
}

fn side_of(number: i64) -> PageSide {
    if number.rem_euclid(2) == 1 {
        PageSide::Right
    } else {
        PageSide::Left
    }
}

/// Resolves every document page in order. The first page is numbered 1 unless its section
/// says otherwise. A section with a start number restarts numbering there, and its marker
/// applies until the next section.
pub fn resolve_pages(g: &SceneGraph) -> Vec<ResolvedPage> {
    let mut out = Vec::new();
    let mut next = 1_i64;
    let mut marker = String::new();
    for p in document_pages(g) {
        if let Some(sec) = get_override(g, p, KEY_SECTION).and_then(|s| decode_section(&s)) {
            if let Some(start) = sec.start {
                next = start;
            }
            marker = sec.marker;
        }
        let (Some(content), Some(rect), Some(node)) = (resolve_page_content(g, p), page_rect(g, p), g.get(p)) else {
            continue;
        };
        let spread = match &node.kind {
            NodeKind::Page { spread, .. } => *spread,
            _ => None,
        };
        out.push(ResolvedPage { page: p, spread, number: next, side: side_of(next), marker: marker.clone(), rect, content });
        next += 1;
    }
    out
}

// ---- document settings -------------------------------------------------------------------

/// The hidden node that stores document-level layout settings, if present.
pub fn settings_node(g: &SceneGraph) -> Option<NodeId> {
    g.get(g.root())?.children.iter().copied().find(|c| {
        g.get(*c).is_some_and(|n| matches!(n.kind, NodeKind::Section { .. }) && n.a11y.role.as_deref() == Some(SETTINGS_ROLE))
    })
}

fn encode_baseline(b: Option<BaselineGrid>) -> String {
    match b {
        Some(b) => format!("baseline {} {}", b.offset, b.spacing),
        None => "baseline none".into(),
    }
}

fn decode_baseline(s: &str) -> Option<BaselineGrid> {
    let rest = s.strip_prefix("baseline ")?;
    let v = nums(rest)?;
    match v[..] {
        [offset, spacing] => Some(BaselineGrid { offset, spacing }).filter(BaselineGrid::is_valid),
        _ => None,
    }
}

/// The document baseline grid.
pub fn baseline_grid(g: &SceneGraph) -> Option<BaselineGrid> {
    let n = g.get(settings_node(g)?)?;
    match &n.kind {
        NodeKind::Section { label, .. } => decode_baseline(label),
        _ => None,
    }
}

/// What [`put_baseline_grid`] changed, so it can be undone.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaselineChange {
    pub previous: Option<BaselineGrid>,
    pub created_node: Option<NodeId>,
}

/// Sets the baseline grid, creating the settings node when needed.
pub fn put_baseline_grid(g: &mut SceneGraph, grid: Option<BaselineGrid>) -> Result<BaselineChange, LayoutError> {
    if grid.is_some_and(|b| !b.is_valid()) {
        return Err(LayoutError::Invalid("baseline spacing must be positive and finite".into()));
    }
    let previous = baseline_grid(g);
    if let Some(id) = settings_node(g) {
        if let Some(NodeKind::Section { label, .. }) = g.get_mut(id).map(|n| &mut n.kind) {
            *label = encode_baseline(grid);
        }
        return Ok(BaselineChange { previous, created_node: None });
    }
    if grid.is_none() {
        return Ok(BaselineChange { previous, created_node: None });
    }
    let mut node = Node::new("Layout settings", NodeKind::Section { label: encode_baseline(grid), collapsed: true });
    node.visible = false;
    node.a11y.role = Some(SETTINGS_ROLE.into());
    let at = g.get(g.root()).map_or(0, |r| r.children.len());
    let id = g.insert(g.root(), at, node)?;
    Ok(BaselineChange { previous, created_node: Some(id) })
}

/// Undoes a [`put_baseline_grid`].
pub fn revert_baseline_grid(g: &mut SceneGraph, change: BaselineChange) -> Result<(), LayoutError> {
    match change.created_node {
        Some(id) => {
            g.remove(id)?;
            Ok(())
        }
        None => put_baseline_grid(g, change.previous).map(|_| ()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(g: &mut SceneGraph, name: &str, parent: Option<NodeId>, role: bool) -> NodeId {
        let mut n = Node::new(name, NodeKind::Page { spread: None, parent_page: parent, overrides: vec![] });
        if role {
            n.a11y.role = Some(PARENT_PAGE_ROLE.into());
        }
        let at = g.get(g.root()).unwrap().children.len();
        g.insert(g.root(), at, n).unwrap()
    }

    fn item(g: &mut SceneGraph, under: NodeId, x: f64) -> NodeId {
        let mut n = Node::group("item");
        n.transform = Affine::translate((x, 0.0));
        g.insert(under, 0, n).unwrap()
    }

    #[test]
    fn codecs_round_trip() {
        let grid = Grid { columns: 4, gutter: 7.5, rows: 2, ..Grid::default() };
        assert_eq!(decode_grid(&encode_grid(&grid)), Some(grid));
        let s = Section { start: Some(-3), marker: "Part One".into() };
        assert_eq!(decode_section(&encode_section(&s)), Some(s));
        let s = Section { start: None, marker: String::new() };
        assert_eq!(decode_section(&encode_section(&s)), Some(s));
        let o = ItemOverride { transform: Affine::translate((1.5, -2.0)), hidden: true };
        assert_eq!(decode_item_override(&encode_item_override(&o)), Some(o));
        assert_eq!(decode_size("0 10"), None);
        assert_eq!(decode_grid("1 2 3"), None);
    }

    #[test]
    fn page_inherits_parent_items_and_overrides_survive_parent_edits() {
        let mut g = SceneGraph::new();
        let master = page(&mut g, "A", None, true);
        let it = item(&mut g, master, 10.0);
        let p = page(&mut g, "p1", Some(master), false);
        let own = item(&mut g, p, 99.0);
        let ov = ItemOverride { transform: Affine::translate((5.0, 0.0)), hidden: false };
        put_override(&mut g, p, &item_key(it), Some(encode_item_override(&ov))).unwrap();

        let c = resolve_page_content(&g, p).unwrap();
        assert_eq!(c.items.len(), 2);
        assert_eq!((c.items[0].source, c.items[0].from_parent), (it, true));
        assert_eq!(c.items[0].transform.translation().x, 15.0);
        assert_eq!((c.items[1].source, c.items[1].from_parent), (own, false));

        // Edit the parent item: the override still applies on top.
        g.get_mut(it).unwrap().transform = Affine::translate((100.0, 0.0));
        assert_eq!(resolve_page_content(&g, p).unwrap().items[0].transform.translation().x, 105.0);

        // A page without the override sees the parent's edit unchanged.
        let q = page(&mut g, "p2", Some(master), false);
        assert_eq!(resolve_page_content(&g, q).unwrap().items[0].transform.translation().x, 100.0);
    }

    #[test]
    fn parent_chain_cascades_and_rejects_cycles() {
        let mut g = SceneGraph::new();
        let a = page(&mut g, "A", None, true);
        let b = page(&mut g, "B", Some(a), true);
        let ia = item(&mut g, a, 1.0);
        let ib = item(&mut g, b, 2.0);
        let p = page(&mut g, "p", Some(b), false);
        let c = resolve_page_content(&g, p).unwrap();
        assert_eq!(c.items.iter().map(|i| i.source).collect::<Vec<_>>(), vec![ia, ib]);
        assert_eq!(check_parent(&g, a, b), Err(LayoutError::Cycle));
        assert_eq!(check_parent(&g, a, a), Err(LayoutError::Cycle));
        assert_eq!(check_parent(&g, p, p), Err(LayoutError::NotAParentPage(p)));
        assert!(check_parent(&g, p, a).is_ok());
    }

    #[test]
    fn numbering_uses_index_plus_start_offset_and_sections() {
        let mut g = SceneGraph::new();
        let ps: Vec<_> = (0..4).map(|i| page(&mut g, &format!("p{i}"), None, false)).collect();
        let sec = Section { start: Some(10), marker: "II".into() };
        put_override(&mut g, ps[2], KEY_SECTION, Some(encode_section(&sec))).unwrap();
        let r = resolve_pages(&g);
        assert_eq!(r.iter().map(|p| p.number).collect::<Vec<_>>(), vec![1, 2, 10, 11]);
        assert_eq!(r[1].marker, "");
        assert_eq!(r[3].marker, "II");
        assert_eq!((r[0].side, r[1].side), (PageSide::Right, PageSide::Left));
    }

    #[test]
    fn spreads_group_pages_and_ids_increase() {
        let mut g = SceneGraph::new();
        let a = page(&mut g, "a", None, false);
        let b = page(&mut g, "b", None, false);
        let s = next_spread_id(&g);
        for id in [a, b] {
            if let Some(NodeKind::Page { spread, .. }) = g.get_mut(id).map(|n| &mut n.kind) {
                *spread = Some(s);
            }
        }
        assert_eq!(spreads(&g), vec![Spread { id: s, pages: vec![a, b] }]);
        assert_eq!(next_spread_id(&g), SpreadId(s.0 + 1));
    }

    #[test]
    fn baseline_grid_round_trips_and_reverts() {
        let mut g = SceneGraph::new();
        assert_eq!(baseline_grid(&g), None);
        let b = BaselineGrid { offset: 3.0, spacing: 14.0 };
        let ch = put_baseline_grid(&mut g, Some(b)).unwrap();
        assert_eq!(baseline_grid(&g), Some(b));
        let ch2 = put_baseline_grid(&mut g, Some(BaselineGrid { offset: 0.0, spacing: 9.0 })).unwrap();
        assert_eq!(ch2.previous, Some(b));
        revert_baseline_grid(&mut g, ch2).unwrap();
        assert_eq!(baseline_grid(&g), Some(b));
        revert_baseline_grid(&mut g, ch).unwrap();
        assert!(settings_node(&g).is_none());
        assert!(put_baseline_grid(&mut g, Some(BaselineGrid { offset: 0.0, spacing: -1.0 })).is_err());
    }
}
