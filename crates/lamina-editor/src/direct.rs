//! The Direct Selection tool: anchor and tangent handle editing (Req 9.1 to 9.7, 10.6).
//!
//! Primitives are generated as ordinary Anchor paths, so a path made by a primitive tool is
//! editable here as is (Req 10.6): there is no separate parametric form to convert.
//!
//! Drags keep a live preview inside the tool and touch the document only on release, where one
//! [`SetPathGeometry`] Command is executed. Align, delete and simplify are likewise one Command.
//! Anchors are edited in the Node's local space; pointer positions are mapped through the Node's
//! world transform.

use kurbo::{Affine, Point, Vec2};
use lamina_doc::lamina_scene::{lamina_geom, NodeId, NodeKind, SceneGraph};
use lamina_doc::{CommandError, Document, RemoveNode, SetPathGeometry};
use lamina_geom::edit::{align_anchors, delete_anchors, simplify, AlignAxis, DeleteOutcome};
use lamina_geom::{AnchorMode, SplineSolver, SubPath};

use crate::input::{InputEvent, Key, Modifiers};
use crate::select::{HANDLE_RADIUS_PX, HIT_TOLERANCE_PX};
use crate::snap::{SnapTargets, Snapper};

/// Pointer travel in screen pixels before a press becomes a drag.
const DRAG_THRESHOLD_PX: f64 = 3.0;

/// Which tangent handle of an Anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    In,
    Out,
}

/// What a pointer press landed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Anchor(usize, usize),
    Handle(usize, usize, Side),
}

/// Display data for one Anchor, in world coordinates. Zero-length handles are `None`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnchorView {
    pub subpath: usize,
    pub index: usize,
    pub pos: Point,
    pub selected: bool,
    pub handle_in: Option<Point>,
    pub handle_out: Option<Point>,
}

#[derive(Clone, Debug)]
enum State {
    Idle,
    Pressed { start: Point, hit: Option<Hit>, collapse: bool, toggle_off: bool },
    Dragging { start: Point, hit: Hit, orig: Vec<SubPath>, preview: Vec<SubPath> },
}

/// Direct Selection tool state machine.
#[derive(Clone, Debug)]
pub struct DirectTool {
    node: Option<NodeId>,
    /// Selected anchors as `(subpath, index)`.
    anchors: Vec<(usize, usize)>,
    state: State,
    /// Snapper applied to dragged anchors.
    pub snapper: Snapper,
}

impl Default for DirectTool {
    fn default() -> Self {
        Self::new()
    }
}

impl DirectTool {
    pub fn new() -> Self {
        Self { node: None, anchors: Vec::new(), state: State::Idle, snapper: Snapper::default() }
    }

    /// The Vector_Path being edited.
    pub fn node(&self) -> Option<NodeId> {
        self.node
    }

    /// Selected anchors as `(subpath, index)`.
    pub fn selected_anchors(&self) -> &[(usize, usize)] {
        &self.anchors
    }

    /// Start editing `id`. Ignored unless it is a selectable Vector_Path.
    pub fn set_node(&mut self, g: &SceneGraph, id: Option<NodeId>) {
        self.state = State::Idle;
        self.anchors.clear();
        self.node = id.filter(|i| editable(g, *i));
    }

