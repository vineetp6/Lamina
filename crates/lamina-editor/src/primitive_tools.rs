//! Primitive tools: rectangle, rounded rectangle, ellipse, polygon, star and line
//! (Req 10.1 to 10.4).
//!
//! A drag keeps a live preview [`SubPath`] inside the tool and touches the document only on
//! release, where it emits exactly one [`InsertNode`] command (Req 10.2).

use kurbo::{Point, Rect};
use lamina_doc::lamina_scene::{lamina_geom, Fill, Node, NodeId, NodeKind, Rgba, Stroke};
use lamina_doc::{CommandError, Document, InsertNode};
use lamina_geom::primitives;
use lamina_geom::SubPath;

use crate::input::{InputEvent, Key, Modifiers};
use crate::snap::{Guide, Snapper};

/// Pointer travel in screen pixels below which a drag creates nothing.
const MIN_DRAG_PX: f64 = 2.0;

/// Which primitive the tool creates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimitiveKind {
    Rectangle,
    RoundedRectangle,
    Ellipse,
    Polygon,
    Star,
    Line,
}

impl PrimitiveKind {
    fn name(self) -> &'static str {
        match self {
            PrimitiveKind::Rectangle => "Rectangle",
            PrimitiveKind::RoundedRectangle => "Rounded Rectangle",
            PrimitiveKind::Ellipse => "Ellipse",
            PrimitiveKind::Polygon => "Polygon",
            PrimitiveKind::Star => "Star",
            PrimitiveKind::Line => "Line",
        }
    }
}

/// Drag state of a primitive tool.
#[derive(Clone, Copy, Debug)]
struct Drag {
    start: Point,
    end: Point,
}

/// Primitive tool state machine.
#[derive(Clone, Debug)]
pub struct PrimitiveTool {
    pub kind: PrimitiveKind,
    /// Corner radius for rounded rectangles, clamped to half the shorter side (Req 10.4).
    pub corner_radius: f64,
    /// Polygon side count (minimum 3).
    pub polygon_sides: usize,
    /// Star tip count (minimum 3).
    pub star_points: usize,
    /// Star inner radius as a fraction of the outer radius.
    pub star_inner_ratio: f64,
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    pub snapper: Snapper,
    /// Guides used for snapping.
    pub guides: Vec<Guide>,
    /// Parent for new Nodes. When `None`, the first Artboard is used, else the root.
    pub parent: Option<NodeId>,
    drag: Option<Drag>,
    last_created: Option<NodeId>,
}

impl PrimitiveTool {
    pub fn new(kind: PrimitiveKind) -> Self {
        Self {
            kind,
            corner_radius: 8.0,
            polygon_sides: 6,
            star_points: 5,
            star_inner_ratio: 0.5,
            fill: Some(Fill { color: Rgba::BLACK, rule: Default::default() }),
            stroke: None,
            snapper: Snapper::default(),
            guides: Vec::new(),
            parent: None,
            drag: None,
            last_created: None,
        }
    }

    /// True while a drag is in progress.
    pub fn is_active(&self) -> bool {
        self.drag.is_some()
    }

    /// Id of the Node created by the most recent commit.
    pub fn last_created(&self) -> Option<NodeId> {
        self.last_created
    }

    /// Live preview shape for the drag in progress.
    pub fn preview(&self) -> Option<SubPath> {
        self.drag.map(|d| self.shape(d.start, d.end))
    }

    /// Shape for a drag from `start` to `end`, with any Shift constraint already applied to `end`.
    fn shape(&self, start: Point, end: Point) -> SubPath {
        let rect = Rect::from_points(start, end);
        match self.kind {
            PrimitiveKind::Rectangle => primitives::rectangle(rect),
            PrimitiveKind::RoundedRectangle => primitives::rounded_rectangle(rect, self.corner_radius),
            PrimitiveKind::Ellipse => primitives::ellipse(rect),
            PrimitiveKind::Polygon => primitives::polygon(start, (end - start).hypot(), self.polygon_sides),
            PrimitiveKind::Star => {
                let outer = (end - start).hypot();
                let ratio = if self.star_inner_ratio.is_finite() { self.star_inner_ratio.max(0.0) } else { 0.5 };
                primitives::star(start, outer, outer * ratio, self.star_points)
            }
            PrimitiveKind::Line => primitives::line(start, end),
        }
    }

