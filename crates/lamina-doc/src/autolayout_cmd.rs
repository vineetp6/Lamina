//! Auto-layout edits (Req 41): the frame's layout settings, a child's sizing, absolute
//! positioning and z-index. Each is one undoable [`Command`]. Resolved rectangles are derived
//! and never stored.

use lamina_scene::{AbsolutePin, AutoLayout, AxisSizing, LayoutItem, NodeId, NodeKind, OverflowMode, PositionMode, SceneGraph, Sizing, Track};
use serde::{Deserialize, Serialize};

use crate::commands::{decode, encode};
use crate::{Command, CommandError, CommandRecord, Result};

pub const KIND_SET_AUTO_LAYOUT: u16 = 710;
pub const KIND_SET_CHILD_SIZING: u16 = 711;
pub const KIND_SET_ABSOLUTE: u16 = 712;
pub const KIND_SET_Z_INDEX: u16 = 713;
pub const KIND_SET_PLAY_BEHAVIOR: u16 = 714;

fn invalid<T>(msg: &str) -> Result<T> {
    Err(CommandError::Invalid(msg.into()))
}

fn ok_len(v: f64) -> bool {
    v.is_finite() && v >= 0.0
}

fn check_axis(a: &AxisSizing) -> Result<()> {
    let fixed = if let Sizing::Fixed(n) = a.mode { ok_len(n) } else { true };
    if !fixed || !ok_len(a.min) || a.max.is_some_and(|m| !ok_len(m) || m < a.min) {
        return invalid("sizing must be finite and non-negative, with max >= min");
    }
    Ok(())
}

fn check_layout(l: &AutoLayout) -> Result<()> {
    let p = l.pad();
    let nums = [l.gap, l.padding, p.top, p.right, p.bottom, p.left, l.row_gap(), l.column_gap()];
    if !nums.iter().all(|v| ok_len(*v)) {
        return invalid("gap and padding must be finite and non-negative");
    }
    let tracks_ok = l.columns.iter().chain(&l.rows).all(|t| match t {
        Track::Fixed(n) => ok_len(*n),
        Track::Fr(f) => f.is_finite() && *f > 0.0,
        Track::Auto => true,
    });
    if !tracks_ok {
        return invalid("grid tracks must be finite; fr factors must be positive");
    }
    Ok(())
}

fn item(g: &mut SceneGraph, id: NodeId) -> Result<&mut LayoutItem> {
    let node = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    Ok(&mut node.layout_item)
}

fn not_applied<T>() -> Result<T> {
    invalid("command has not been applied")
}

/// Sets (or with `None` removes) the auto-layout of a Frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetAutoLayout {
    pub id: NodeId,
    pub layout: Option<AutoLayout>,
    old: Option<Option<AutoLayout>>,
}

impl SetAutoLayout {
    pub fn new(id: NodeId, layout: Option<AutoLayout>) -> Self {
        Self { id, layout, old: None }
    }
    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

fn frame_layout(g: &mut SceneGraph, id: NodeId) -> Result<&mut Option<AutoLayout>> {
    let node = g.get_mut(id).ok_or(CommandError::MissingNode(id))?;
    match &mut node.kind {
        NodeKind::Frame { layout, .. } => Ok(layout),
        _ => invalid("node is not a frame"),
    }
}

impl Command for SetAutoLayout {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(l) = &self.layout {
            check_layout(l)?;
        }
        let slot = frame_layout(g, self.id)?;
        self.old = Some(std::mem::replace(slot, self.layout.clone()));
        Ok(())
    }
    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let Some(old) = self.old.clone() else { return not_applied() };
        *frame_layout(g, self.id)? = old;
        Ok(())
    }
    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_AUTO_LAYOUT, self)
    }
}

/// Grid cell of a child: row, column, row span, column span (zero-based, spans at least 1).
pub type GridCell = (usize, usize, usize, usize);

/// Sets a child's width and height sizing and, optionally, its grid cell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetChildSizing {
    pub id: NodeId,
    pub width: AxisSizing,
    pub height: AxisSizing,
    pub cell: Option<GridCell>,
    old: Option<LayoutItem>,
}

