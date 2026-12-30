//! The Select tool: click and marquee selection, move, scale and rotate gestures, group and
//! ungroup (Req 3.10, 11.1 to 11.6).
//!
//! Gestures keep a live preview transform inside the tool and touch the document only on
//! release, where they emit exactly one [`Composite`] command (Req 4.5, 11.4).

use kurbo::{Affine, BezPath, Point, Rect, Shape};
use lamina_doc::lamina_scene::{lamina_geom, NodeId, NodeKind, SceneGraph};
use lamina_doc::{Command, CommandError, Composite, Document, Group, SetTransform, Ungroup};

use crate::input::{InputEvent, Key, Modifiers};
use crate::smart_guides::{self, SmartGuideSet, SmartSnapContext};
use crate::snap::Snapper;

/// Click hit tolerance in screen pixels.
pub const HIT_TOLERANCE_PX: f64 = 4.0;
/// Handle pick radius in screen pixels.
pub const HANDLE_RADIUS_PX: f64 = 6.0;
/// Pointer travel in screen pixels before a press becomes a drag.
const DRAG_THRESHOLD_PX: f64 = 3.0;
/// Distance of the rotate handle above the selection box, in screen pixels.
const ROTATE_OFFSET_PX: f64 = 20.0;
/// Rotation increment with Shift held.
const ROTATE_STEP: f64 = std::f64::consts::PI / 12.0;
/// Smallest absolute scale factor, which avoids singular transforms.
const MIN_SCALE: f64 = 1e-6;

/// Position of a scale handle on the selection box. `x` and `y` are 0, 0.5 or 1 across the box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HandleKind {
    pub x: f64,
    pub y: f64,
}

/// A transform handle of the selection box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Handle {
    Scale(HandleKind),
    Rotate,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Gesture {
    Move,
    Scale(HandleKind),
    Rotate,
}

#[derive(Clone, Debug)]
enum State {
    Idle,
    /// Pointer is down on a node; becomes a move once it travels far enough.
    Pressed { start: Point, hit: NodeId, collapse: bool, toggle_off: bool },
    /// Pointer is down on empty space.
    MarqueePending { start: Point },
    Marquee { start: Point, cur: Point, additive: bool },
    Dragging { gesture: Gesture, start: Point, bounds: Rect, origins: Vec<(NodeId, Affine)>, delta: Affine },
}

/// Select tool state machine.
#[derive(Clone, Debug)]
pub struct SelectTool {
    selection: Vec<NodeId>,
    state: State,
    /// Snap targets for moves; refreshed by the host between gestures.
    snap: Option<SmartSnapContext>,
    zoom: f64,
}

impl Default for SelectTool {
    fn default() -> Self {
        Self::new()
    }
}

impl SelectTool {
    pub fn new() -> Self {
        Self { selection: Vec::new(), state: State::Idle, snap: None, zoom: 1.0 }
    }

    /// Selected Nodes in selection order.
    pub fn selection(&self) -> &[NodeId] {
        &self.selection
    }

    /// Replace the selection (for example from the layers panel). Missing, hidden and locked
    /// Nodes are dropped (Req 3.10).
    pub fn set_selection(&mut self, g: &SceneGraph, ids: impl IntoIterator<Item = NodeId>) {
        self.selection.clear();
        for id in ids {
            if selectable(g, id) && !self.selection.contains(&id) {
                self.selection.push(id);
            }
        }
    }

    /// Marquee rectangle while one is being dragged.
    pub fn marquee(&self) -> Option<Rect> {
        match self.state {
            State::Marquee { start, cur, .. } => Some(Rect::from_points(start, cur)),
            _ => None,
        }
    }

    /// World transform applied by the gesture in progress, for preview drawing.
    pub fn preview_transform(&self) -> Option<Affine> {
        match self.state {
            State::Dragging { delta, .. } => Some(delta),
            _ => None,
        }
    }