    fn constrain(&self, start: Point, end: Point, mods: Modifiers) -> Point {
        if !mods.shift {
            return end;
        }
        match self.kind {
            PrimitiveKind::Rectangle | PrimitiveKind::RoundedRectangle | PrimitiveKind::Ellipse => {
                primitives::constrain_square(start, end)
            }
            PrimitiveKind::Line => primitives::constrain_line_45(start, end),
            // Radius-based shapes are already regular.
            PrimitiveKind::Polygon | PrimitiveKind::Star => end,
        }
    }

    fn snap(&self, p: Point, zoom: f64) -> Point {
        let targets = crate::snap::SnapTargets { guides: &self.guides, anchors: &[] };
        self.snapper.snap_at_zoom(p, &targets, zoom)
    }

    fn target_parent(&self, doc: &Document) -> NodeId {
        if let Some(p) = self.parent {
            if doc.graph.get(p).is_some_and(|n| n.kind.is_container()) {
                return p;
            }
        }
        let root = doc.graph.root();
        doc.graph
            .get(root)
            .and_then(|r| {
                r.children
                    .iter()
                    .copied()
                    .find(|c| doc.graph.get(*c).is_some_and(|n| matches!(n.kind, NodeKind::Artboard { .. })))
            })
            .unwrap_or(root)
    }

