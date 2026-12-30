//! The Width tool (Req 13.1, 13.2): dragging on a Vector_Path adds a width point, dragging a
//! width point moves it, and the stroke outline follows live.
//!
//! The tool keeps a preview profile while the pointer is down and touches the document only on
//! release, where one [`SetWidthProfile`] Command is executed, so a drag is one undo step. The
//! width at a point is twice the distance from the pointer to the path centreline.

use kurbo::{BezPath, Point};
use lamina_doc::lamina_scene::{lamina_geom, NodeId, NodeKind, SceneGraph};
use lamina_doc::{CommandError, Document, SetWidthProfile};
use lamina_geom::width::{
    project_to_arc_fraction, variable_width_outline, OutlineStyle, WidthProfile,
};
use lamina_geom::SplineSolver;

use crate::input::{InputEvent, Key};
use crate::select::HIT_TOLERANCE_PX;

/// Pointer travel in screen pixels before a press becomes a drag.
const DRAG_THRESHOLD_PX: f64 = 3.0;
/// Flattening tolerance for projection and outlines, in local units.
const TOLERANCE: f64 = 0.05;

#[derive(Clone, Debug)]
enum State {
    Idle,
    /// Pressed on the path; `point` is the existing width point under the pointer, if any.
    Pressed { start: Point, point: Option<usize> },
    /// Dragging. `orig` is the profile before the gesture (`None`: the node had none).
    Dragging { index: usize, orig: Option<WidthProfile>, preview: WidthProfile },
}

/// Width tool state machine.
#[derive(Clone, Debug)]
pub struct WidthTool {
    node: Option<NodeId>,
    selected: Option<usize>,
    state: State,
}

impl Default for WidthTool {
    fn default() -> Self {
        Self::new()
    }
}

fn editable(g: &SceneGraph, id: NodeId) -> bool {
    g.get(id).is_some_and(|n| matches!(&n.kind, NodeKind::VectorPath { subpaths, .. } if !subpaths.is_empty()))
}

fn local_path(g: &SceneGraph, id: NodeId) -> Option<BezPath> {
    match &g.get(id)?.kind {
        NodeKind::VectorPath { subpaths, .. } => {
            let mut out = BezPath::new();
            for sp in subpaths {
                out.extend(SplineSolver::to_bez_path(sp));
            }
            Some(out)
        }
        _ => None,
    }
}

/// Cap, join and miter limit of the node's stroke as outline settings.
fn outline_style(g: &SceneGraph, id: NodeId) -> OutlineStyle {
    match g.get(id).map(|n| &n.kind) {
        Some(NodeKind::VectorPath { stroke: Some(s), .. }) => s.outline_style(),
        _ => OutlineStyle::default(),
    }
}

/// Filled outline of the node's path with `profile`, in the node's local space.
pub fn outline_with(g: &SceneGraph, id: NodeId, profile: &WidthProfile) -> Option<BezPath> {
    let path = local_path(g, id)?;
    Some(variable_width_outline(&path, profile, &outline_style(g, id), TOLERANCE))
}

impl WidthTool {
    pub fn new() -> Self {
        Self { node: None, selected: None, state: State::Idle }
    }

    pub fn node(&self) -> Option<NodeId> {
        self.node
    }

    /// Selected width point index.
    pub fn selected_point(&self) -> Option<usize> {
        self.selected
    }

    /// True while a press or drag is in progress.
    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// Start editing `id`. Ignored unless it is a Vector_Path with geometry.
    pub fn set_node(&mut self, g: &SceneGraph, id: Option<NodeId>) {
        self.state = State::Idle;
        self.selected = None;
        self.node = id.filter(|n| editable(g, *n));
    }

    /// The profile being dragged, if a drag is in progress.
    pub fn preview(&self) -> Option<&WidthProfile> {
        match &self.state {
            State::Dragging { preview, .. } => Some(preview),
            _ => None,
        }
    }

    /// Live outline of the drag in the node's local space, for the renderer overlay (Req 13.2).
    pub fn preview_outline(&self, g: &SceneGraph) -> Option<BezPath> {
        outline_with(g, self.node?, self.preview()?)
    }