    /// True while a gesture is in progress.
    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// World bounds of the selection, if any.
    pub fn selection_bounds(&self, g: &SceneGraph) -> Option<Rect> {
        self.selection.iter().filter_map(|id| node_bounds(g, *id)).reduce(|a, b| a.union(b))
    }

    /// Handles of the selection box with their world positions.
    pub fn handles(&self, g: &SceneGraph, zoom: f64) -> Vec<(Handle, Point)> {
        match self.selection_bounds(g) {
            Some(b) => handles_for(b, zoom),
            None => Vec::new(),
        }
    }

    /// The handle under `p`, if any.
    pub fn handle_at(&self, g: &SceneGraph, p: Point, zoom: f64) -> Option<Handle> {
        let radius = HANDLE_RADIUS_PX / zoom;
        self.handles(g, zoom)
            .into_iter()
            .find(|(_, hp)| (*hp - p).hypot() <= radius)
            .map(|(h, _)| h)
    }

    /// Process one event. `zoom` is screen pixels per world unit.
    pub fn handle(&mut self, ev: &InputEvent, doc: &mut Document, zoom: f64) -> Result<(), CommandError> {
        let zoom = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
        self.zoom = zoom;
        // Undo, redo or external edits may have removed or locked selected Nodes.
        let ids = std::mem::take(&mut self.selection);
        self.set_selection(&doc.graph, ids);

        match *ev {
            InputEvent::Down { pos, mods } => {
                self.on_down(doc, pos, mods, zoom);
                Ok(())
            }
            InputEvent::Move { pos, mods } => {
                self.on_move(doc, pos, mods, zoom);
                Ok(())
            }
            InputEvent::Up { pos, mods } => self.on_up(doc, pos, mods),
            InputEvent::DoubleClick { .. } => Ok(()),
            InputEvent::Key { key, mods } => self.on_key(doc, key, mods),
        }
    }

    fn on_down(&mut self, doc: &Document, pos: Point, mods: Modifiers, zoom: f64) {
        if let Some(h) = self.handle_at(&doc.graph, pos, zoom) {
            if let Some(bounds) = self.selection_bounds(&doc.graph) {
                let gesture = match h {
                    Handle::Scale(k) => Gesture::Scale(k),
                    Handle::Rotate => Gesture::Rotate,
                };
                self.begin_drag(&doc.graph, gesture, pos, bounds);
                return;
            }
        }
        match doc.graph.hit_test(pos, HIT_TOLERANCE_PX / zoom) {
            Some(hit) => {
                let selected = self.selection.contains(&hit);
                let (mut collapse, mut toggle_off) = (false, false);
                if mods.shift {
                    if selected {
                        toggle_off = true;
                    } else {
                        self.selection.push(hit);
                    }
                } else if selected {
                    collapse = self.selection.len() > 1;
                } else {
                    self.selection = vec![hit];
                }
                self.state = State::Pressed { start: pos, hit, collapse, toggle_off };
            }
            None => self.state = State::MarqueePending { start: pos },
        }
    }

    fn begin_drag(&mut self, g: &SceneGraph, gesture: Gesture, start: Point, bounds: Rect) {
        let origins = top_level(g, &self.selection)
            .into_iter()
            .filter_map(|id| g.get(id).map(|n| (id, n.transform)))
            .collect();
        self.state = State::Dragging { gesture, start, bounds, origins, delta: Affine::IDENTITY };
    }

    fn on_move(&mut self, doc: &Document, pos: Point, mods: Modifiers, zoom: f64) {
        let threshold = DRAG_THRESHOLD_PX / zoom;
        match &mut self.state {
            State::Pressed { start, .. } => {
                if (pos - *start).hypot() > threshold {
                    let start = *start;
                    if let Some(bounds) = self.selection_bounds(&doc.graph) {
                        self.begin_drag(&doc.graph, Gesture::Move, start, bounds);
                        self.update_drag(pos, mods);
                    } else {
                        self.state = State::Idle;
                    }
                }
            }
            State::MarqueePending { start } => {
                if (pos - *start).hypot() > threshold {
                    self.state = State::Marquee { start: *start, cur: pos, additive: mods.shift };
                }
            }
            State::Marquee { cur, additive, .. } => {
                *cur = pos;
                *additive = mods.shift;
            }
            State::Dragging { .. } => self.update_drag(pos, mods),
            State::Idle => {}
        }
    }