    /// Process one event. `zoom` is screen pixels per world unit.
    pub fn handle(&mut self, ev: &InputEvent, doc: &mut Document, zoom: f64) -> Result<(), CommandError> {
        let zoom = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
        match *ev {
            InputEvent::Down { pos, .. } => {
                let p = self.snap(pos, zoom);
                self.drag = Some(Drag { start: p, end: p });
                Ok(())
            }
            InputEvent::Move { pos, mods } => {
                if let Some(d) = self.drag {
                    let e = self.snap(pos, zoom);
                    self.drag = Some(Drag { start: d.start, end: self.constrain(d.start, e, mods) });
                }
                Ok(())
            }
            InputEvent::Up { pos, mods } => {
                let Some(d) = self.drag.take() else { return Ok(()) };
                let end = self.constrain(d.start, self.snap(pos, zoom), mods);
                if (end - d.start).hypot() * zoom < MIN_DRAG_PX {
                    return Ok(());
                }
                let node = Node::new(
                    self.kind.name(),
                    NodeKind::VectorPath {
                        subpaths: vec![self.shape(d.start, end)],
                        fill: self.fill,
                        stroke: if self.kind == PrimitiveKind::Line && self.stroke.is_none() {
                            Some(Stroke::new(Rgba::BLACK, 1.0))
                        } else {
                            self.stroke
                        },
                    },
                );
                let parent = self.target_parent(doc);
                let index = doc.graph.get(parent).map_or(0, |p| p.children.len());
                let cmd = InsertNode::new(parent, index, node);
                doc.execute(Box::new(cmd))?;
                // The command assigns the id on execute; the new Node is the parent's last child.
                self.last_created = doc.graph.get(parent).and_then(|p| p.children.last().copied());
                Ok(())
            }
            InputEvent::Key { key: Key::Escape, .. } => {
                self.drag = None;
                Ok(())
            }
            InputEvent::DoubleClick { .. } | InputEvent::Key { .. } => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape;
    use lamina_doc::lamina_scene::kurbo::Size;

    fn doc() -> Document {
        let mut d = Document::new();
        let root = d.graph.root();
        d.graph.insert(root, 0, Node::artboard("A", Size::new(500.0, 500.0))).unwrap();
        d
    }

    fn down(x: f64, y: f64) -> InputEvent {
        InputEvent::Down { pos: Point::new(x, y), mods: Modifiers::NONE }
    }
    fn mv(x: f64, y: f64, mods: Modifiers) -> InputEvent {
        InputEvent::Move { pos: Point::new(x, y), mods }
    }
    fn up(x: f64, y: f64, mods: Modifiers) -> InputEvent {
        InputEvent::Up { pos: Point::new(x, y), mods }
    }

    fn drag(t: &mut PrimitiveTool, d: &mut Document, a: (f64, f64), b: (f64, f64), mods: Modifiers) {
        t.handle(&down(a.0, a.1), d, 1.0).unwrap();
        t.handle(&mv(b.0, b.1, mods), d, 1.0).unwrap();
        t.handle(&up(b.0, b.1, mods), d, 1.0).unwrap();
    }

    fn path_bounds(d: &Document, id: NodeId) -> Rect {
        match &d.graph.get(id).unwrap().kind {
            NodeKind::VectorPath { subpaths, .. } => lamina_geom::to_bez_path(&subpaths[0]).bounding_box(),
            _ => panic!("not a path"),
        }
    }

    #[test]
    fn drag_previews_then_creates_single_undoable_command() {
        let mut d = doc();
        let before = d.graph.len();
        let mut t = PrimitiveTool::new(PrimitiveKind::Rectangle);
        t.handle(&down(10.0, 10.0), &mut d, 1.0).unwrap();
        t.handle(&mv(60.0, 40.0, Modifiers::NONE), &mut d, 1.0).unwrap();
        assert!(t.preview().is_some());
        assert_eq!(d.graph.len(), before);
        t.handle(&up(60.0, 40.0, Modifiers::NONE), &mut d, 1.0).unwrap();
        assert_eq!(d.graph.len(), before + 1);
        assert!(t.preview().is_none());
        let id = t.last_created().unwrap();
        assert_eq!(path_bounds(&d, id), Rect::new(10.0, 10.0, 60.0, 40.0));
        assert_eq!(d.history.done().len(), 1);
        d.undo().unwrap();
        assert_eq!(d.graph.len(), before);
    }

    #[test]
    fn shift_makes_squares_and_45_degree_lines() {
        let mut d = doc();
        let mut t = PrimitiveTool::new(PrimitiveKind::Ellipse);
        drag(&mut t, &mut d, (0.0, 0.0), (80.0, 30.0), Modifiers::SHIFT);
        let b = path_bounds(&d, t.last_created().unwrap());
        assert!((b.width() - b.height()).abs() < 1e-6);

        let mut t = PrimitiveTool::new(PrimitiveKind::Line);
        drag(&mut t, &mut d, (0.0, 0.0), (80.0, 30.0), Modifiers::SHIFT);
        let b = path_bounds(&d, t.last_created().unwrap());
        assert!(b.width() > 1.0 && (b.width() - b.height()).abs() < 1e-6 || b.height() < 1e-6);
    }

    #[test]
    fn rounded_rectangle_radius_is_clamped() {
        let mut d = doc();
        let mut t = PrimitiveTool::new(PrimitiveKind::RoundedRectangle);
        t.corner_radius = 1000.0;
        drag(&mut t, &mut d, (0.0, 0.0), (100.0, 20.0), Modifiers::NONE);
        let b = path_bounds(&d, t.last_created().unwrap());
        assert!((b.width() - 100.0).abs() < 1e-9 && (b.height() - 20.0).abs() < 1e-9);
    }

    #[test]
    fn click_without_drag_and_escape_create_nothing() {
        let mut d = doc();
        let before = d.graph.len();
        let mut t = PrimitiveTool::new(PrimitiveKind::Star);
        t.handle(&down(5.0, 5.0), &mut d, 1.0).unwrap();
        t.handle(&up(5.0, 5.0, Modifiers::NONE), &mut d, 1.0).unwrap();
        t.handle(&down(5.0, 5.0), &mut d, 1.0).unwrap();
        t.handle(&mv(50.0, 50.0, Modifiers::NONE), &mut d, 1.0).unwrap();
        t.handle(&InputEvent::Key { key: Key::Escape, mods: Modifiers::NONE }, &mut d, 1.0).unwrap();
        t.handle(&up(50.0, 50.0, Modifiers::NONE), &mut d, 1.0).unwrap();
        assert_eq!(d.graph.len(), before);
        assert!(!d.history.can_undo());
    }

    #[test]
    fn polygon_and_star_use_configured_counts() {
        let mut d = doc();
        let mut t = PrimitiveTool::new(PrimitiveKind::Polygon);
        t.polygon_sides = 5;
        drag(&mut t, &mut d, (100.0, 100.0), (150.0, 100.0), Modifiers::NONE);
        let id = t.last_created().unwrap();
        match &d.graph.get(id).unwrap().kind {
            NodeKind::VectorPath { subpaths, .. } => assert_eq!(subpaths[0].anchors.len(), 5),
            _ => panic!(),
        }
        let mut t = PrimitiveTool::new(PrimitiveKind::Star);
        t.star_points = 7;
        drag(&mut t, &mut d, (100.0, 100.0), (150.0, 100.0), Modifiers::NONE);
        match &d.graph.get(t.last_created().unwrap()).unwrap().kind {
            NodeKind::VectorPath { subpaths, .. } => assert_eq!(subpaths[0].anchors.len(), 14),
            _ => panic!(),
        }
    }
}
