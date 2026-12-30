//! Page layout commands (Req 33, 34): add pages and spreads, assign Parent Pages, override
//! Parent Page items per page, and set grids, sections and the baseline grid.
//!
//! All state lives in the scene graph (see `lamina_layout::page`), so every command is an
//! undoable, serializable graph edit. Commands validate before they mutate.

use lamina_layout::{
    check_parent, encode_grid, encode_item_override, encode_section, is_page, is_parent_page, item_key, next_page_origin, next_spread_id, page_rect, page_size, parent_chain,
    put_baseline_grid, put_override, revert_baseline_grid, spreads, BaselineChange, BaselineGrid, Grid, ItemOverride,
    LayoutError, Section, KEY_GRID, KEY_SECTION, PARENT_PAGE_ROLE,
};
use lamina_scene::kurbo::{Affine, Size};
use lamina_scene::{Node, NodeId, NodeKind, SceneGraph, SpreadId};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode, SubtreeData};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_ADD_PAGE: u16 = 540;
pub const KIND_ADD_SPREAD: u16 = 541;
pub const KIND_SET_PARENT_PAGE: u16 = 542;
pub const KIND_OVERRIDE_PARENT_ITEM: u16 = 543;
pub const KIND_SET_GRID: u16 = 544;
pub const KIND_SET_BASELINE_GRID: u16 = 545;
pub const KIND_SET_SECTION: u16 = 546;

/// Most pages one spread can hold.
pub const MAX_SPREAD_PAGES: usize = 8;

impl From<LayoutError> for CommandError {
    fn from(e: LayoutError) -> Self {
        match e {
            LayoutError::Scene(s) => CommandError::Scene(s),
            other => CommandError::Invalid(other.to_string()),
        }
    }
}

fn invalid(s: &str) -> CommandError {
    CommandError::Invalid(s.into())
}

fn not_applied() -> CommandError {
    invalid("command has not been applied")
}

fn valid_size(s: Size) -> Result<()> {
    if s.width.is_finite() && s.height.is_finite() && s.width > 0.0 && s.height > 0.0 {
        Ok(())
    } else {
        Err(invalid("page size must be positive and finite"))
    }
}

fn finite(a: &Affine) -> bool {
    a.as_coeffs().iter().all(|c| c.is_finite())
}

/// Inserts new top-level pages at the end of the document, returning their ids.
fn insert_pages(
    g: &mut SceneGraph,
    size: Size,
    count: usize,
    parent_page: Option<NodeId>,
    spread: Option<SpreadId>,
    is_parent: bool,
    x0: f64,
) -> Result<Vec<NodeId>> {
    let mut ids = Vec::with_capacity(count);
    for i in 0..count {
        let mut node = Node::new(
            if is_parent { "Parent page" } else { "Page" },
            NodeKind::Page { spread, parent_page, overrides: vec![] },
        );
        node.transform = Affine::translate((x0 + i as f64 * size.width, 0.0));
        if is_parent {
            node.a11y.role = Some(PARENT_PAGE_ROLE.into());
        }
        let at = g.get(g.root()).map_or(0, |r| r.children.len());
        let result = g.insert(g.root(), at, node).map_err(CommandError::from).and_then(|id| {
            put_override(g, id, lamina_layout::KEY_SIZE, Some(lamina_layout::encode_size(size)))
                .map(|_| id)
                .map_err(CommandError::from)
        });
        match result {
            Ok(id) => ids.push(id),
            Err(e) => {
                // Roll back so a failure leaves the graph untouched.
                for id in ids.into_iter().rev() {
                    let _ = g.remove(id);
                }
                return Err(e);
            }
        }
    }
    Ok(ids)
}

fn remove_pages(g: &mut SceneGraph, ids: &[NodeId]) -> Result<Vec<SubtreeData>> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids.iter().rev() {
        out.push(g.remove(*id)?.into());
    }
    out.reverse();
    Ok(out)
}

fn restore_pages(g: &mut SceneGraph, subs: &[SubtreeData]) -> Result<()> {
    for s in subs {
        g.restore(s.clone().into())?;
    }
    Ok(())
}

fn check_new_parent(g: &SceneGraph, parent: Option<NodeId>) -> Result<()> {
    match parent {
        Some(p) if !is_parent_page(g, p) => Err(LayoutError::NotAParentPage(p).into()),
        _ => Ok(()),
    }
}

// ---- AddPage -------------------------------------------------------------------------------

/// Adds one page, or one Parent Page, at the end of the document. With a `spread`, the page
/// joins that spread and sits right next to its last page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AddPage {
    pub size: Size,
    pub parent_page: Option<NodeId>,
    pub spread: Option<SpreadId>,
    pub is_parent: bool,
    ids: Vec<NodeId>,
    removed: Vec<SubtreeData>,
}