    fn update_drag(&mut self, pos: Point, mods: Modifiers) {
        if let State::Dragging { gesture, start, bounds, .. } = self.state {
            let t = self.drag_transform(gesture, start, pos, bounds, mods);
            if let State::Dragging { delta, .. } = &mut self.state {
                *delta = t;
            }
        }
    }

    /// Gesture transform, with moves corrected to guides, alignments and equal gaps (Req 3).
    fn drag_transform(&self, g: Gesture, start: Point, pos: Point, bounds: Rect, mods: Modifiers) -> Affine {
        let t = gesture_transform(g, start, pos, bounds, mods);
        let (Gesture::Move, Some(ctx)) = (g, &self.snap) else {
            return t;
        };
        let moved = bounds + t.translation();
        let mut c = ctx.move_correction(moved, self.zoom);
        if mods.shift {
            // Keep a constrained axis constrained.
            if t.translation().x == 0.0 {
                c.x = 0.0;
            }
            if t.translation().y == 0.0 {
                c.y = 0.0;
            }
        }
        Affine::translate(t.translation() + c)
    }

    /// Sets (or clears) the snap targets used while moving. Call between gestures.
    pub fn set_snap_context(&mut self, ctx: Option<SmartSnapContext>) {
        self.snap = ctx;
    }

    /// Smart guides and spacing indicators for the move in progress (Req 3.1, 3.2, 34.4).
    pub fn smart_guides(&self) -> Option<SmartGuideSet> {
        let State::Dragging { gesture: Gesture::Move, bounds, delta, .. } = &self.state else {
            return None;
        };
        let ctx = self.snap.as_ref().filter(|c| c.snapper.settings.enabled)?;
        let moved = *bounds + delta.translation();
        Some(smart_guides::detect(moved, &ctx.others, Snapper::threshold_world(self.zoom)))
    }

    /// Bounds of the selection including the gesture in progress.
    pub fn live_selection_bounds(&self, g: &SceneGraph) -> Option<Rect> {
        let b = self.selection_bounds(g)?;
        Some(match &self.state {
            State::Dragging { gesture: Gesture::Move, delta, .. } => b + delta.translation(),
            _ => b,
        })
    }

    fn on_up(&mut self, doc: &mut Document, pos: Point, mods: Modifiers) -> Result<(), CommandError> {
        let state = std::mem::replace(&mut self.state, State::Idle);
        match state {
            State::Idle => Ok(()),
            State::Pressed { hit, collapse, toggle_off, .. } => {
                if toggle_off {
                    self.selection.retain(|id| *id != hit);
                } else if collapse {
                    self.selection = vec![hit];
                }
                Ok(())
            }
            State::MarqueePending { .. } => {
                if !mods.shift {
                    self.selection.clear();
                }
                Ok(())
            }
            State::Marquee { start, additive, .. } => {
                let ids = doc.graph.nodes_in_rect(Rect::from_points(start, pos));
                if additive {
                    let mut all = self.selection.clone();
                    all.extend(ids);
                    self.set_selection(&doc.graph, all);
                } else {
                    self.set_selection(&doc.graph, ids);
                }
                Ok(())
            }
            State::Dragging { gesture, start, bounds, origins, .. } => {
                let t = self.drag_transform(gesture, start, pos, bounds, mods);
                commit_transform(doc, &origins, t)
            }
        }
    }

