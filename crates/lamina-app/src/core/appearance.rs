//! Appearance Stack bridge (Req 12): read and edit a node's ordered fills and strokes, reorder
//! them, Offset Path (with preview) and Expand Appearance. Every edit is one history step.
//!
//! This is a child module of `core` so it can use `AppCore`'s private state.

use lamina_doc::{
    expand_appearance_command, offset_path_command, offset_subpaths, Command, Composite, ReorderAppearanceItem,
    SetAppearance, SetStyle,
};
use lamina_scene::lamina_geom::stroke::{Arrowhead, StrokeAlign};
use lamina_scene::lamina_geom::{kurbo::Shape as _, to_bez_path};
use lamina_scene::{effective_items, AppearanceItem, AppearanceStroke, Join, NodeKind};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::AppCore;
use crate::dto::{node_id_in, FillDto, JoinDto, NodeIdDto, StrokeDto};
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

/// Most dash entries accepted for one stroke.
const MAX_DASHES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum StrokeAlignDto {
    Centre,
    Inside,
    Outside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ArrowheadDto {
    None,
    Triangle,
    Diamond,
    Circle,
}

impl From<StrokeAlign> for StrokeAlignDto {
    fn from(a: StrokeAlign) -> Self {
        match a {
            StrokeAlign::Centre => Self::Centre,
            StrokeAlign::Inside => Self::Inside,
            StrokeAlign::Outside => Self::Outside,
        }
    }
}

impl From<StrokeAlignDto> for StrokeAlign {
    fn from(a: StrokeAlignDto) -> Self {
        match a {
            StrokeAlignDto::Centre => Self::Centre,
            StrokeAlignDto::Inside => Self::Inside,
            StrokeAlignDto::Outside => Self::Outside,
        }
    }
}

impl From<Arrowhead> for ArrowheadDto {
    fn from(a: Arrowhead) -> Self {
        match a {
            Arrowhead::None => Self::None,
            Arrowhead::Triangle => Self::Triangle,
            Arrowhead::Diamond => Self::Diamond,
            Arrowhead::Circle => Self::Circle,
        }
    }
}

impl From<ArrowheadDto> for Arrowhead {
    fn from(a: ArrowheadDto) -> Self {
        match a {
            ArrowheadDto::None => Self::None,
            ArrowheadDto::Triangle => Self::Triangle,
            ArrowheadDto::Diamond => Self::Diamond,
            ArrowheadDto::Circle => Self::Circle,
        }
    }
}

/// A stroke in the stack: the basic stroke plus alignment, dashes and arrowheads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct StrokeItemDto {
    pub stroke: StrokeDto,
    pub align: StrokeAlignDto,
    /// Alternating dash and gap lengths. Empty means solid.
    pub dashes: Vec<f64>,
    pub dash_offset: f64,
    pub start_arrow: ArrowheadDto,
    pub end_arrow: ArrowheadDto,
}

/// One fill or stroke of the stack, bottom first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind")]
pub enum AppearanceItemDto {
    Fill { fill: FillDto },
    Stroke { stroke: StrokeItemDto },
}

/// The paint items a node is drawn with, bottom first. A node that only has the legacy fill
/// and stroke reports them as items. `styled` is false for nodes that cannot have paint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AppearanceDto {
    pub styled: bool,
    pub items: Vec<AppearanceItemDto>,
}

/// Offset Path preview: SVG path data in world coordinates and its bounds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct OffsetPreviewDto {
    pub d: String,
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

fn item_out(i: &AppearanceItem) -> AppearanceItemDto {
    match i {
        AppearanceItem::Fill(f) => AppearanceItemDto::Fill { fill: (*f).into() },
        AppearanceItem::Stroke(s) => AppearanceItemDto::Stroke {
            stroke: StrokeItemDto {
                stroke: s.stroke.into(),
                align: s.align.into(),
                dashes: s.dashes.clone(),
                dash_offset: s.dash_offset,
                start_arrow: s.start_arrow.into(),
                end_arrow: s.end_arrow.into(),
            },
        },
    }
}

fn item_in(i: &AppearanceItemDto) -> Result<AppearanceItem> {
    Ok(match i {
        AppearanceItemDto::Fill { fill } => AppearanceItem::Fill(fill.into_fill()?),
        AppearanceItemDto::Stroke { stroke } => {
            if stroke.dashes.len() > MAX_DASHES
                || !stroke.dashes.iter().all(|d| d.is_finite() && *d >= 0.0)
                || !stroke.dash_offset.is_finite()
            {
                return Err(BridgeError::invalid(format!(
                    "dashes must be at most {MAX_DASHES} finite, non-negative numbers and the dash offset finite"
                )));
            }
            let mut s = AppearanceStroke::new(stroke.stroke.into_stroke()?);
            s.align = stroke.align.into();
            s.dashes = stroke.dashes.clone();
            s.dash_offset = stroke.dash_offset;
            s.start_arrow = stroke.start_arrow.into();
            s.end_arrow = stroke.end_arrow.into();
            AppearanceItem::Stroke(s)
        }
    })
}