impl AddPage {
    pub fn new(size: Size, parent_page: Option<NodeId>, spread: Option<SpreadId>) -> Self {
        Self { size, parent_page, spread, is_parent: false, ids: vec![], removed: vec![] }
    }

    /// A Parent Page (master).
    pub fn parent_page(size: Size) -> Self {
        Self { is_parent: true, ..Self::new(size, None, None) }
    }

    /// Id of the new page once applied.
    pub fn page_id(&self) -> Option<NodeId> {
        self.ids.first().copied()
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for AddPage {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if !self.removed.is_empty() {
            restore_pages(g, &self.removed)?;
            self.removed.clear();
            return Ok(());
        }
        valid_size(self.size)?;
        check_new_parent(g, self.parent_page)?;
        if self.is_parent && (self.parent_page.is_some() || self.spread.is_some()) {
            return Err(invalid("a parent page has no parent and no spread"));
        }
        let x0 = match self.spread {
            Some(s) => {
                let sp = spreads(g).into_iter().find(|x| x.id == s).ok_or_else(|| invalid("spread does not exist"))?;
                if sp.pages.len() >= MAX_SPREAD_PAGES {
                    return Err(invalid("spread is full"));
                }
                sp.pages.last().and_then(|p| page_rect(g, *p)).map_or_else(|| next_page_origin(g), |r| r.x1)
            }
            None => next_page_origin(g),
        };
        self.ids = insert_pages(g, self.size, 1, self.parent_page, self.spread, self.is_parent, x0)?;
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        if self.ids.is_empty() {
            return Err(not_applied());
        }
        self.removed = remove_pages(g, &self.ids)?;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_ADD_PAGE, self)
    }
}

// ---- AddSpread -----------------------------------------------------------------------------

/// Adds a new spread of `pages` facing pages side by side (2 by default).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AddSpread {
    pub size: Size,
    pub pages: usize,
    pub parent_page: Option<NodeId>,
    ids: Vec<NodeId>,
    removed: Vec<SubtreeData>,
}

impl AddSpread {
    pub fn new(size: Size, parent_page: Option<NodeId>) -> Self {
        Self { size, pages: 2, parent_page, ids: vec![], removed: vec![] }
    }

    pub fn page_ids(&self) -> &[NodeId] {
        &self.ids
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for AddSpread {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if !self.removed.is_empty() {
            restore_pages(g, &self.removed)?;
            self.removed.clear();
            return Ok(());
        }
        valid_size(self.size)?;
        check_new_parent(g, self.parent_page)?;
        if self.pages == 0 || self.pages > MAX_SPREAD_PAGES {
            return Err(invalid("a spread holds between 1 and 8 pages"));
        }
        let spread = next_spread_id(g);
        let x0 = next_page_origin(g);
        self.ids = insert_pages(g, self.size, self.pages, self.parent_page, Some(spread), false, x0)?;
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        if self.ids.is_empty() {
            return Err(not_applied());
        }
        self.removed = remove_pages(g, &self.ids)?;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_ADD_SPREAD, self)
    }
}

// ---- SetParentPage -------------------------------------------------------------------------

/// Assigns (or with `None` removes) a page's Parent Page. Cycles are rejected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetParentPage {
    pub page: NodeId,
    pub parent: Option<NodeId>,
    old: Option<Option<NodeId>>,
}

impl SetParentPage {
    pub fn new(page: NodeId, parent: Option<NodeId>) -> Self {
        Self { page, parent, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn parent_slot(g: &mut SceneGraph, page: NodeId) -> Result<&mut Option<NodeId>> {
    match g.get_mut(page).map(|n| &mut n.kind) {
        Some(NodeKind::Page { parent_page, .. }) => Ok(parent_page),
        Some(_) => Err(LayoutError::NotAPage(page).into()),
        None => Err(CommandError::MissingNode(page)),
    }
}

impl Command for SetParentPage {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if g.get(self.page).is_none() {
            return Err(CommandError::MissingNode(self.page));
        }
        match self.parent {
            Some(p) => check_parent(g, self.page, p)?,
            None if !is_page(g, self.page) => return Err(LayoutError::NotAPage(self.page).into()),
            None => {}
        }
        self.old = Some(std::mem::replace(parent_slot(g, self.page)?, self.parent));
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.ok_or_else(not_applied)?;
        *parent_slot(g, self.page)? = old;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_PARENT_PAGE, self)
    }
}

// ---- OverrideParentItem --------------------------------------------------------------------

/// Overrides one Parent Page item on one page: moves it, hides it, or (with `None`) clears the
/// override. The override is keyed by the item's id, so it survives later edits to the item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverrideParentItem {
    pub page: NodeId,
    pub item: NodeId,
    pub over: Option<ItemOverride>,
    old: Option<Option<String>>,
}