impl SetChildSizing {
    pub fn new(id: NodeId, width: AxisSizing, height: AxisSizing, cell: Option<GridCell>) -> Self {
        Self { id, width, height, cell, old: None }
    }
    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetChildSizing {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        check_axis(&self.width)?;
        check_axis(&self.height)?;
        if self.cell.is_some_and(|c| c.2 == 0 || c.3 == 0) {
            return invalid("grid spans must be at least 1");
        }
        let it = item(g, self.id)?;
        self.old = Some(it.clone());
        it.width = self.width;
        it.height = self.height;
        if let Some((row, column, row_span, column_span)) = self.cell {
            (it.row, it.column, it.row_span, it.column_span) = (row, column, row_span, column_span);
        }
        Ok(())
    }
    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let Some(old) = self.old.clone() else { return not_applied() };
        *item(g, self.id)? = old;
        Ok(())
    }
    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_CHILD_SIZING, self)
    }
}

/// Takes a child out of the flow and pins it to its frame, or with `None` puts it back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetAbsolute {
    pub id: NodeId,
    pub pin: Option<AbsolutePin>,
    old: Option<Option<AbsolutePin>>,
}

impl SetAbsolute {
    pub fn new(id: NodeId, pin: Option<AbsolutePin>) -> Self {
        Self { id, pin, old: None }
    }
    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetAbsolute {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(p) = &self.pin {
            if ![p.left, p.right, p.top, p.bottom].iter().flatten().all(|v| v.is_finite()) {
                return invalid("pins must be finite");
            }
        }
        let it = item(g, self.id)?;
        self.old = Some(std::mem::replace(&mut it.absolute, self.pin));
        Ok(())
    }
    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let Some(old) = self.old else { return not_applied() };
        item(g, self.id)?.absolute = old;
        Ok(())
    }
    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_ABSOLUTE, self)
    }
}

/// Sets a child's z-index.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetZIndex {
    pub id: NodeId,
    pub z_index: i32,
    old: Option<i32>,
}

impl SetZIndex {
    pub fn new(id: NodeId, z_index: i32) -> Self {
        Self { id, z_index, old: None }
    }
    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetZIndex {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        let it = item(g, self.id)?;
        self.old = Some(std::mem::replace(&mut it.z_index, self.z_index));
        Ok(())
    }
    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let Some(old) = self.old else { return not_applied() };
        item(g, self.id)?.z_index = old;
        Ok(())
    }
    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_Z_INDEX, self)
    }
}

/// Play Mode behaviour of a node (Req 48.2): how a frame scrolls, and whether the node is
/// static, sticky or fixed, with the insets sticky and fixed nodes keep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetPlayBehavior {
    pub id: NodeId,
    pub overflow: OverflowMode,
    pub position: PositionMode,
    pub inset: Option<AbsolutePin>,
    old: Option<(OverflowMode, PositionMode, Option<AbsolutePin>)>,
}

impl SetPlayBehavior {
    pub fn new(id: NodeId, overflow: OverflowMode, position: PositionMode, inset: Option<AbsolutePin>) -> Self {
        Self { id, overflow, position, inset, old: None }
    }
    pub(crate) fn from_record(rec: &CommandRecord) -> Result<Self> {
        decode(rec)
    }
}