    fn on_key(&mut self, doc: &mut Document, key: Key, mods: Modifiers) -> Result<(), CommandError> {
        match key {
            Key::Escape => {
                self.state = State::Idle;
                Ok(())
            }
            Key::Char('g') if mods.ctrl && mods.shift => self.ungroup_selection(doc),
            Key::Char('g') if mods.ctrl => self.group_selection(doc),
            _ => Ok(()),
        }
    }

    /// Group the selection as one undoable step (Req 11.5). The new Group becomes the selection.
    pub fn group_selection(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        let ids = top_level(&doc.graph, &self.selection);
        if ids.is_empty() {
            return Ok(());
        }
        let first = ids[0];
        doc.execute(Box::new(Group::new(ids, "Group")))?;
        // Members were reparented into the new Group, so it is the parent of any of them.
        let group = doc.graph.get(first).and_then(|n| n.parent);
        self.selection = group.into_iter().collect();
        Ok(())
    }

    /// Ungroup every selected Group as one undoable step (Req 11.6). The released children
    /// become the selection.
    pub fn ungroup_selection(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        let groups: Vec<NodeId> = self
            .selection
            .iter()
            .copied()
            .filter(|id| doc.graph.get(*id).is_some_and(|n| matches!(n.kind, NodeKind::Group)))
            .collect();
        if groups.is_empty() {
            return Ok(());
        }
        let children: Vec<NodeId> =
            groups.iter().flat_map(|g| doc.graph.get(*g).map(|n| n.children.clone()).unwrap_or_default()).collect();
        let cmds: Vec<Box<dyn Command>> =
            groups.into_iter().map(|g| Box::new(Ungroup::new(g)) as Box<dyn Command>).collect();
        doc.execute(Box::new(Composite::new(cmds)))?;
        self.selection = children;
        Ok(())
    }
}