    /// Select anchors by `(subpath, index)`; out-of-range entries are dropped.
    pub fn select_anchors(&mut self, g: &SceneGraph, anchors: impl IntoIterator<Item = (usize, usize)>) {
        self.anchors.clear();
        let Some(sps) = self.node.and_then(|n| subpaths(g, n)) else { return };
        for (s, i) in anchors {
            if sps.get(s).is_some_and(|sp| i < sp.anchors.len()) && !self.anchors.contains(&(s, i)) {
                self.anchors.push((s, i));
            }
        }
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// Geometry shown while a drag is in progress.
    pub fn preview(&self) -> Option<&[SubPath]> {
        match &self.state {
            State::Dragging { preview, .. } => Some(preview),
            _ => None,
        }
    }

    /// All anchors and tangent handles of the edited path in world coordinates (Req 9.1).
    pub fn display(&self, g: &SceneGraph) -> Vec<AnchorView> {
        let Some(id) = self.node else { return Vec::new() };
        let world = g.world_transform(id);
        let stored;
        let sps: &[SubPath] = match self.preview() {
            Some(p) => p,
            None => match subpaths(g, id) {
                Some(s) => {
                    stored = s;
                    &stored
                }
                None => return Vec::new(),
            },
        };
        let mut out = Vec::new();
        for (s, sp) in sps.iter().enumerate() {
            for (i, a) in sp.anchors.iter().enumerate() {
                let h = |v: Vec2| (v != Vec2::ZERO).then(|| world * (a.pos + v));
                out.push(AnchorView {
                    subpath: s,
                    index: i,
                    pos: world * a.pos,
                    selected: self.anchors.contains(&(s, i)),
                    handle_in: h(a.handle_in),
                    handle_out: h(a.handle_out),
                });
            }
        }
        out
    }

    /// Process one event. `zoom` is screen pixels per world unit.
    pub fn handle(&mut self, ev: &InputEvent, doc: &mut Document, zoom: f64) -> Result<(), CommandError> {
        let zoom = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
        self.validate(&doc.graph);
        match *ev {
            InputEvent::Down { pos, mods } => {
                self.on_down(doc, pos, mods, zoom);
                Ok(())
            }
            InputEvent::Move { pos, mods } => {
                self.on_move(doc, pos, mods, zoom);
                Ok(())
            }
            InputEvent::Up { pos, mods } => self.on_up(doc, pos, mods, zoom),
            InputEvent::DoubleClick { .. } => Ok(()),
            InputEvent::Key { key, .. } => match key {
                Key::Escape => {
                    if self.is_active() {
                        self.state = State::Idle;
                    } else {
                        self.anchors.clear();
                    }
                    Ok(())
                }
                Key::Delete => self.delete_selected(doc),
                _ => Ok(()),
            },
        }
    }

    /// Drop the target and anchor indices that no longer exist (undo, redo, external edits).
    fn validate(&mut self, g: &SceneGraph) {
        if self.node.is_some_and(|n| !editable(g, n)) {
            self.node = None;
            self.state = State::Idle;
        }
        match self.node.and_then(|n| subpaths(g, n)) {
            None => self.anchors.clear(),
            Some(sps) => self.anchors.retain(|&(s, i)| sps.get(s).is_some_and(|sp| i < sp.anchors.len())),
        }
    }

    fn hit_at(&self, g: &SceneGraph, p: Point, zoom: f64) -> Option<Hit> {
        let id = self.node?;
        let world = g.world_transform(id);
        let sps = subpaths(g, id)?;
        let r = HANDLE_RADIUS_PX / zoom;
        let near = |q: Point| (q - p).hypot() <= r;
        let handle_hit = |only_selected: bool| {
            for (s, sp) in sps.iter().enumerate() {
                for (i, a) in sp.anchors.iter().enumerate() {
                    if only_selected && !self.anchors.contains(&(s, i)) {
                        continue;
                    }
                    for (side, v) in [(Side::Out, a.handle_out), (Side::In, a.handle_in)] {
                        if v != Vec2::ZERO && near(world * (a.pos + v)) {
                            return Some(Hit::Handle(s, i, side));
                        }
                    }
                }
            }
            None
        };
        if let Some(h) = handle_hit(true) {
            return Some(h);
        }
        for (s, sp) in sps.iter().enumerate() {
            for (i, a) in sp.anchors.iter().enumerate() {
                if near(world * a.pos) {
                    return Some(Hit::Anchor(s, i));
                }
            }
        }
        handle_hit(false)
    }

    fn on_down(&mut self, doc: &Document, pos: Point, mods: Modifiers, zoom: f64) {
        if let Some(hit) = self.hit_at(&doc.graph, pos, zoom) {
            let (s, i) = match hit {
                Hit::Anchor(s, i) | Hit::Handle(s, i, _) => (s, i),
            };
            let selected = self.anchors.contains(&(s, i));
            let (mut collapse, mut toggle_off) = (false, false);
            if mods.shift {
                if selected {
                    toggle_off = true;
                } else {
                    self.anchors.push((s, i));
                }
            } else if selected {
                collapse = self.anchors.len() > 1;
            } else {
                self.anchors = vec![(s, i)];
            }
            self.state = State::Pressed { start: pos, hit: Some(hit), collapse, toggle_off };
            return;
        }
        // Not on an anchor or handle: pick a Vector_Path to edit.
        match doc.graph.hit_test(pos, HIT_TOLERANCE_PX / zoom).filter(|id| editable(&doc.graph, *id)) {
            Some(id) => {
                if self.node != Some(id) {
                    self.node = Some(id);
                    self.anchors.clear();
                }
            }
            None => {
                if !mods.shift {
                    self.anchors.clear();
                }
            }
        }
        self.state = State::Pressed { start: pos, hit: None, collapse: false, toggle_off: false };
    }

    fn on_move(&mut self, doc: &Document, pos: Point, mods: Modifiers, zoom: f64) {
        match &self.state {
            State::Pressed { start, hit: Some(hit), toggle_off: false, .. } => {
                let (start, hit) = (*start, *hit);
                if (pos - start).hypot() <= DRAG_THRESHOLD_PX / zoom {
                    return;
                }
                let Some(orig) = self.node.and_then(|n| subpaths(&doc.graph, n)) else {
                    self.state = State::Idle;
                    return;
                };
                self.state = State::Dragging { start, hit, preview: orig.clone(), orig };
                self.update_preview(doc, pos, mods, zoom);
            }
            State::Dragging { .. } => self.update_preview(doc, pos, mods, zoom),
            _ => {}
        }
    }

    fn update_preview(&mut self, doc: &Document, pos: Point, mods: Modifiers, zoom: f64) {
        let Some(id) = self.node else { return };
        let world = doc.graph.world_transform(id);
        if let State::Dragging { start, hit, orig, preview } = &mut self.state {
            *preview = drag_result(orig, *hit, &self.anchors, *start, pos, mods, world, &self.snapper, zoom);
        }
    }

    fn on_up(&mut self, doc: &mut Document, pos: Point, mods: Modifiers, zoom: f64) -> Result<(), CommandError> {
        let state = std::mem::replace(&mut self.state, State::Idle);
        match state {
            State::Idle => Ok(()),
            State::Pressed { hit, collapse, toggle_off, .. } => {
                if let Some(Hit::Anchor(s, i) | Hit::Handle(s, i, _)) = hit {
                    if toggle_off {
                        self.anchors.retain(|a| *a != (s, i));
                    } else if collapse {
                        self.anchors = vec![(s, i)];
                    }
                }
                Ok(())
            }
            State::Dragging { start, hit, orig, .. } => {
                let Some(id) = self.node else { return Ok(()) };
                let world = doc.graph.world_transform(id);
                let result = drag_result(&orig, hit, &self.anchors, start, pos, mods, world, &self.snapper, zoom);
                if result == orig {
                    return Ok(());
                }
                doc.execute(Box::new(SetPathGeometry::new(id, result)))
            }
        }
    }

    /// Remove the selected anchors and reconnect their neighbours (Req 9.6). A sub-path left
    /// with fewer than two anchors is removed, and a Vector_Path left without sub-paths is
    /// deleted (Req 9.7). One Command.
    pub fn delete_selected(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        let Some(id) = self.node else { return Ok(()) };
        let Some(mut sps) = subpaths(&doc.graph, id) else { return Ok(()) };
        if self.anchors.is_empty() {
            return Ok(());
        }
        let mut keep = Vec::with_capacity(sps.len());
        for (s, mut sp) in sps.drain(..).enumerate() {
            let idx = self.indices_in(s);
            if idx.is_empty() {
                keep.push(sp);
                continue;
            }
            if delete_anchors(&mut sp, &idx) == DeleteOutcome::Updated {
                keep.push(sp);
            }
        }
        self.anchors.clear();
        if keep.is_empty() {
            self.node = None;
            doc.execute(Box::new(RemoveNode::new(id)))
        } else {
            doc.execute(Box::new(SetPathGeometry::new(id, keep)))
        }
    }

    /// Align the selected anchors of each sub-path along `axis` (Req 9.4). One Command.
    /// The axis is the Node's local axis, which matches the world axis unless the Node is
    /// rotated or skewed.
    pub fn align_selected(&mut self, doc: &mut Document, axis: AlignAxis) -> Result<(), CommandError> {
        let Some(id) = self.node else { return Ok(()) };
        let Some(mut sps) = subpaths(&doc.graph, id) else { return Ok(()) };
        let before = sps.clone();
        for (s, sp) in sps.iter_mut().enumerate() {
            let idx = self.indices_in(s);
            if idx.len() > 1 {
                align_anchors(sp, &idx, axis);
            }
        }
        if sps == before {
            return Ok(());
        }
        doc.execute(Box::new(SetPathGeometry::new(id, sps)))
    }

    /// Simplify every sub-path of the edited path within `tolerance` (Req 9.5). One Command.
    /// Anchor selection is cleared because indices change.
    pub fn simplify_path(&mut self, doc: &mut Document, tolerance: f64) -> Result<(), CommandError> {
        let Some(id) = self.node else { return Ok(()) };
        let Some(sps) = subpaths(&doc.graph, id) else { return Ok(()) };
        let out: Vec<SubPath> = sps.iter().map(|sp| simplify(sp, tolerance)).collect();
        if out == sps {
            return Ok(());
        }
        self.anchors.clear();
        doc.execute(Box::new(SetPathGeometry::new(id, out)))
    }

    fn indices_in(&self, subpath: usize) -> Vec<usize> {
        self.anchors.iter().filter(|(s, _)| *s == subpath).map(|(_, i)| *i).collect()
    }
}

/// Geometry produced by dragging `hit` from `start` to `pos`.
#[allow(clippy::too_many_arguments)]
fn drag_result(
    orig: &[SubPath],
    hit: Hit,
    selected: &[(usize, usize)],
    start: Point,
    pos: Point,
    mods: Modifiers,
    world: Affine,
    snapper: &Snapper,
    zoom: f64,
) -> Vec<SubPath> {
    let mut out = orig.to_vec();
    if world.determinant().abs() < 1e-12 {
        return out;
    }
    let inv = world.inverse();
    match hit {
        Hit::Handle(s, i, side) => {
            let Some(a) = out.get_mut(s).and_then(|sp| sp.anchors.get_mut(i)) else { return out };
            // Move only this handle; the Anchor keeps independent handles (Req 9.2).
            let off = inv * pos - a.pos;
            a.mode = AnchorMode::Independent;
            let (this, other) = match side {
                Side::In => (&mut a.handle_in, &mut a.handle_out),
                Side::Out => (&mut a.handle_out, &mut a.handle_in),
            };
            *this = off;
            if mods.alt {
                // Symmetric drag (Req 9.3).
                *other = -off;
            }
        }
        Hit::Anchor(s, i) => {
            let Some(base) = orig.get(s).and_then(|sp| sp.anchors.get(i)) else { return out };
            let base_world = world * base.pos;
            let others: Vec<Point> = orig
                .iter()
                .enumerate()
                .flat_map(|(si, sp)| sp.anchors.iter().enumerate().map(move |(ai, a)| (si, ai, a)))
                .filter(|(si, ai, _)| !selected.contains(&(*si, *ai)) && (*si, *ai) != (s, i))
                .map(|(_, _, a)| world * a.pos)
                .collect();
            let targets = SnapTargets { guides: &[], anchors: &others };
            let target = snapper.snap_at_zoom(base_world + (pos - start), &targets, zoom);
            let d = target - base_world;
            let mut moved: Vec<(usize, usize)> = selected.to_vec();
            if !moved.contains(&(s, i)) {
                moved.push((s, i));
            }
            for &(ms, mi) in &moved {
                if let Some(a) = out.get_mut(ms).and_then(|sp| sp.anchors.get_mut(mi)) {
                    a.pos = inv * (world * a.pos + d);
                }
            }
            for &(ms, mi) in &moved {
                if let Some(sp) = out.get_mut(ms) {
                    SplineSolver::update_around(sp, mi);
                }
            }
        }
    }
    out
}

fn editable(g: &SceneGraph, id: NodeId) -> bool {
    let mut cur = g.get(id);
    if !cur.is_some_and(|n| matches!(n.kind, NodeKind::VectorPath { .. })) {
        return false;
    }
    while let Some(n) = cur {
        if n.locked || !n.visible {
            return false;
        }
        cur = n.parent.and_then(|p| g.get(p));
    }
    true
}

fn subpaths(g: &SceneGraph, id: NodeId) -> Option<Vec<SubPath>> {
    match &g.get(id)?.kind {
        NodeKind::VectorPath { subpaths, .. } => Some(subpaths.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Modifiers as M;
    use kurbo::{Rect, Size};
    use lamina_doc::lamina_scene::Node;
    use lamina_geom::primitives::{ellipse, rectangle};
    use lamina_geom::Anchor;

    const ZOOM: f64 = 10.0;

    fn setup(sp: Vec<SubPath>) -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(200.0, 200.0))).unwrap();
        let id = d.graph.insert(ab, 0, Node::vector_path("p", sp)).unwrap();
        (d, id)
    }