fn join_in(j: JoinDto) -> Join {
    match j {
        JoinDto::Miter => Join::Miter,
        JoinDto::Round => Join::Round,
        JoinDto::Bevel => Join::Bevel,
    }
}

impl AppCore {
    fn vector_path_node(&self, id: NodeIdDto) -> Result<(lamina_scene::NodeId, &lamina_scene::Node)> {
        let id = node_id_in(id);
        let node = self.doc.graph.get(id).ok_or_else(|| BridgeError::invalid(format!("node {} does not exist", id.0)))?;
        if matches!(node.kind, NodeKind::VectorPath { .. }) {
            Ok((id, node))
        } else {
            Err(BridgeError::invalid("only vector paths have an appearance stack"))
        }
    }

    /// Commands that move the legacy fill and stroke into the stack, when the node still uses
    /// them. Empty when the stack already has paint.
    fn materialize_legacy(&self, id: lamina_scene::NodeId, node: &lamina_scene::Node) -> Vec<Box<dyn Command>> {
        let NodeKind::VectorPath { fill, stroke, .. } = &node.kind else { return Vec::new() };
        if node.appearance.has_paint() || (fill.is_none() && stroke.is_none()) {
            return Vec::new();
        }
        let mut a = node.appearance.clone();
        a.set_items(effective_items(*fill, *stroke, &node.appearance));
        vec![Box::new(SetAppearance::new(id, a)), Box::new(SetStyle::new(id, None, None))]
    }

    fn run(&mut self, cmd: Box<dyn Command>) -> Result<()> {
        let before = self.marker();
        let result = self.doc.execute(cmd);
        self.after_edit(before);
        result.map_err(Into::into)
    }

    /// Fills and strokes of `id`, bottom first.
    pub fn get_appearance(&self, id: NodeIdDto) -> Result<AppearanceDto> {
        let nid = node_id_in(id);
        let node = self.doc.graph.get(nid).ok_or_else(|| BridgeError::invalid(format!("node {} does not exist", nid.0)))?;
        Ok(match &node.kind {
            NodeKind::VectorPath { fill, stroke, .. } => AppearanceDto {
                styled: true,
                items: effective_items(*fill, *stroke, &node.appearance).iter().map(item_out).collect(),
            },
            _ => AppearanceDto { styled: false, items: Vec::new() },
        })
    }

    /// Replaces the node's fills and strokes with `items` (bottom first) as one history step.
    /// The legacy fill and stroke are cleared so the stack is the only paint.
    pub fn set_appearance(&mut self, id: NodeIdDto, items: &[AppearanceItemDto]) -> Result<()> {
        let (nid, node) = self.vector_path_node(id)?;
        let items = items.iter().map(item_in).collect::<Result<Vec<_>>>()?;
        let mut a = node.appearance.clone();
        a.set_items(items);
        let mut cmds: Vec<Box<dyn Command>> = vec![Box::new(SetAppearance::new(nid, a))];
        if matches!(node.kind, NodeKind::VectorPath { fill: Some(_), .. } | NodeKind::VectorPath { stroke: Some(_), .. }) {
            cmds.push(Box::new(SetStyle::new(nid, None, None)));
        }
        self.run(Box::new(Composite::new(cmds)))
    }

    /// Moves the item at paint position `from` to `to`; the node is redrawn in the new order.
    pub fn reorder_appearance_item(&mut self, id: NodeIdDto, from: u32, to: u32) -> Result<()> {
        let (nid, node) = self.vector_path_node(id)?;
        let mut cmds = self.materialize_legacy(nid, node);
        cmds.push(Box::new(ReorderAppearanceItem::new(nid, from as usize, to as usize)));
        self.run(Box::new(Composite::new(cmds)))
    }

    fn check_offset(distance: f64, miter_limit: f64) -> Result<()> {
        if distance.is_finite() && miter_limit.is_finite() && miter_limit >= 1.0 {
            Ok(())
        } else {
            Err(BridgeError::invalid("offset distance must be finite and the miter limit at least 1"))
        }
    }