impl OverrideParentItem {
    pub fn new(page: NodeId, item: NodeId, over: Option<ItemOverride>) -> Self {
        Self { page, item, over, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for OverrideParentItem {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if !is_page(g, self.page) {
            return Err(LayoutError::NotAPage(self.page).into());
        }
        let owner = g.get(self.item).and_then(|n| n.parent).ok_or(CommandError::MissingNode(self.item))?;
        if !parent_chain(g, self.page).contains(&owner) {
            return Err(invalid("item does not belong to a parent page of this page"));
        }
        if self.over.as_ref().is_some_and(|o| !finite(&o.transform)) {
            return Err(invalid("override transform must be finite"));
        }
        let value = self.over.as_ref().map(encode_item_override);
        self.old = Some(put_override(g, self.page, &item_key(self.item), value)?);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        put_override(g, self.page, &item_key(self.item), old)?;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_OVERRIDE_PARENT_ITEM, self)
    }
}

// ---- SetGrid -------------------------------------------------------------------------------

/// Sets a page's margins, columns, gutters and modular rows. `None` clears the page's own grid
/// so it inherits its Parent Page's. The grid must fit the page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetGrid {
    pub page: NodeId,
    pub grid: Option<Grid>,
    old: Option<Option<String>>,
}

impl SetGrid {
    pub fn new(page: NodeId, grid: Option<Grid>) -> Self {
        Self { page, grid, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetGrid {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if !is_page(g, self.page) {
            return Err(LayoutError::NotAPage(self.page).into());
        }
        if let Some(grid) = &self.grid {
            grid.validate(page_size(g, self.page)).map_err(|e| invalid(&e.to_string()))?;
        }
        let value = self.grid.as_ref().map(encode_grid);
        self.old = Some(put_override(g, self.page, KEY_GRID, value)?);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        put_override(g, self.page, KEY_GRID, old)?;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_GRID, self)
    }
}

// ---- SetSection ----------------------------------------------------------------------------

/// Starts (or with `None` ends) a section at a page: a number to restart at and a marker.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetSection {
    pub page: NodeId,
    pub start: Option<i64>,
    pub marker: Option<String>,
    old: Option<Option<String>>,
}

impl SetSection {
    /// Makes `page` begin a section. Use [`SetSection::clear`] to remove one.
    pub fn new(page: NodeId, start: Option<i64>, marker: impl Into<String>) -> Self {
        Self { page, start, marker: Some(marker.into()), old: None }
    }

    pub fn clear(page: NodeId) -> Self {
        Self { page, start: None, marker: None, old: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetSection {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if !is_page(g, self.page) || is_parent_page(g, self.page) {
            return Err(LayoutError::NotAPage(self.page).into());
        }
        let value = self.marker.as_ref().map(|m| encode_section(&Section { start: self.start, marker: m.clone() }));
        self.old = Some(put_override(g, self.page, KEY_SECTION, value)?);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let old = self.old.clone().ok_or_else(not_applied)?;
        put_override(g, self.page, KEY_SECTION, old)?;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_SECTION, self)
    }
}

// ---- SetBaselineGrid -----------------------------------------------------------------------

/// Sets (or with `None` removes) the document baseline grid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetBaselineGrid {
    pub grid: Option<BaselineGrid>,
    change: Option<BaselineChange>,
}