    fn ev(t: &mut DirectTool, d: &mut Document, e: InputEvent) {
        t.handle(&e, d, ZOOM).unwrap();
    }
    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }
    fn drag(t: &mut DirectTool, d: &mut Document, from: Point, to: Point, mods: M) {
        ev(t, d, InputEvent::Down { pos: from, mods });
        ev(t, d, InputEvent::Move { pos: to, mods });
        ev(t, d, InputEvent::Up { pos: to, mods });
    }
    fn sps(d: &Document, id: NodeId) -> Vec<SubPath> {
        subpaths(&d.graph, id).unwrap()
    }

    fn curve() -> SubPath {
        let mut sp = SubPath::new(
            vec![Anchor::smooth(p(0.0, 0.0)), Anchor::smooth(p(10.0, 10.0)), Anchor::smooth(p(20.0, 0.0))],
            false,
        );
        SplineSolver::solve_all(&mut sp);
        sp
    }

    #[test]
    fn displays_all_anchors_and_handles() {
        let (d, id) = setup(vec![curve()]);
        let mut t = DirectTool::new();
        t.set_node(&d.graph, Some(id));
        let v = t.display(&d.graph);
        assert_eq!(v.len(), 3);
        assert!(v[0].handle_in.is_none() && v[0].handle_out.is_some());
        assert!(v[1].handle_in.is_some() && v[1].handle_out.is_some());
    }

    #[test]
    fn handle_drag_moves_only_that_handle_and_marks_independent() {
        let (mut d, id) = setup(vec![curve()]);
        let mut t = DirectTool::new();
        t.set_node(&d.graph, Some(id));
        let before = sps(&d, id);
        let a = before[0].anchors[1];
        let hp = a.pos + a.handle_out;
        let depth = d.history.done().len();
        drag(&mut t, &mut d, hp, hp + Vec2::new(0.0, 4.0), M::NONE);
        assert_eq!(d.history.done().len(), depth + 1);
        let after = sps(&d, id)[0].anchors[1];
        assert_eq!(after.mode, AnchorMode::Independent);
        assert_eq!(after.handle_in, a.handle_in);
        assert!((after.handle_out - (a.handle_out + Vec2::new(0.0, 4.0))).hypot() < 1e-9);
        d.undo().unwrap();
        assert_eq!(sps(&d, id), before);
    }

    #[test]
    fn modifier_drag_moves_both_handles_symmetrically() {
        let (mut d, id) = setup(vec![curve()]);
        let mut t = DirectTool::new();
        t.set_node(&d.graph, Some(id));
        let a = sps(&d, id)[0].anchors[1];
        let hp = a.pos + a.handle_in;
        drag(&mut t, &mut d, hp, hp + Vec2::new(1.0, 3.0), M::ALT);
        let after = sps(&d, id)[0].anchors[1];
        assert_eq!(after.handle_in, -after.handle_out);
        assert!((after.handle_in - (a.handle_in + Vec2::new(1.0, 3.0))).hypot() < 1e-9);
    }

    #[test]
    fn anchor_drag_moves_selection_with_one_command() {
        let (mut d, id) = setup(vec![rectangle(Rect::new(0.0, 0.0, 10.0, 10.0))]);
        let mut t = DirectTool::new();
        t.set_node(&d.graph, Some(id));
        t.select_anchors(&d.graph, [(0, 0), (0, 1)]);
        let depth = d.history.done().len();
        ev(&mut t, &mut d, InputEvent::Down { pos: p(0.0, 0.0), mods: M::NONE });
        ev(&mut t, &mut d, InputEvent::Move { pos: p(3.0, 2.0), mods: M::NONE });
        assert!(t.preview().is_some());
        assert_eq!(sps(&d, id)[0].anchors[0].pos, p(0.0, 0.0));
        ev(&mut t, &mut d, InputEvent::Up { pos: p(3.0, 2.0), mods: M::NONE });
        assert_eq!(d.history.done().len(), depth + 1);
        let a = &sps(&d, id)[0].anchors;
        assert_eq!(a[0].pos, p(3.0, 2.0));
        assert_eq!(a[1].pos, p(13.0, 2.0));
        assert_eq!(a[2].pos, p(10.0, 10.0));
    }

    #[test]
    fn primitive_is_editable_without_conversion() {
        let (mut d, id) = setup(vec![ellipse(Rect::new(0.0, 0.0, 20.0, 10.0))]);
        let mut t = DirectTool::new();
        t.set_node(&d.graph, Some(id));
        let a = sps(&d, id)[0].anchors[0];
        let hp = a.pos + a.handle_out;
        drag(&mut t, &mut d, hp, hp + Vec2::new(2.0, 0.0), M::NONE);
        assert_ne!(sps(&d, id)[0].anchors[0].handle_out, a.handle_out);
    }

    #[test]
    fn delete_reconnects_and_removes_short_paths() {
        let (mut d, id) = setup(vec![rectangle(Rect::new(0.0, 0.0, 10.0, 10.0))]);
        let mut t = DirectTool::new();
        t.set_node(&d.graph, Some(id));
        t.select_anchors(&d.graph, [(0, 1)]);
        ev(&mut t, &mut d, InputEvent::Key { key: Key::Delete, mods: M::NONE });
        assert_eq!(sps(&d, id)[0].anchors.len(), 3);
        // Delete two more: fewer than two remain, so the Node goes.
        t.select_anchors(&d.graph, [(0, 0), (0, 1)]);
        ev(&mut t, &mut d, InputEvent::Key { key: Key::Delete, mods: M::NONE });
        assert!(!d.graph.contains(id));
        d.undo().unwrap();
        assert!(d.graph.contains(id));
        assert_eq!(sps(&d, id)[0].anchors.len(), 3);
    }

    #[test]
    fn align_and_simplify_are_single_commands() {
        let (mut d, id) = setup(vec![rectangle(Rect::new(0.0, 0.0, 10.0, 10.0))]);
        let mut t = DirectTool::new();
        t.set_node(&d.graph, Some(id));
        t.select_anchors(&d.graph, [(0, 2), (0, 3)]);
        t.align_selected(&mut d, AlignAxis::Vertical).unwrap();
        assert_eq!(d.history.done().len(), 1);
        let a = &sps(&d, id)[0].anchors;
        assert_eq!(a[2].pos.x, a[3].pos.x);

        let mut line = SubPath::new((0..6).map(|i| Anchor::corner(p(i as f64, 0.0))).collect(), false);
        SplineSolver::solve_all(&mut line);
        let (mut d2, id2) = setup(vec![line]);
        let mut t2 = DirectTool::new();
        t2.set_node(&d2.graph, Some(id2));
        t2.simplify_path(&mut d2, 0.01).unwrap();
        assert_eq!(d2.history.done().len(), 1);
        assert!(sps(&d2, id2)[0].anchors.len() < 6);
    }
}