impl Command for SetPlayBehavior {
    fn apply(&mut self, g: &mut SceneGraph) -> Result<()> {
        if let Some(p) = &self.inset {
            if ![p.left, p.right, p.top, p.bottom].iter().flatten().all(|v| v.is_finite()) {
                return invalid("insets must be finite");
            }
        }
        let it = item(g, self.id)?;
        self.old = Some((it.overflow, it.position, it.inset));
        (it.overflow, it.position, it.inset) = (self.overflow, self.position, self.inset);
        Ok(())
    }
    fn revert(&mut self, g: &mut SceneGraph) -> Result<()> {
        let Some((overflow, position, inset)) = self.old else { return not_applied() };
        let it = item(g, self.id)?;
        (it.overflow, it.position, it.inset) = (overflow, position, inset);
        Ok(())
    }
    fn serialize(&self) -> CommandRecord {
        encode(KIND_SET_PLAY_BEHAVIOR, self)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use lamina_scene::kurbo::Size;
    use lamina_scene::{LayoutDirection, Node};

    fn doc() -> (Document, NodeId, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let kind = NodeKind::Frame { size: Size::new(50.0, 50.0), clip: false, constraints: None, layout: None };
        let f = d.graph.insert(board, 0, Node::new("f", kind)).unwrap();
        let c = d.graph.insert(f, 0, Node::group("c")).unwrap();
        (d, f, c)
    }

    #[test]
    fn commands_undo_redo_and_round_trip() {
        let (mut d, f, c) = doc();
        let al = AutoLayout { gap: 4.0, direction: LayoutDirection::Grid, columns: vec![Track::Fr(1.0), Track::Auto], ..Default::default() };
        d.execute(Box::new(SetAutoLayout::new(f, Some(al.clone())))).unwrap();
        d.execute(Box::new(SetChildSizing::new(c, AxisSizing::new(Sizing::Fill), AxisSizing::new(Sizing::Fixed(9.0)), Some((1, 2, 1, 3))))).unwrap();
        let pin = AbsolutePin { left: Some(1.0), ..Default::default() };
        d.execute(Box::new(SetAbsolute::new(c, Some(pin)))).unwrap();
        d.execute(Box::new(SetZIndex::new(c, 7))).unwrap();
        let it = d.graph.get(c).unwrap().layout_item.clone();
        assert_eq!((it.z_index, it.absolute, it.column_span, it.height.mode), (7, Some(pin), 3, Sizing::Fixed(9.0)));
        for rec in d.history.done().iter().map(|c| c.serialize()) {
            assert!(crate::deserialize_command(&rec).is_ok());
        }
        for _ in 0..4 {
            d.undo().unwrap();
        }
        assert_eq!(d.graph.get(c).unwrap().layout_item, LayoutItem::default());
        assert!(matches!(d.graph.get(f).unwrap().kind, NodeKind::Frame { layout: None, .. }));
        d.redo().unwrap();
        assert!(matches!(&d.graph.get(f).unwrap().kind, NodeKind::Frame { layout: Some(l), .. } if *l == al));
    }

    #[test]
    fn invalid_input_is_rejected() {
        let (mut d, f, c) = doc();
        assert!(SetAutoLayout::new(c, Some(AutoLayout::default())).apply(&mut d.graph).is_err());
        let bad = AutoLayout { gap: -1.0, ..Default::default() };
        assert!(SetAutoLayout::new(f, Some(bad)).apply(&mut d.graph).is_err());
        let bad_axis = AxisSizing { mode: Sizing::Hug, min: 5.0, max: Some(1.0) };
        assert!(SetChildSizing::new(c, bad_axis, AxisSizing::default(), None).apply(&mut d.graph).is_err());
        assert!(SetChildSizing::new(c, AxisSizing::default(), AxisSizing::default(), Some((0, 0, 0, 1))).apply(&mut d.graph).is_err());
        assert!(SetZIndex::new(NodeId(999), 1).apply(&mut d.graph).is_err());
        let nan = AbsolutePin { top: Some(f64::NAN), ..Default::default() };
        assert!(SetPlayBehavior::new(c, OverflowMode::Visible, PositionMode::Fixed, Some(nan)).apply(&mut d.graph).is_err());
    }

    #[test]
    fn play_behavior_undoes_and_round_trips() {
        let (mut d, f, _) = doc();
        let inset = AbsolutePin { top: Some(8.0), ..Default::default() };
        d.execute(Box::new(SetPlayBehavior::new(f, OverflowMode::ScrollY, PositionMode::Sticky, Some(inset)))).unwrap();
        let it = d.graph.get(f).unwrap().layout_item.clone();
        assert_eq!((it.overflow, it.position, it.inset), (OverflowMode::ScrollY, PositionMode::Sticky, Some(inset)));
        let rec = d.history.done()[0].serialize();
        assert!(crate::deserialize_command(&rec).is_ok());
        d.undo().unwrap();
        assert_eq!(d.graph.get(f).unwrap().layout_item, LayoutItem::default());
    }
}
