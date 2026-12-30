//! Auto-layout bridge (Req 41): reads and edits the layout of a frame, the sizing, absolute
//! position and z-index of a child. The renderer solves the layout on every built frame, so no
//! cached result has to be invalidated after an edit.

use lamina_doc::{SetAbsolute, SetAutoLayout, SetChildSizing, SetZIndex};
use lamina_layout::solve_tree;
use lamina_scene::{
    AbsolutePin, AutoLayout, AxisSizing, LayoutAlign, LayoutDirection, LayoutItem, NodeId, NodeKind, Padding, Pin, PinMode,
    Sizing, Track,
};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, NodeIdDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum LayoutDirectionDto {
    Horizontal,
    Vertical,
    Grid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum LayoutAlignDto {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum SizingModeDto {
    Fixed,
    Hug,
    Fill,
}

/// Sizing of one axis. `fixed` is used when the mode is Fixed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AxisSizingDto {
    pub mode: SizingModeDto,
    pub fixed: f64,
    pub min: f64,
    pub max: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TrackKindDto {
    Fixed,
    Fr,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TrackDto {
    pub kind: TrackKindDto,
    pub value: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AutoLayoutDto {
    pub direction: LayoutDirectionDto,
    pub gap: f64,
    pub padding_top: f64,
    pub padding_right: f64,
    pub padding_bottom: f64,
    pub padding_left: f64,
    pub wrap: bool,
    pub row_gap: Option<f64>,
    pub column_gap: Option<f64>,
    pub main_align: LayoutAlignDto,
    pub cross_align: LayoutAlignDto,
    pub space_between: bool,
    pub columns: Vec<TrackDto>,
    pub rows: Vec<TrackDto>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AbsolutePinDto {
    pub left: Option<f64>,
    pub right: Option<f64>,
    pub top: Option<f64>,
    pub bottom: Option<f64>,
}

/// Zero-based grid cell of a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GridCellDto {
    pub row: u32,
    pub column: u32,
    pub row_span: u32,
    pub column_span: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PinModeDto {
    Start,
    End,
    Center,
    Stretch,
    Scale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PinModesDto {
    pub horizontal: PinModeDto,
    pub vertical: PinModeDto,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ChildLayoutDto {
    pub width: AxisSizingDto,
    pub height: AxisSizingDto,
    pub absolute: Option<AbsolutePinDto>,
    pub z_index: i32,
    pub cell: GridCellDto,
    pub pin: Option<PinModesDto>,
}

/// Everything the auto-layout inspector shows for one node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AutoLayoutInfoDto {
    pub id: NodeIdDto,
    pub is_frame: bool,
    /// The frame's own auto-layout, if it has one.
    pub layout: Option<AutoLayoutDto>,
    /// The solved layout could not satisfy the constraints and used minimum sizes (Req 41.8).
    pub overflow: bool,
    /// The parent is a frame with auto-layout, so the child settings apply.
    pub parent_auto: bool,
    pub parent_grid: bool,
    pub child: ChildLayoutDto,
}

pub(super) fn pin_out(p: Pin) -> PinModesDto {
    let m = |m: PinMode| match m {
        PinMode::Start => PinModeDto::Start,
        PinMode::End => PinModeDto::End,
        PinMode::Center => PinModeDto::Center,
        PinMode::Stretch => PinModeDto::Stretch,
        PinMode::Scale => PinModeDto::Scale,
    };
    PinModesDto { horizontal: m(p.horizontal), vertical: m(p.vertical) }
}

pub(super) fn pin_in(p: PinModesDto) -> Pin {
    let m = |m: PinModeDto| match m {
        PinModeDto::Start => PinMode::Start,
        PinModeDto::End => PinMode::End,
        PinModeDto::Center => PinMode::Center,
        PinModeDto::Stretch => PinMode::Stretch,
        PinModeDto::Scale => PinMode::Scale,
    };
    Pin { horizontal: m(p.horizontal), vertical: m(p.vertical) }
}

fn axis_out(a: AxisSizing) -> AxisSizingDto {
    let (mode, fixed) = match a.mode {
        Sizing::Fixed(n) => (SizingModeDto::Fixed, n),
        Sizing::Hug => (SizingModeDto::Hug, 0.0),
        Sizing::Fill => (SizingModeDto::Fill, 0.0),
    };
    AxisSizingDto { mode, fixed, min: a.min, max: a.max }
}

fn axis_in(a: AxisSizingDto) -> AxisSizing {
    let mode = match a.mode {
        SizingModeDto::Fixed => Sizing::Fixed(a.fixed),
        SizingModeDto::Hug => Sizing::Hug,
        SizingModeDto::Fill => Sizing::Fill,
    };
    AxisSizing { mode, min: a.min, max: a.max }
}

fn align_out(a: LayoutAlign) -> LayoutAlignDto {
    match a {
        LayoutAlign::Start => LayoutAlignDto::Start,
        LayoutAlign::Center => LayoutAlignDto::Center,
        LayoutAlign::End => LayoutAlignDto::End,
    }
}

fn align_in(a: LayoutAlignDto) -> LayoutAlign {
    match a {
        LayoutAlignDto::Start => LayoutAlign::Start,
        LayoutAlignDto::Center => LayoutAlign::Center,
        LayoutAlignDto::End => LayoutAlign::End,
    }
}

fn track_out(t: &Track) -> TrackDto {
    match *t {
        Track::Fixed(v) => TrackDto { kind: TrackKindDto::Fixed, value: v },
        Track::Fr(v) => TrackDto { kind: TrackKindDto::Fr, value: v },
        Track::Auto => TrackDto { kind: TrackKindDto::Auto, value: 0.0 },
    }
}

fn track_in(t: &TrackDto) -> Track {
    match t.kind {
        TrackKindDto::Fixed => Track::Fixed(t.value),
        TrackKindDto::Fr => Track::Fr(t.value),
        TrackKindDto::Auto => Track::Auto,
    }
}

fn layout_out(l: &AutoLayout) -> AutoLayoutDto {
    let p = l.pad();
    AutoLayoutDto {
        direction: match l.direction {
            LayoutDirection::Horizontal => LayoutDirectionDto::Horizontal,
            LayoutDirection::Vertical => LayoutDirectionDto::Vertical,
            LayoutDirection::Grid => LayoutDirectionDto::Grid,
        },
        gap: l.gap,
        padding_top: p.top,
        padding_right: p.right,
        padding_bottom: p.bottom,
        padding_left: p.left,
        wrap: l.wrap,
        row_gap: l.row_gap,
        column_gap: l.column_gap,
        main_align: align_out(l.main_align),
        cross_align: align_out(l.cross_align),
        space_between: l.space_between,
        columns: l.columns.iter().map(track_out).collect(),
        rows: l.rows.iter().map(track_out).collect(),
    }
}

fn layout_in(l: &AutoLayoutDto) -> AutoLayout {
    let (t, r, b, le) = (l.padding_top, l.padding_right, l.padding_bottom, l.padding_left);
    let uniform = t == r && r == b && b == le;
    AutoLayout {
        direction: match l.direction {
            LayoutDirectionDto::Horizontal => LayoutDirection::Horizontal,
            LayoutDirectionDto::Vertical => LayoutDirection::Vertical,
            LayoutDirectionDto::Grid => LayoutDirection::Grid,
        },
        gap: l.gap,
        padding: if uniform { t } else { 0.0 },
        wrap: l.wrap,
        padding_sides: if uniform { None } else { Some(Padding { top: t, right: r, bottom: b, left: le }) },
        row_gap: l.row_gap,
        column_gap: l.column_gap,
        main_align: align_in(l.main_align),
        cross_align: align_in(l.cross_align),
        space_between: l.space_between,
        columns: l.columns.iter().map(track_in).collect(),
        rows: l.rows.iter().map(track_in).collect(),
    }
}

fn child_out(li: &LayoutItem) -> ChildLayoutDto {
    let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    ChildLayoutDto {
        width: axis_out(li.width),
        height: axis_out(li.height),
        absolute: li.absolute.map(|a| AbsolutePinDto { left: a.left, right: a.right, top: a.top, bottom: a.bottom }),
        z_index: li.z_index,
        cell: GridCellDto { row: n(li.row), column: n(li.column), row_span: n(li.row_span), column_span: n(li.column_span) },
        pin: li.pin.map(pin_out),
    }
}

impl AppCore {
    pub(super) fn ux_node(&self, id: NodeIdDto) -> Result<NodeId> {
        let nid = node_id_in(id);
        if self.doc.graph.get(nid).is_some() {
            Ok(nid)
        } else {
            Err(BridgeError::invalid("the node does not exist"))
        }
    }

    fn ux_is_auto(&self, id: NodeId) -> bool {
        matches!(self.doc.graph.get(id).map(|n| &n.kind), Some(NodeKind::Frame { layout: Some(_), .. }))
    }

    /// The layout settings of a node, plus whether the solved layout overflows.
    pub fn autolayout_get(&self, id: NodeIdDto) -> Result<AutoLayoutInfoDto> {
        let nid = self.ux_node(id)?;
        let g = &self.doc.graph;
        let node = g.get(nid).ok_or_else(|| BridgeError::invalid("the node does not exist"))?;
        let layout = match &node.kind {
            NodeKind::Frame { layout: Some(l), .. } => Some(layout_out(l)),
            _ => None,
        };
        let parent = node.parent.filter(|p| self.ux_is_auto(*p));
        // Solve from the outermost auto-layout frame so a nested frame gets the size its parent gives it.
        let mut top = nid;
        while let Some(p) = g.get(top).and_then(|n| n.parent).filter(|p| self.ux_is_auto(*p)) {
            top = p;
        }
        let overflow = self.ux_is_auto(top) && solve_tree(g, top).get(&nid).is_some_and(|l| l.overflow);
        let parent_grid = parent.is_some_and(|p| {
            matches!(g.get(p).map(|n| &n.kind), Some(NodeKind::Frame { layout: Some(l), .. }) if l.direction == LayoutDirection::Grid)
        });
        Ok(AutoLayoutInfoDto {
            id,
            is_frame: matches!(node.kind, NodeKind::Frame { .. }),
            layout,
            overflow,
            parent_auto: parent.is_some(),
            parent_grid,
            child: child_out(&node.layout_item),
        })
    }

    /// Sets the auto-layout of a frame, or removes it with `None`.
    pub fn autolayout_set(&mut self, id: NodeIdDto, layout: Option<AutoLayoutDto>) -> Result<()> {
        let nid = self.ux_node(id)?;
        self.run_edit(Box::new(SetAutoLayout::new(nid, layout.as_ref().map(layout_in))))
    }

    /// Sets a child's width and height sizing and, for a grid parent, its cell.
    pub fn child_sizing_set(&mut self, id: NodeIdDto, width: AxisSizingDto, height: AxisSizingDto, cell: Option<GridCellDto>) -> Result<()> {
        let nid = self.ux_node(id)?;
        let cell = cell.map(|c| (c.row as usize, c.column as usize, c.row_span as usize, c.column_span as usize));
        self.run_edit(Box::new(SetChildSizing::new(nid, axis_in(width), axis_in(height), cell)))
    }

    /// Takes a child out of the flow and pins it to its frame, or puts it back with `None`.
    pub fn absolute_set(&mut self, id: NodeIdDto, pin: Option<AbsolutePinDto>) -> Result<()> {
        let nid = self.ux_node(id)?;
        let pin = pin.map(|p| AbsolutePin { left: p.left, right: p.right, top: p.top, bottom: p.bottom });
        self.run_edit(Box::new(SetAbsolute::new(nid, pin)))
    }

    pub fn z_index_set(&mut self, id: NodeIdDto, z_index: i32) -> Result<()> {
        let nid = self.ux_node(id)?;
        self.run_edit(Box::new(SetZIndex::new(nid, z_index)))
    }

    /// The frame ids that were passed in, as bridge ids (used by tests and callers that list frames).
    #[cfg(test)]
    pub(super) fn ux_first_artboard(&self) -> NodeId {
        self.doc.graph.get(self.doc.graph.root()).map(|r| r.children[0]).unwrap_or(NodeId(0))
    }

    #[cfg(test)]
    pub(super) fn ux_new_frame(&mut self, parent: NodeId, w: f64, h: f64) -> NodeIdDto {
        use crate::dto::node_id_out;
        use lamina_doc::InsertNode;
        use lamina_scene::kurbo::Size;
        use lamina_scene::Node;
        let index = self.doc.graph.get(parent).map_or(0, |n| n.children.len());
        let node = Node::new("Frame", NodeKind::Frame { size: Size::new(w, h), clip: false, constraints: None, layout: None });
        let (probe, out) = super::model::Probe::new(InsertNode::new(parent, index, node), InsertNode::inserted_id);
        self.run_edit(Box::new(probe)).expect("insert frame");
        node_id_out(super::model::take(&out).flatten().expect("id")).expect("id fits")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_round_trips_and_overflow_is_reported() {
        let mut c = AppCore::new();
        let ab = c.ux_first_artboard();
        let frame = c.ux_new_frame(ab, 100.0, 40.0);
        let child = c.ux_new_frame(node_id_in(frame), 60.0, 20.0);
        let child2 = c.ux_new_frame(node_id_in(frame), 60.0, 20.0);
        let info = c.autolayout_get(frame).unwrap();
        assert!(info.is_frame && info.layout.is_none() && !info.parent_auto);

        let mut dto = AutoLayoutDto {
            direction: LayoutDirectionDto::Horizontal,
            gap: 8.0,
            padding_top: 1.0,
            padding_right: 2.0,
            padding_bottom: 3.0,
            padding_left: 4.0,
            wrap: false,
            row_gap: None,
            column_gap: Some(5.0),
            main_align: LayoutAlignDto::Center,
            cross_align: LayoutAlignDto::End,
            space_between: false,
            columns: vec![],
            rows: vec![],
        };
        c.autolayout_set(frame, Some(dto.clone())).unwrap();
        assert_eq!(c.autolayout_get(frame).unwrap().layout, Some(dto.clone()));
        assert!(c.autolayout_get(child).unwrap().parent_auto);

        // Two fixed 60 px children cannot fit into 100 px: the frame overflows.
        let fixed = |v| AxisSizingDto { mode: SizingModeDto::Fixed, fixed: v, min: 0.0, max: None };
        c.child_sizing_set(child, fixed(60.0), fixed(20.0), None).unwrap();
        c.child_sizing_set(child2, fixed(60.0), fixed(20.0), None).unwrap();
        assert!(c.autolayout_get(frame).unwrap().overflow);

        c.absolute_set(child2, Some(AbsolutePinDto { left: Some(0.0), right: None, top: Some(0.0), bottom: None })).unwrap();
        assert!(!c.autolayout_get(frame).unwrap().overflow, "an absolute child leaves the flow");
        c.z_index_set(child2, 3).unwrap();
        assert_eq!(c.autolayout_get(child2).unwrap().child.z_index, 3);

        dto.gap = -1.0;
        assert!(c.autolayout_set(frame, Some(dto)).is_err());
        c.autolayout_set(frame, None).unwrap();
        assert!(c.autolayout_get(frame).unwrap().layout.is_none());
        c.undo().unwrap();
        assert!(c.autolayout_get(frame).unwrap().layout.is_some());
    }
}