    /// Process one event. `zoom` is screen pixels per world unit.
    pub fn handle(&mut self, ev: &InputEvent, doc: &mut Document, zoom: f64) -> Result<(), CommandError> {
        let zoom = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
        if self.node.is_some_and(|n| !editable(&doc.graph, n)) {
            self.node = None;
            self.state = State::Idle;
        }
        let Some(id) = self.node else { return Ok(()) };
        match *ev {
            InputEvent::Down { pos, .. } => {
                self.on_down(&doc.graph, id, pos, zoom);
                Ok(())
            }
            InputEvent::Move { pos, .. } => {
                self.on_move(&doc.graph, id, pos, zoom);
                Ok(())
            }
            InputEvent::Up { .. } => self.on_up(doc, id),
            InputEvent::DoubleClick { .. } => Ok(()),
            InputEvent::Key { key: Key::Escape, .. } => {
                self.state = State::Idle;
                Ok(())
            }
            InputEvent::Key { key: Key::Delete, .. } => self.delete_selected(doc, id),
            InputEvent::Key { .. } => Ok(()),
        }
    }

    /// Pointer in the node's local space and the local-units-per-world scale.
    fn to_local(g: &SceneGraph, id: NodeId, p: Point) -> (Point, f64) {
        let world = g.world_transform(id);
        let scale = world.determinant().abs().sqrt();
        if scale > 1e-12 {
            (world.inverse() * p, scale)
        } else {
            (p, 1.0)
        }
    }

    fn stroke_width(g: &SceneGraph, id: NodeId) -> f64 {
        match g.get(id).map(|n| &n.kind) {
            Some(NodeKind::VectorPath { stroke: Some(s), .. }) if s.width > 0.0 => s.width,
            _ => 1.0,
        }
    }

    fn on_down(&mut self, g: &SceneGraph, id: NodeId, pos: Point, zoom: f64) {
        let (local, scale) = Self::to_local(g, id, pos);
        let Some(path) = local_path(g, id) else { return };
        let Some(hit) = project_to_arc_fraction(&path, local, TOLERANCE) else { return };
        let tol = HIT_TOLERANCE_PX / zoom / scale;
        let profile = g.get(id).and_then(|n| n.width_profile.as_ref());
        // Prefer an existing width point close to the pointer along the path.
        let point = profile.and_then(|p| p.nearest_point(hit.t, tol / hit.length.max(1e-9)));
        let half = profile.and_then(|p| p.width_at(hit.t)).unwrap_or(0.0) * 0.5;
        if point.is_some() || hit.distance <= tol + half {
            self.selected = point;
            self.state = State::Pressed { start: pos, point };
        } else {
            self.selected = None;
            self.state = State::Idle;
        }
    }

    fn on_move(&mut self, g: &SceneGraph, id: NodeId, pos: Point, zoom: f64) {
        let (local, _) = Self::to_local(g, id, pos);
        let Some(path) = local_path(g, id) else { return };
        let Some(hit) = project_to_arc_fraction(&path, local, TOLERANCE) else { return };
        let width = (hit.distance * 2.0).max(0.0);
        match &mut self.state {
            State::Pressed { start, point } => {
                if start.distance(pos) * zoom < DRAG_THRESHOLD_PX {
                    return;
                }
                let orig = g.get(id).and_then(|n| n.width_profile.clone());
                let mut preview = orig.clone().unwrap_or_else(|| {
                    let w = Self::stroke_width(g, id);
                    WidthProfile::new([(0.0, w), (1.0, w)])
                });
                let index = match *point {
                    Some(i) => preview.move_point(i, hit.t, width),
                    None => preview.add_point(hit.t, width),
                };
                if let Some(index) = index {
                    self.selected = Some(index);
                    self.state = State::Dragging { index, orig, preview };
                }
            }
            State::Dragging { index, preview, .. } => {
                if let Some(i) = preview.move_point(*index, hit.t, width) {
                    *index = i;
                    self.selected = Some(i);
                }
            }
            State::Idle => {}
        }
    }

    fn on_up(&mut self, doc: &mut Document, id: NodeId) -> Result<(), CommandError> {
        let state = std::mem::replace(&mut self.state, State::Idle);
        if let State::Dragging { orig, preview, .. } = state {
            if orig.as_ref() != Some(&preview) {
                doc.execute(Box::new(SetWidthProfile::new(id, Some(preview))))?;
            }
        }
        Ok(())
    }