/// True if the Node exists, is visible and neither it nor an ancestor is locked.
fn selectable(g: &SceneGraph, id: NodeId) -> bool {
    if id == g.root() {
        return false;
    }
    let mut cur = g.get(id);
    if cur.is_none() {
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

/// Selected ids that have no selected ancestor, so a transform is applied once per subtree.
fn top_level(g: &SceneGraph, ids: &[NodeId]) -> Vec<NodeId> {
    ids.iter()
        .copied()
        .filter(|id| {
            let mut cur = g.get(*id).and_then(|n| n.parent);
            while let Some(p) = cur {
                if ids.contains(&p) {
                    return false;
                }
                cur = g.get(p).and_then(|n| n.parent);
            }
            true
        })
        .collect()
}

/// World-space bounds of a Node and its descendants (vector paths only).
pub fn node_bounds(g: &SceneGraph, id: NodeId) -> Option<Rect> {
    let n = g.get(id)?;
    let mut out: Option<Rect> = None;
    if let NodeKind::VectorPath { subpaths, .. } = &n.kind {
        let mut path = BezPath::new();
        for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
            path.extend(lamina_geom::to_bez_path(sp).elements().iter().copied());
        }
        if !path.elements().is_empty() {
            let b = (g.world_transform(id) * path).bounding_box();
            if b.x0.is_finite() && b.y0.is_finite() && b.x1.is_finite() && b.y1.is_finite() {
                out = Some(b);
            }
        }
    }
    for c in &n.children {
        if let Some(b) = node_bounds(g, *c) {
            out = Some(out.map_or(b, |o| o.union(b)));
        }
    }
    out
}

fn handles_for(b: Rect, zoom: f64) -> Vec<(Handle, Point)> {
    let mut v = Vec::with_capacity(9);
    for &y in &[0.0, 0.5, 1.0] {
        for &x in &[0.0, 0.5, 1.0] {
            if x == 0.5 && y == 0.5 {
                continue;
            }
            let p = Point::new(b.x0 + x * b.width(), b.y0 + y * b.height());
            v.push((Handle::Scale(HandleKind { x, y }), p));
        }
    }
    v.push((Handle::Rotate, Point::new((b.x0 + b.x1) * 0.5, b.y0 - ROTATE_OFFSET_PX / zoom)));
    // Rotate is listed last, but pick it first when it overlaps a scale handle.
    v.rotate_right(1);
    v
}

/// World-space transform produced by dragging from `start` to `pos`.
fn gesture_transform(g: Gesture, start: Point, pos: Point, bounds: Rect, mods: Modifiers) -> Affine {
    match g {
        Gesture::Move => {
            let mut d = pos - start;
            if mods.shift {
                if d.x.abs() >= d.y.abs() {
                    d.y = 0.0;
                } else {
                    d.x = 0.0;
                }
            }
            Affine::translate(d)
        }
        Gesture::Scale(k) => {
            let handle = Point::new(bounds.x0 + k.x * bounds.width(), bounds.y0 + k.y * bounds.height());
            let pivot = Point::new(bounds.x0 + (1.0 - k.x) * bounds.width(), bounds.y0 + (1.0 - k.y) * bounds.height());
            let factor = |edge: bool, h: f64, p: f64, cur: f64| {
                let den = h - p;
                if edge || den.abs() < 1e-9 {
                    1.0
                } else {
                    clamp_scale((cur - p) / den)
                }
            };
            let mut sx = factor(k.x == 0.5, handle.x, pivot.x, pos.x);
            let mut sy = factor(k.y == 0.5, handle.y, pivot.y, pos.y);
            if mods.shift && k.x != 0.5 && k.y != 0.5 {
                let s = if (sx - 1.0).abs() >= (sy - 1.0).abs() { sx } else { sy };
                sx = s;
                sy = s;
            }
            Affine::translate(pivot.to_vec2())
                * Affine::scale_non_uniform(sx, sy)
                * Affine::translate(-pivot.to_vec2())
        }
        Gesture::Rotate => {
            let c = bounds.center();
            let a0 = (start - c).atan2();
            let a1 = (pos - c).atan2();
            if (start - c).hypot() < 1e-9 || (pos - c).hypot() < 1e-9 {
                return Affine::IDENTITY;
            }
            let mut angle = a1 - a0;
            if mods.shift {
                angle = (angle / ROTATE_STEP).round() * ROTATE_STEP;
            }
            Affine::translate(c.to_vec2()) * Affine::rotate(angle) * Affine::translate(-c.to_vec2())
        }
    }
}

fn clamp_scale(s: f64) -> f64 {
    if !s.is_finite() {
        1.0
    } else if s.abs() < MIN_SCALE {
        MIN_SCALE.copysign(if s == 0.0 { 1.0 } else { s })
    } else {
        s
    }
}

/// Execute one Composite that applies the world transform `t` to every origin Node.
fn commit_transform(doc: &mut Document, origins: &[(NodeId, Affine)], t: Affine) -> Result<(), CommandError> {
    let is_identity = t.as_coeffs().iter().zip(Affine::IDENTITY.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-12);
    if is_identity || origins.is_empty() {
        return Ok(());
    }
    let mut cmds: Vec<Box<dyn Command>> = Vec::new();
    for (id, local) in origins {
        let Some(parent) = doc.graph.get(*id).and_then(|n| n.parent) else { continue };
        let pw = doc.graph.world_transform(parent);
        if pw.determinant().abs() < 1e-12 {
            continue;
        }
        let new_local = pw.inverse() * t * pw * *local;
        cmds.push(Box::new(SetTransform::new(*id, new_local)));
    }
    if cmds.is_empty() {
        return Ok(());
    }
    doc.execute(Box::new(Composite::new(cmds)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Modifiers as M;
    use lamina_doc::lamina_scene::{Fill, FillRule, Node, Rgba};
    use lamina_geom::{Anchor, SubPath};
    use kurbo::{Size, Vec2};

    const ZOOM: f64 = 10.0;

    fn square(x: f64, y: f64, s: f64) -> Vec<SubPath> {
        vec![SubPath::new(
            vec![
                Anchor::corner(Point::new(x, y)),
                Anchor::corner(Point::new(x + s, y)),
                Anchor::corner(Point::new(x + s, y + s)),
                Anchor::corner(Point::new(x, y + s)),
            ],
            true,
        )]
    }

    fn add_square(d: &mut Document, parent: NodeId, x: f64, y: f64, s: f64) -> NodeId {
        let mut n = Node::vector_path("p", square(x, y, s));
        if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
            *fill = Some(Fill { color: Rgba::BLACK, rule: FillRule::NonZero });
        }
        let idx = d.graph.get(parent).unwrap().children.len();
        d.graph.insert(parent, idx, n).unwrap()
    }

    /// Artboard with squares A (0..10), B (20..30) and C (40..50).
    fn setup() -> (Document, NodeId, [NodeId; 3]) {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(200.0, 200.0))).unwrap();
        let a = add_square(&mut d, ab, 0.0, 0.0, 10.0);
        let b = add_square(&mut d, ab, 20.0, 0.0, 10.0);
        let c = add_square(&mut d, ab, 40.0, 0.0, 10.0);
        (d, ab, [a, b, c])
    }

    fn down(t: &mut SelectTool, d: &mut Document, x: f64, y: f64, mods: M) {
        t.handle(&InputEvent::Down { pos: Point::new(x, y), mods }, d, ZOOM).unwrap();
    }
    fn mv(t: &mut SelectTool, d: &mut Document, x: f64, y: f64, mods: M) {
        t.handle(&InputEvent::Move { pos: Point::new(x, y), mods }, d, ZOOM).unwrap();
    }
    fn up(t: &mut SelectTool, d: &mut Document, x: f64, y: f64, mods: M) {
        t.handle(&InputEvent::Up { pos: Point::new(x, y), mods }, d, ZOOM).unwrap();
    }
    fn click(t: &mut SelectTool, d: &mut Document, x: f64, y: f64, mods: M) {
        down(t, d, x, y, mods);
        up(t, d, x, y, mods);
    }

    #[test]
    fn click_selects_topmost_and_empty_click_clears() {
        let (mut d, _, [a, b, _]) = setup();
        let mut t = SelectTool::new();
        click(&mut t, &mut d, 5.0, 5.0, M::NONE);
        assert_eq!(t.selection(), &[a]);
        click(&mut t, &mut d, 25.0, 5.0, M::NONE);
        assert_eq!(t.selection(), &[b]);
        click(&mut t, &mut d, 100.0, 100.0, M::NONE);
        assert!(t.selection().is_empty());
    }

    #[test]
    fn shift_click_toggles() {
        let (mut d, _, [a, b, _]) = setup();
        let mut t = SelectTool::new();
        click(&mut t, &mut d, 5.0, 5.0, M::NONE);
        click(&mut t, &mut d, 25.0, 5.0, M::SHIFT);
        assert_eq!(t.selection(), &[a, b]);
        click(&mut t, &mut d, 5.0, 5.0, M::SHIFT);
        assert_eq!(t.selection(), &[b]);
    }

    #[test]
    fn locked_and_hidden_nodes_cannot_be_selected() {
        let (mut d, _, [a, b, c]) = setup();
        d.execute(Box::new(lamina_doc::SetLocked::new(a, true))).unwrap();
        d.execute(Box::new(lamina_doc::SetVisibility::new(b, false))).unwrap();
        let mut t = SelectTool::new();
        click(&mut t, &mut d, 5.0, 5.0, M::NONE);
        assert!(t.selection().is_empty());
        down(&mut t, &mut d, -5.0, -5.0, M::NONE);
        mv(&mut t, &mut d, 60.0, 20.0, M::NONE);
        up(&mut t, &mut d, 60.0, 20.0, M::NONE);
        assert_eq!(t.selection(), &[c]);
        t.set_selection(&d.graph, [a, b, c]);
        assert_eq!(t.selection(), &[c]);
    }

    #[test]
    fn marquee_selects_intersecting_nodes() {
        let (mut d, _, [a, b, _]) = setup();
        let mut t = SelectTool::new();
        down(&mut t, &mut d, -5.0, -5.0, M::NONE);
        mv(&mut t, &mut d, 22.0, 20.0, M::NONE);
        assert!(t.marquee().is_some());
        up(&mut t, &mut d, 22.0, 20.0, M::NONE);
        assert_eq!(t.selection(), &[a, b]);
        assert!(t.marquee().is_none());
    }

    #[test]
    fn move_is_a_single_undoable_command() {
        let (mut d, _, [a, b, _]) = setup();
        let mut t = SelectTool::new();
        t.set_selection(&d.graph, [a, b]);
        let before = d.graph.clone();
        let depth = d.history.done().len();
        down(&mut t, &mut d, 5.0, 5.0, M::NONE);
        mv(&mut t, &mut d, 10.0, 5.0, M::NONE);
        mv(&mut t, &mut d, 15.0, 8.0, M::NONE);
        assert!(t.preview_transform().is_some());
        // Graph is untouched until release.
        assert_eq!(d.graph.get(a).unwrap().transform, before.get(a).unwrap().transform);
        up(&mut t, &mut d, 15.0, 8.0, M::NONE);
        assert_eq!(d.history.done().len(), depth + 1);
        assert_eq!(d.graph.get(a).unwrap().transform, Affine::translate(Vec2::new(10.0, 3.0)));
        assert_eq!(d.graph.get(b).unwrap().transform, Affine::translate(Vec2::new(10.0, 3.0)));
        d.undo().unwrap();
        assert_eq!(d.graph.get(a).unwrap().transform, Affine::IDENTITY);
        assert_eq!(d.graph.get(b).unwrap().transform, Affine::IDENTITY);
    }

    #[test]
    fn move_snaps_to_guides_and_reports_smart_guides() {
        let (mut d, _, [a, b, _]) = setup();
        let mut t = SelectTool::new();
        t.set_selection(&d.graph, [a]);
        let others = smart_guides::snap_candidates(&d.graph, &[a]);
        assert_eq!(others.len(), 2);
        t.set_snap_context(Some(SmartSnapContext { guides: vec![crate::Guide::Vertical(98.4)], others, snapper: Snapper::default() }));
        down(&mut t, &mut d, 5.0, 5.0, M::NONE);
        // Right edge would land at 98: snaps 0.4 units to the guide at 98.4 (threshold 0.6).
        mv(&mut t, &mut d, 93.0, 5.0, M::NONE);
        assert_eq!(t.preview_transform().unwrap().translation(), Vec2::new(88.4, 0.0));
        let set = t.smart_guides().unwrap();
        assert!(set.guides.iter().any(|g| !g.vertical && g.position == 0.0));
        up(&mut t, &mut d, 93.0, 5.0, M::NONE);
        assert_eq!(d.graph.get(a).unwrap().transform, Affine::translate(Vec2::new(88.4, 0.0)));
        assert_eq!(d.graph.get(b).unwrap().transform, Affine::IDENTITY);
    }

    #[test]
    fn escape_cancels_gesture() {
        let (mut d, _, [a, _, _]) = setup();
        let mut t = SelectTool::new();
        down(&mut t, &mut d, 5.0, 5.0, M::NONE);
        mv(&mut t, &mut d, 30.0, 5.0, M::NONE);
        t.handle(&InputEvent::Key { key: Key::Escape, mods: M::NONE }, &mut d, ZOOM).unwrap();
        up(&mut t, &mut d, 30.0, 5.0, M::NONE);
        assert_eq!(d.graph.get(a).unwrap().transform, Affine::IDENTITY);
        assert!(d.history.done().is_empty());
    }

    #[test]
    fn corner_scale_handle_scales_about_opposite_corner() {
        let (mut d, _, [a, _, _]) = setup();
        let mut t = SelectTool::new();
        t.set_selection(&d.graph, [a]);
        // Bottom-right handle at (10, 10); drag to (20, 20) doubles the size about (0, 0).
        down(&mut t, &mut d, 10.0, 10.0, M::NONE);
        mv(&mut t, &mut d, 20.0, 20.0, M::NONE);
        up(&mut t, &mut d, 20.0, 20.0, M::NONE);
        let b = node_bounds(&d.graph, a).unwrap();
        assert!((b.x0 - 0.0).abs() < 1e-9 && (b.y0 - 0.0).abs() < 1e-9);
        assert!((b.x1 - 20.0).abs() < 1e-9 && (b.y1 - 20.0).abs() < 1e-9);
        assert_eq!(d.history.done().len(), 1);
    }

    #[test]
    fn rotate_handle_rotates_about_center() {
        let (mut d, _, [a, _, _]) = setup();
        let mut t = SelectTool::new();
        t.set_selection(&d.graph, [a]);
        // Rotate handle sits 20 screen px (2 world units) above the top edge at x = 5.
        down(&mut t, &mut d, 5.0, -2.0, M::NONE);
        // Move to the right of center: a quarter turn clockwise on screen.
        mv(&mut t, &mut d, 25.0, 5.0, M::NONE);
        up(&mut t, &mut d, 25.0, 5.0, M::NONE);
        let b = node_bounds(&d.graph, a).unwrap();
        assert!((b.center().x - 5.0).abs() < 1e-9 && (b.center().y - 5.0).abs() < 1e-9);
        assert!((b.width() - 10.0).abs() < 1e-6 && (b.height() - 10.0).abs() < 1e-6);
        let rot = d.graph.get(a).unwrap().transform.as_coeffs();
        // Quarter turn: a ~ 0, b ~ +/-1.
        assert!(rot[0].abs() < 1e-9 && (rot[1].abs() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn group_and_ungroup_preserve_world_positions_and_undo() {
        let (mut d, ab, [a, b, c]) = setup();
        let mut t = SelectTool::new();
        t.set_selection(&d.graph, [a, c]);
        let before = d.graph.clone();
        t.handle(&InputEvent::Key { key: Key::Char('g'), mods: M::CTRL }, &mut d, ZOOM).unwrap();
        assert_eq!(d.history.done().len(), 1);
        let g = d.graph.get(a).unwrap().parent.unwrap();
        assert_ne!(g, ab);
        assert_eq!(t.selection(), &[g]);
        // The group sits at the topmost member's z position (above c, so above b).
        let kids = &d.graph.get(ab).unwrap().children;
        assert_eq!(kids, &vec![b, g]);

        // Move the group, then ungroup: children keep world positions.
        down(&mut t, &mut d, 5.0, 5.0, M::NONE);
        mv(&mut t, &mut d, 5.0, 15.0, M::NONE);
        up(&mut t, &mut d, 5.0, 15.0, M::NONE);
        let moved = node_bounds(&d.graph, a).unwrap();
        assert!((moved.y0 - 10.0).abs() < 1e-9);
        t.set_selection(&d.graph, [g]);
        t.handle(&InputEvent::Key { key: Key::Char('g'), mods: M::CTRL_SHIFT }, &mut d, ZOOM).unwrap();
        assert_eq!(d.graph.get(a).unwrap().parent, Some(ab));
        assert_eq!(node_bounds(&d.graph, a).unwrap(), moved);
        assert_eq!(t.selection().len(), 2);
        assert!(!d.graph.contains(g));

        d.undo().unwrap();
        d.undo().unwrap();
        d.undo().unwrap();
        // The id counter is not rewound by undo, so compare the nodes only.
        let sorted = |g: &SceneGraph| {
            let mut v: Vec<_> = g.iter().cloned().collect();
            v.sort_by_key(|n| n.id);
            v
        };
        assert_eq!(sorted(&d.graph), sorted(&before));
    }
}