    /// Outline the offset would create, in world coordinates. Nothing is changed.
    pub fn preview_offset_path(&self, id: NodeIdDto, distance: f64, join: JoinDto, miter_limit: f64) -> Result<OffsetPreviewDto> {
        Self::check_offset(distance, miter_limit)?;
        let (nid, _) = self.vector_path_node(id)?;
        let subs = offset_subpaths(&self.doc.graph, nid, distance, join_in(join), miter_limit)?;
        let world = self.doc.graph.world_transform(nid);
        let mut path = lamina_scene::kurbo::BezPath::new();
        for sp in subs.iter().filter(|s| !s.anchors.is_empty()) {
            path.extend(to_bez_path(sp).elements().iter().copied());
        }
        let path = world * path;
        let b = path.bounding_box();
        Ok(OffsetPreviewDto { d: path.to_svg(), x0: b.x0, y0: b.y0, x1: b.x1, y1: b.y1 })
    }

    /// Creates the offset path as a new node above `id` (one history step).
    pub fn offset_path(&mut self, id: NodeIdDto, distance: f64, join: JoinDto, miter_limit: f64) -> Result<()> {
        Self::check_offset(distance, miter_limit)?;
        let (nid, _) = self.vector_path_node(id)?;
        let cmd = offset_path_command(&self.doc.graph, nid, distance, join_in(join), miter_limit)?;
        self.run(Box::new(cmd))
    }

    /// Replaces the node with plain paths that render like its stack (one history step).
    pub fn expand_appearance(&mut self, id: NodeIdDto) -> Result<()> {
        let (nid, _) = self.vector_path_node(id)?;
        let cmd = expand_appearance_command(&self.doc.graph, nid)?;
        self.run(Box::new(cmd))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{CapDto, RgbaDto};
    use lamina_scene::lamina_geom::primitives;
    use lamina_scene::kurbo::Rect;
    use lamina_scene::Node;

    fn core_with_rect() -> (AppCore, NodeIdDto) {
        let mut c = AppCore::new();
        let board = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        let mut n = Node::vector_path("R", vec![primitives::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0))]);
        if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
            *fill = Some(lamina_scene::Fill { color: lamina_scene::Rgba::BLACK, rule: Default::default() });
        }
        let id = c.doc.graph.insert(board, 0, n).unwrap();
        (c, id.0 as u32)
    }

    fn stroke_item(align: StrokeAlignDto) -> AppearanceItemDto {
        AppearanceItemDto::Stroke {
            stroke: StrokeItemDto {
                stroke: StrokeDto {
                    color: RgbaDto { r: 0.0, g: 0.0, b: 1.0, a: 1.0 },
                    width: 6.0,
                    cap: CapDto::Butt,
                    join: JoinDto::Miter,
                    miter_limit: 4.0,
                },
                align,
                dashes: vec![],
                dash_offset: 0.0,
                start_arrow: ArrowheadDto::None,
                end_arrow: ArrowheadDto::None,
            },
        }
    }

    #[test]
    fn legacy_paint_is_reported_then_moved_into_the_stack() {
        let (mut c, id) = core_with_rect();
        assert_eq!(c.get_appearance(id).unwrap().items.len(), 1);
        c.set_appearance(id, &[stroke_item(StrokeAlignDto::Inside), c.get_appearance(id).unwrap().items[0].clone()]).unwrap();
        let a = c.get_appearance(id).unwrap();
        assert_eq!(a.items.len(), 2);
        assert!(matches!(a.items[0], AppearanceItemDto::Stroke { .. }));
        // The legacy fill is cleared, in the same history step.
        assert_eq!(c.get_style(id).unwrap().fill, None);
        c.undo().unwrap();
        assert!(c.get_style(id).unwrap().fill.is_some());
        assert_eq!(c.get_appearance(id).unwrap().items.len(), 1);
    }

    #[test]
    fn reorder_offset_and_expand_are_single_steps() {
        let (mut c, id) = core_with_rect();
        c.reorder_appearance_item(id, 0, 0).unwrap();
        c.set_appearance(id, &[c.get_appearance(id).unwrap().items[0].clone(), stroke_item(StrokeAlignDto::Outside)]).unwrap();
        c.reorder_appearance_item(id, 0, 1).unwrap();
        assert!(matches!(c.get_appearance(id).unwrap().items[1], AppearanceItemDto::Fill { .. }));
        assert!(c.reorder_appearance_item(id, 0, 9).is_err());

        let preview = c.preview_offset_path(id, 10.0, JoinDto::Miter, 4.0).unwrap();
        assert!(preview.d.starts_with('M') && preview.x0 < 0.0);
        assert!(c.preview_offset_path(id, f64::NAN, JoinDto::Miter, 4.0).is_err());
        let before = c.doc.history.done().len();
        c.offset_path(id, 10.0, JoinDto::Round, 4.0).unwrap();
        assert_eq!(c.doc.history.done().len(), before + 1);
        c.expand_appearance(id).unwrap();
        assert_eq!(c.doc.history.done().len(), before + 2);
        assert!(c.get_appearance(id).is_err() || !c.get_appearance(id).unwrap().styled);
        c.undo().unwrap();
        assert!(c.get_appearance(id).unwrap().styled);
    }
}