impl SetBaselineGrid {
    pub fn new(grid: Option<BaselineGrid>) -> Self {
        Self { grid, change: None }
    }

    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetBaselineGrid {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        self.change = Some(put_baseline_grid(g, self.grid)?);
        Ok(())
    }

    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let change = self.change.ok_or_else(not_applied)?;
        revert_baseline_grid(g, change)?;
        Ok(())
    }

    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_BASELINE_GRID, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deserialize_command, Document};
    use lamina_layout::{baseline_grid, resolve_pages, spreads as spreads_of, Margins};

    fn size() -> Size {
        Size::new(400.0, 600.0)
    }

    #[test]
    fn add_page_and_spread_are_undoable_with_stable_ids() {
        let mut d = Document::new();
        let before = d.graph.clone();
        let mut add = AddSpread::new(size(), None);
        add.apply(&mut d.graph).unwrap();
        let ids = add.page_ids().to_vec();
        assert_eq!(ids.len(), 2);
        let sp = spreads_of(&d.graph);
        assert_eq!(sp.len(), 1);
        let r = resolve_pages(&d.graph);
        assert_eq!(r[0].rect.x1, r[1].rect.x0);
        let mut one = AddPage::new(size(), None, Some(sp[0].id));
        one.apply(&mut d.graph).unwrap();
        assert_eq!(spreads_of(&d.graph)[0].pages.len(), 3);
        one.revert(&mut d.graph).unwrap();
        add.revert(&mut d.graph).unwrap();
        assert_eq!(d.graph.len(), before.len());
        add.apply(&mut d.graph).unwrap();
        assert!(ids.iter().all(|i| d.graph.contains(*i)));
        assert!(AddPage::new(Size::new(0.0, 5.0), None, None).apply(&mut d.graph).is_err());
        assert!(AddPage::new(size(), None, Some(SpreadId(999))).apply(&mut d.graph).is_err());
    }

    #[test]
    fn parent_page_cascade_override_and_cycle_rejection() {
        let mut d = Document::new();
        let mut m = AddPage::parent_page(size());
        m.apply(&mut d.graph).unwrap();
        let master = m.page_id().unwrap();
        let item = d.graph.insert(master, 0, Node::group("folio")).unwrap();
        let mut p = AddPage::new(size(), Some(master), None);
        p.apply(&mut d.graph).unwrap();
        let page = p.page_id().unwrap();
        assert_eq!(resolve_pages(&d.graph).len(), 1);
        assert!(resolve_pages(&d.graph)[0].content.items.iter().any(|i| i.source == item));

        let ov = ItemOverride { transform: Affine::translate((7.0, 0.0)), hidden: false };
        let mut o = OverrideParentItem::new(page, item, Some(ov));
        o.apply(&mut d.graph).unwrap();
        assert_eq!(resolve_pages(&d.graph)[0].content.items[0].transform.translation().x, 7.0);
        o.revert(&mut d.graph).unwrap();
        assert_eq!(resolve_pages(&d.graph)[0].content.items[0].transform.translation().x, 0.0);

        // An item that is not on a parent page of this page is rejected.
        let own = d.graph.insert(page, 0, Node::group("own")).unwrap();
        assert!(OverrideParentItem::new(page, own, Some(ov)).apply(&mut d.graph).is_err());

        assert!(SetParentPage::new(master, Some(master)).apply(&mut d.graph).is_err());
        let mut clear = SetParentPage::new(page, None);
        clear.apply(&mut d.graph).unwrap();
        assert!(resolve_pages(&d.graph)[0].content.items.iter().all(|i| !i.from_parent));
        clear.revert(&mut d.graph).unwrap();
        assert!(resolve_pages(&d.graph)[0].content.items.iter().any(|i| i.from_parent));
    }

    #[test]
    fn grid_section_and_baseline_commands_round_trip_through_history() {
        let mut d = Document::new();
        let mut p = AddPage::new(size(), None, None);
        p.apply(&mut d.graph).unwrap();
        let page = p.page_id().unwrap();

        let grid = Grid { margins: Margins::uniform(20.0), columns: 3, gutter: 10.0, rows: 2, row_gutter: 8.0 };
        d.execute(Box::new(SetGrid::new(page, Some(grid)))).unwrap();
        assert_eq!(resolve_pages(&d.graph)[0].content.grid, grid);
        assert!(d.execute(Box::new(SetGrid::new(page, Some(Grid { columns: 0, ..grid })))).is_err());

        d.execute(Box::new(SetSection::new(page, Some(5), "Intro"))).unwrap();
        assert_eq!(resolve_pages(&d.graph)[0].number, 5);

        let b = BaselineGrid { offset: 2.0, spacing: 12.0 };
        d.execute(Box::new(SetBaselineGrid::new(Some(b)))).unwrap();
        assert_eq!(baseline_grid(&d.graph), Some(b));
        assert!(d.execute(Box::new(SetBaselineGrid::new(Some(BaselineGrid { offset: 0.0, spacing: 0.0 })))).is_err());

        for rec in d.history.done().iter().map(|c| c.serialize()) {
            assert!(deserialize_command(&rec).is_ok());
        }
        d.undo().unwrap();
        assert_eq!(baseline_grid(&d.graph), None);
        d.undo().unwrap();
        assert_eq!(resolve_pages(&d.graph)[0].number, 1);
        d.undo().unwrap();
        assert_eq!(resolve_pages(&d.graph)[0].content.grid, Grid::default());
        d.redo().unwrap();
        d.redo().unwrap();
        d.redo().unwrap();
        assert_eq!(baseline_grid(&d.graph), Some(b));
    }
}