    fn delete_selected(&mut self, doc: &mut Document, id: NodeId) -> Result<(), CommandError> {
        let Some(i) = self.selected.take() else { return Ok(()) };
        let Some(mut profile) = doc.graph.get(id).and_then(|n| n.width_profile.clone()) else { return Ok(()) };
        if profile.remove_point(i).is_none() {
            return Ok(());
        }
        let new = (!profile.is_empty()).then_some(profile);
        doc.execute(Box::new(SetWidthProfile::new(id, new)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Modifiers as M;
    use lamina_doc::lamina_scene::kurbo::Size;
    use lamina_doc::lamina_scene::{Node, Rgba, Stroke};
    use lamina_geom::{Anchor, SubPath};

    fn setup() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let board = d.graph.insert(root, 0, Node::artboard("A", Size::new(200.0, 100.0))).unwrap();
        let sp = SubPath::new(vec![Anchor::corner(Point::new(0.0, 50.0)), Anchor::corner(Point::new(100.0, 50.0))], false);
        let mut n = Node::vector_path("P", vec![sp]);
        if let NodeKind::VectorPath { stroke, .. } = &mut n.kind {
            *stroke = Some(Stroke::new(Rgba::BLACK, 4.0));
        }
        let id = d.graph.insert(board, 0, n).unwrap();
        (d, id)
    }

    fn ev(t: &mut WidthTool, d: &mut Document, e: InputEvent) {
        t.handle(&e, d, 1.0).unwrap();
    }

    fn drag(t: &mut WidthTool, d: &mut Document, from: Point, to: Point) {
        ev(t, d, InputEvent::Down { pos: from, mods: M::NONE });
        ev(t, d, InputEvent::Move { pos: to, mods: M::NONE });
        ev(t, d, InputEvent::Up { pos: to, mods: M::NONE });
    }

    fn profile(d: &Document, id: NodeId) -> Option<WidthProfile> {
        d.graph.get(id).unwrap().width_profile.clone()
    }

    #[test]
    fn drag_on_path_adds_a_width_point_as_one_command() {
        let (mut d, id) = setup();
        let mut t = WidthTool::new();
        t.set_node(&d.graph, Some(id));
        let depth = d.history.done().len();
        drag(&mut t, &mut d, Point::new(50.0, 50.0), Point::new(50.0, 56.0));
        assert_eq!(d.history.done().len(), depth + 1);
        let p = profile(&d, id).unwrap();
        let mid = p.points.iter().find(|w| (w.t - 0.5).abs() < 1e-9).unwrap();
        assert!((mid.width - 12.0).abs() < 1e-9);
        assert_eq!(p.points.len(), 3);
        d.undo().unwrap();
        assert!(profile(&d, id).is_none());
    }

    #[test]
    fn drag_existing_point_updates_live_then_commits_once() {
        let (mut d, id) = setup();
        let mut t = WidthTool::new();
        t.set_node(&d.graph, Some(id));
        drag(&mut t, &mut d, Point::new(50.0, 50.0), Point::new(50.0, 56.0));
        let depth = d.history.done().len();
        // The point's outline edge is at y = 56; drag it to y = 60 and move along the path.
        ev(&mut t, &mut d, InputEvent::Down { pos: Point::new(50.0, 56.0), mods: M::NONE });
        ev(&mut t, &mut d, InputEvent::Move { pos: Point::new(60.0, 60.0), mods: M::NONE });
        let live = t.preview().unwrap();
        assert!(live.points.iter().any(|w| (w.t - 0.6).abs() < 1e-9 && (w.width - 20.0).abs() < 1e-9));
        assert!(t.preview_outline(&d.graph).is_some());
        assert_eq!(d.history.done().len(), depth, "no command during the drag");
        ev(&mut t, &mut d, InputEvent::Up { pos: Point::new(60.0, 60.0), mods: M::NONE });
        assert_eq!(d.history.done().len(), depth + 1);
        assert_eq!(profile(&d, id).unwrap().points.len(), 3);
    }

    #[test]
    fn click_or_miss_changes_nothing_and_delete_removes_point() {
        let (mut d, id) = setup();
        let mut t = WidthTool::new();
        t.set_node(&d.graph, Some(id));
        drag(&mut t, &mut d, Point::new(50.0, 10.0), Point::new(50.0, 20.0));
        assert!(profile(&d, id).is_none());
        drag(&mut t, &mut d, Point::new(50.0, 50.0), Point::new(50.0, 56.0));
        let depth = d.history.done().len();
        ev(&mut t, &mut d, InputEvent::Down { pos: Point::new(50.0, 56.0), mods: M::NONE });
        ev(&mut t, &mut d, InputEvent::Up { pos: Point::new(50.0, 56.0), mods: M::NONE });
        assert_eq!(d.history.done().len(), depth);
        assert_eq!(t.selected_point(), Some(1));
        ev(&mut t, &mut d, InputEvent::Key { key: Key::Delete, mods: M::NONE });
        assert_eq!(profile(&d, id).unwrap().points.len(), 2);
        assert_eq!(d.history.done().len(), depth + 1);
    }
}
