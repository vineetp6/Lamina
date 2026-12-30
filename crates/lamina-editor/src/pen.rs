//! The Quick Pen tool: click to place auto-smoothed anchors, live preview, Corner/Smooth
//! toggling, closing, and segment sculpting (Req 5, 6, 7, 8).
//!
//! A path being drawn lives inside the tool in world coordinates and reaches the document only
//! on commit, as one [`InsertNode`] command (Req 5.7, 5.8). Sculpting and anchor toggling on an
//! existing path set with [`QuickPenTool::set_target`] each emit exactly one command.

use kurbo::{Affine, CubicBez, ParamCurve, Point, Vec2};
use lamina_doc::lamina_scene::lamina_geom::insert::{healing_delete, DeleteOutcome};
use lamina_doc::lamina_scene::lamina_geom::sculpt::{segment_count, segment_cubic};
use lamina_doc::lamina_scene::lamina_geom::{Anchor, AnchorMode, SplineSolver, SubPath};
use lamina_doc::lamina_scene::{Node, NodeId, NodeKind, Rgba, SceneGraph, Stroke};
use lamina_doc::{CommandError, Document, InsertAnchor, InsertNode, RemoveNode, SetAnchorMode, SetPathGeometry};

use crate::input::{InputEvent, Key, Modifiers};
use crate::snap::{Guide, SnapTargets, Snapper};

/// Anchor pick radius in screen pixels.
pub const ANCHOR_HIT_PX: f64 = 6.0;
/// Segment pick distance in screen pixels.
pub const SEGMENT_HIT_PX: f64 = 4.0;
/// Smallest and largest grab parameter used for sculpting.
const T_MIN: f64 = 1e-3;

/// Live preview of the next segment (Req 6.1, 6.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preview {
    /// Segment from the last anchor to the cursor.
    pub segment: CubicBez,
    /// Index and re-solved state of the last anchor.
    pub last_anchor: Option<(usize, Anchor)>,
}

/// Segment under the cursor with the point where a click would insert an anchor (Req 1.4).
/// Geometry is in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SegmentHover {
    pub node: NodeId,
    pub subpath: usize,
    pub segment: usize,
    /// Parameter of the insertion point on the segment.
    pub t: f64,
    /// Insertion point.
    pub point: Point,
    /// The segment to highlight.
    pub curve: CubicBez,
}

/// An open path being continued from one of its ends (Req 2.2). While drawing, the path is held
/// in world coordinates with the drawing end last.
#[derive(Clone, Debug)]
struct Resume {
    node: NodeId,
    subpath: usize,
    /// True when drawing continues from the first anchor (the path is held reversed).
    from_start: bool,
    to_local: Affine,
    original: SubPath,
}

#[derive(Clone, Debug)]
enum State {
    Idle,
    Drawing {
        path: SubPath,
        parent: NodeId,
        /// Transform that maps world coordinates into the parent's local space.
        to_parent: Affine,
        cursor: Option<Point>,
        corner_preview: bool,
        resume: Option<Resume>,
    },
    /// Ctrl/Cmd-drag of an anchor: drags out its handles and makes it Independent (Req 2.4).
    Handle {
        node: NodeId,
        subpath: usize,
        anchor: usize,
        to_local: Affine,
        subpaths: Vec<SubPath>,
        working: SubPath,
        moved: bool,
    },
    Sculpting {
        node: NodeId,
        subpath: usize,
        seg: usize,
        t: f64,
        to_local: Affine,
        subpaths: Vec<SubPath>,
        working: SubPath,
        moved: bool,
        /// True once the pointer moved, so a plain click can be told from a drag.
        dragged: bool,
    },
}

/// Quick Pen tool state machine.
#[derive(Clone, Debug)]
pub struct QuickPenTool {
    state: State,
    /// Snapping configuration; anchors of the path in progress are always snap targets.
    pub snapper: Snapper,
    pub guides: Vec<Guide>,
    /// Container (Artboard or Group) that receives new paths. Falls back to the first Artboard.
    pub parent: Option<NodeId>,
    /// Style of newly created paths.
    pub stroke: Option<Stroke>,
    /// Keep both handles equal in length and opposite in direction while dragging them (Req 2.5).
    pub symmetric: bool,
    target: Option<NodeId>,
    last_committed: Option<NodeId>,
    hover: Option<SegmentHover>,
    selected: Option<(NodeId, usize, usize)>,
}

impl Default for QuickPenTool {
    fn default() -> Self {
        Self::new()
    }
}

impl QuickPenTool {
    pub fn new() -> Self {
        Self {
            state: State::Idle,
            snapper: Snapper::default(),
            guides: Vec::new(),
            parent: None,
            stroke: Some(Stroke::new(Rgba::BLACK, 1.0)),
            symmetric: false,
            target: None,
            last_committed: None,
            hover: None,
            selected: None,
        }
    }

    /// Set the selected Vector_Path that sculpt and toggle gestures act on.
    pub fn set_target(&mut self, id: Option<NodeId>) {
        if self.target != id {
            self.selected = None;
            self.hover = None;
        }
        self.target = id;
    }

    /// Segment under the cursor and the insertion point, for the viewport highlight (Req 1.4).
    pub fn segment_hover(&self) -> Option<&SegmentHover> {
        self.hover.as_ref()
    }

    /// The selected anchor of the target path: Node, sub-path and anchor index.
    pub fn selected_anchor(&self) -> Option<(NodeId, usize, usize)> {
        self.selected
    }

    /// Id of the Node created by the most recent commit.
    pub fn last_committed(&self) -> Option<NodeId> {
        self.last_committed
    }

    /// True while a path is being drawn or a sculpt gesture is in progress.
    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// The open path being drawn, in world coordinates.
    pub fn drawing_path(&self) -> Option<&SubPath> {
        match &self.state {
            State::Drawing { path, .. } => Some(path),
            _ => None,
        }
    }

    /// Preview segment from the last anchor to the cursor (Req 6.1, 6.2, 6.4).
    pub fn preview(&self) -> Option<Preview> {
        match &self.state {
            State::Drawing { path, cursor: Some(c), corner_preview, .. } if !path.anchors.is_empty() => {
                let mode = if *corner_preview { AnchorMode::Corner } else { AnchorMode::Smooth };
                let (segment, last_anchor) = SplineSolver::preview_segment_with_mode(path, *c, mode);
                Some(Preview { segment, last_anchor })
            }
            _ => None,
        }
    }

    /// Path being sculpted or whose handles are dragged, in the target Node's local space, for preview drawing.
    pub fn sculpt_preview(&self) -> Option<(NodeId, usize, &SubPath)> {
        match &self.state {
            State::Sculpting { node, subpath, working, .. } | State::Handle { node, subpath, working, .. } => {
                Some((*node, *subpath, working))
            }
            _ => None,
        }
    }

    /// Commit the path in progress (also used when another tool is selected, Req 5.7).
    /// Paths with fewer than two anchors are discarded. Returns the new Node, if any.
    pub fn finish(&mut self, doc: &mut Document) -> Result<Option<NodeId>, CommandError> {
        self.hover = None;
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Drawing { path, resume: Some(r), .. } => {
                let mut path = path;
                if r.from_start {
                    reverse_path(&mut path);
                }
                let path = map_path(&path, r.to_local);
                if path.anchors.len() == r.original.anchors.len() && path.closed == r.original.closed {
                    return Ok(None);
                }
                let mut subpaths = subpaths_of(&doc.graph, r.node).to_vec();
                let Some(slot) = subpaths.get_mut(r.subpath) else { return Ok(None) };
                *slot = path;
                doc.execute(Box::new(SetPathGeometry::new(r.node, subpaths)))?;
                self.last_committed = Some(r.node);
                Ok(Some(r.node))
            }
            State::Drawing { path, parent, to_parent, .. } => {
                if path.anchors.len() < 2 {
                    return Ok(None);
                }
                let mut node = Node::vector_path("Path", vec![path]);
                if let NodeKind::VectorPath { stroke, .. } = &mut node.kind {
                    *stroke = self.stroke;
                }
                node.transform = to_parent;
                let index = doc.graph.get(parent).map_or(0, |n| n.children.len());
                doc.execute(Box::new(InsertNode::new(parent, index, node)))?;
                let id = doc.graph.get(parent).and_then(|n| n.children.last().copied());
                self.last_committed = id;
                Ok(id)
            }
            // A sculpt cancelled by a tool switch changes nothing.
            State::Sculpting { .. } | State::Handle { .. } | State::Idle => Ok(None),
        }
    }

    /// Discard whatever is in progress without touching the document.
    pub fn cancel(&mut self) {
        self.state = State::Idle;
    }

    /// Process one event. `zoom` is screen pixels per world unit.
    pub fn handle(&mut self, ev: &InputEvent, doc: &mut Document, zoom: f64) -> Result<(), CommandError> {
        let zoom = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
        match *ev {
            InputEvent::Down { pos, mods } => self.on_down(doc, pos, mods, zoom),
            InputEvent::Move { pos, mods } => {
                self.on_move(doc, pos, mods, zoom);
                Ok(())
            }
            InputEvent::Up { .. } => self.on_up(doc),
            InputEvent::DoubleClick { pos, .. } => self.on_double_click(doc, pos, zoom),
            InputEvent::Key { key, .. } => match key {
                Key::Enter => self.finish(doc).map(|_| ()),
                Key::Escape => {
                    if matches!(self.state, State::Sculpting { .. } | State::Handle { .. }) {
                        self.cancel();
                        Ok(())
                    } else {
                        self.finish(doc).map(|_| ())
                    }
                }
                Key::Delete => self.delete_selected(doc),
                _ => Ok(()),
            },
        }
    }

    /// Healing delete of the selected anchor as one command (Req 2.1, 2.6).
    fn delete_selected(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        if !matches!(self.state, State::Idle) {
            return Ok(());
        }
        let Some((id, sp, ai)) = self.selected.take() else { return Ok(()) };
        if !editable_path(&doc.graph, id) {
            return Ok(());
        }
        let mut subpaths = subpaths_of(&doc.graph, id).to_vec();
        let Some(path) = subpaths.get_mut(sp) else { return Ok(()) };
        if ai >= path.anchors.len() {
            return Ok(());
        }
        match healing_delete(path, &[ai]) {
            DeleteOutcome::Updated => doc.execute(Box::new(SetPathGeometry::new(id, subpaths))),
            DeleteOutcome::RemovePath if subpaths.len() > 1 => {
                subpaths.remove(sp);
                doc.execute(Box::new(SetPathGeometry::new(id, subpaths)))
            }
            DeleteOutcome::RemovePath => doc.execute(Box::new(RemoveNode::new(id))),
        }
    }

    fn snap(&self, p: Point, zoom: f64) -> Point {
        let anchors: Vec<Point> = match &self.state {
            State::Drawing { path, .. } => path.anchors.iter().map(|a| a.pos).collect(),
            _ => Vec::new(),
        };
        let targets = SnapTargets { guides: &self.guides, anchors: &anchors };
        self.snapper.snap_at_zoom(p, &targets, zoom)
    }

    fn on_down(&mut self, doc: &mut Document, pos: Point, mods: Modifiers, zoom: f64) -> Result<(), CommandError> {
        let hit_r = ANCHOR_HIT_PX / zoom;
        self.hover = None;
        if let State::Drawing { path, .. } = &mut self.state {
            let hit = path.anchors.iter().position(|a| a.pos.distance(pos) <= hit_r);
            if let Some(i) = hit {
                let mut close = false;
                if mods.alt {
                    SplineSolver::toggle_mode(path, i);
                } else if i == 0 && path.anchors.len() >= 3 {
                    path.closed = true;
                    let last = path.anchors.len() - 1;
                    SplineSolver::update_around(path, 0);
                    SplineSolver::update_around(path, last);
                    close = true;
                }
                // A plain click on any other existing anchor adds nothing, so a double click
                // never leaves a duplicate anchor behind.
                if close {
                    self.finish(doc)?;
                }
                return Ok(());
            }
            let p = self.snap(pos, zoom);
            if let State::Drawing { path, cursor, corner_preview, .. } = &mut self.state {
                let mode = if mods.alt { AnchorMode::Corner } else { AnchorMode::Smooth };
                SplineSolver::commit_anchor(path, Anchor::new(p, mode));
                *cursor = Some(p);
                *corner_preview = mods.alt;
            }
            return Ok(());
        }

        // Idle: gestures on the selected path.
        if let Some(id) = self.target.filter(|id| editable_path(&doc.graph, *id)) {
            let to_local = local_from_world(&doc.graph, id);
            if let Some(to_local) = to_local {
                let local = to_local * pos;
                let scale = to_local.determinant().abs().sqrt();
                let anchor_hit = find_anchor(&doc.graph, id, local, hit_r * scale);
                if let Some((sp, ai)) = anchor_hit {
                    if mods.alt {
                        return toggle_existing(doc, id, sp, ai);
                    }
                    self.selected = Some((id, sp, ai));
                    let path = &subpaths_of(&doc.graph, id)[sp];
                    if mods.ctrl {
                        self.state = State::Handle {
                            node: id,
                            subpath: sp,
                            anchor: ai,
                            to_local,
                            subpaths: subpaths_of(&doc.graph, id).to_vec(),
                            working: path.clone(),
                            moved: false,
                        };
                        return Ok(());
                    }
                    let n = path.anchors.len();
                    if !path.closed && n >= 2 && (ai == 0 || ai == n - 1) {
                        self.resume(doc, id, sp, ai == 0, pos);
                    }
                    return Ok(());
                }
                self.selected = None;
                if let Some((sp, seg, t)) = find_segment(&doc.graph, id, local, SEGMENT_HIT_PX / zoom * scale) {
                    if let Some(NodeKind::VectorPath { subpaths, .. }) = doc.graph.get(id).map(|n| &n.kind) {
                        self.state = State::Sculpting {
                            node: id,
                            subpath: sp,
                            seg,
                            t,
                            to_local,
                            subpaths: subpaths.clone(),
                            working: subpaths[sp].clone(),
                            moved: false,
                            dragged: false,
                        };
                        return Ok(());
                    }
                }
            }
        }

        // Start a new path.
        let parent = resolve_parent(&doc.graph, self.parent)
            .ok_or_else(|| CommandError::Invalid("no Artboard or Group to draw in".into()))?;
        let to_parent = doc.graph.world_transform(parent).inverse();
        let to_parent = if to_parent.as_coeffs().iter().all(|c| c.is_finite()) { to_parent } else { Affine::IDENTITY };
        let p = self.snap(pos, zoom);
        let mut path = SubPath::default();
        let mode = if mods.alt { AnchorMode::Corner } else { AnchorMode::Smooth };
        SplineSolver::commit_anchor(&mut path, Anchor::new(p, mode));
        self.state = State::Drawing { path, parent, to_parent, cursor: Some(p), corner_preview: mods.alt, resume: None };
        Ok(())
    }

    /// Segment of the target path under `pos`, unless an anchor is closer to hand (Req 1.4).
    fn compute_hover(&self, doc: &Document, pos: Point, zoom: f64) -> Option<SegmentHover> {
        let id = self.target.filter(|id| editable_path(&doc.graph, *id))?;
        let to_local = local_from_world(&doc.graph, id)?;
        let local = to_local * pos;
        let scale = to_local.determinant().abs().sqrt();
        if find_anchor(&doc.graph, id, local, ANCHOR_HIT_PX / zoom * scale).is_some() {
            return None;
        }
        let (sp, seg, t) = find_segment(&doc.graph, id, local, SEGMENT_HIT_PX / zoom * scale)?;
        let world = doc.graph.world_transform(id);
        let curve = world * segment_cubic(subpaths_of(&doc.graph, id).get(sp)?, seg)?;
        Some(SegmentHover { node: id, subpath: sp, segment: seg, t, point: curve.eval(t), curve })
    }

    /// Continue drawing from an end anchor of an open path (Req 2.2).
    fn resume(&mut self, doc: &Document, node: NodeId, subpath: usize, from_start: bool, pos: Point) {
        let Some(to_local) = local_from_world(&doc.graph, node) else { return };
        let Some(original) = subpaths_of(&doc.graph, node).get(subpath).cloned() else { return };
        let mut path = map_path(&original, doc.graph.world_transform(node));
        if from_start {
            reverse_path(&mut path);
        }
        let parent = doc.graph.get(node).and_then(|n| n.parent).unwrap_or_else(|| doc.graph.root());
        self.selected = None;
        self.state = State::Drawing {
            path,
            parent,
            to_parent: Affine::IDENTITY,
            cursor: Some(pos),
            corner_preview: false,
            resume: Some(Resume { node, subpath, from_start, to_local, original }),
        };
    }

    fn on_move(&mut self, doc: &Document, pos: Point, mods: Modifiers, zoom: f64) {
        if matches!(self.state, State::Idle) {
            self.hover = self.compute_hover(doc, pos, zoom);
            return;
        }
        self.hover = None;
        match &self.state {
            State::Handle { node, to_local, .. } => {
                if doc.graph.get(*node).is_none() {
                    self.state = State::Idle;
                    return;
                }
                let target = *to_local * pos;
                let symmetric = self.symmetric;
                if let State::Handle { working, anchor, moved, .. } = &mut self.state {
                    let a = &mut working.anchors[*anchor];
                    let h = target - a.pos;
                    if h.x.is_finite() && h.y.is_finite() {
                        a.mode = AnchorMode::Independent;
                        a.handle_out = h;
                        if symmetric {
                            a.handle_in = -h;
                        }
                        *moved = true;
                    }
                }
            }
            State::Drawing { .. } => {
                let p = self.snap(pos, zoom);
                if let State::Drawing { cursor, corner_preview, .. } = &mut self.state {
                    *cursor = Some(p);
                    *corner_preview = mods.alt;
                }
            }
            State::Sculpting { node, to_local, .. } => {
                if doc.graph.get(*node).is_none() {
                    self.state = State::Idle;
                    return;
                }
                let target = *to_local * pos;
                if let State::Sculpting { subpaths, subpath, seg, t, working, moved, dragged, .. } = &mut self.state {
                    *dragged = true;
                    let mut candidate = subpaths[*subpath].clone();
                    if SplineSolver::sculpt(&mut candidate, *seg, *t, target) {
                        *working = candidate;
                        *moved = true;
                    }
                }
            }
            State::Idle => {}
        }
    }

    fn on_up(&mut self, doc: &mut Document) -> Result<(), CommandError> {
        if let State::Handle { .. } = &self.state {
            let State::Handle { node, subpath, mut subpaths, working, moved, .. } =
                std::mem::replace(&mut self.state, State::Idle)
            else {
                return Ok(());
            };
            if moved && subpaths[subpath] != working {
                subpaths[subpath] = working;
                doc.execute(Box::new(SetPathGeometry::new(node, subpaths)))?;
            }
        } else if let State::Sculpting { .. } = &self.state {
            let State::Sculpting { node, subpath, seg, t, mut subpaths, working, moved, dragged, .. } =
                std::mem::replace(&mut self.state, State::Idle)
            else {
                return Ok(());
            };
            if !dragged {
                // A plain click on a segment inserts an anchor (Req 1.1, 1.5).
                doc.execute(Box::new(InsertAnchor::new(node, subpath, seg, t)))?;
                self.selected = Some((node, subpath, seg + 1));
            } else if moved && subpaths[subpath] != working {
                subpaths[subpath] = working;
                doc.execute(Box::new(SetPathGeometry::new(node, subpaths)))?;
            }
        }
        Ok(())
    }

    fn on_double_click(&mut self, doc: &mut Document, pos: Point, zoom: f64) -> Result<(), CommandError> {
        let hit_r = ANCHOR_HIT_PX / zoom;
        match &mut self.state {
            State::Drawing { path, .. } => {
                if let Some(i) = path.anchors.iter().position(|a| a.pos.distance(pos) <= hit_r) {
                    SplineSolver::toggle_mode(path, i);
                }
                Ok(())
            }
            State::Idle => {
                let Some(id) = self.target.filter(|id| editable_path(&doc.graph, *id)) else {
                    return Ok(());
                };
                let Some(to_local) = local_from_world(&doc.graph, id) else {
                    return Ok(());
                };
                let scale = to_local.determinant().abs().sqrt();
                match find_anchor(&doc.graph, id, to_local * pos, hit_r * scale) {
                    Some((sp, ai)) => toggle_existing(doc, id, sp, ai),
                    None => Ok(()),
                }
            }
            State::Sculpting { .. } | State::Handle { .. } => Ok(()),
        }
    }
}

/// Container that receives new paths: `want` if valid, else the first Artboard.
fn resolve_parent(g: &SceneGraph, want: Option<NodeId>) -> Option<NodeId> {
    let usable = |id: NodeId| {
        id != g.root()
            && g.get(id).is_some_and(|n| {
                n.kind.is_container() && n.visible && !n.locked && {
                    let mut cur = n.parent.and_then(|p| g.get(p));
                    let mut ok = true;
                    while let Some(a) = cur {
                        ok &= !a.locked;
                        cur = a.parent.and_then(|p| g.get(p));
                    }
                    ok
                }
            })
    };
    if let Some(id) = want.filter(|id| usable(*id)) {
        return Some(id);
    }
    g.get(g.root())?.children.iter().copied().find(|id| usable(*id))
}

/// Reverse the anchor order of a path, swapping each anchor's handles.
fn reverse_path(path: &mut SubPath) {
    path.anchors.reverse();
    for a in &mut path.anchors {
        std::mem::swap(&mut a.handle_in, &mut a.handle_out);
    }
}

/// Apply an affine map to a path: positions fully, handle offsets by the linear part.
fn map_path(path: &SubPath, m: Affine) -> SubPath {
    let origin = m * Point::ZERO;
    let lin = |v: Vec2| m * (Point::ZERO + v) - origin;
    let mut out = path.clone();
    for a in &mut out.anchors {
        a.pos = m * a.pos;
        a.handle_in = lin(a.handle_in);
        a.handle_out = lin(a.handle_out);
    }
    out
}

fn editable_path(g: &SceneGraph, id: NodeId) -> bool {
    let mut cur = g.get(id);
    if !matches!(cur.map(|n| &n.kind), Some(NodeKind::VectorPath { .. })) {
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

/// World-to-local transform of a Node, or `None` if it is not invertible.
fn local_from_world(g: &SceneGraph, id: NodeId) -> Option<Affine> {
    let w = g.world_transform(id);
    let det = w.determinant();
    if det.is_finite() && det.abs() > 1e-12 {
        Some(w.inverse())
    } else {
        None
    }
}

fn subpaths_of(g: &SceneGraph, id: NodeId) -> &[SubPath] {
    match g.get(id).map(|n| &n.kind) {
        Some(NodeKind::VectorPath { subpaths, .. }) => subpaths,
        _ => &[],
    }
}

/// Nearest anchor within `radius` (local units): sub-path and anchor index.
fn find_anchor(g: &SceneGraph, id: NodeId, local: Point, radius: f64) -> Option<(usize, usize)> {
    let mut best: Option<(f64, (usize, usize))> = None;
    for (si, sp) in subpaths_of(g, id).iter().enumerate() {
        for (ai, a) in sp.anchors.iter().enumerate() {
            let d = a.pos.distance(local);
            if d <= radius && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, (si, ai)));
            }
        }
    }
    best.map(|(_, k)| k)
}

/// Nearest segment within `tol` (local units): sub-path, segment and grab parameter.
fn find_segment(g: &SceneGraph, id: NodeId, local: Point, tol: f64) -> Option<(usize, usize, f64)> {
    let mut best: Option<(f64, (usize, usize, f64))> = None;
    for (si, sp) in subpaths_of(g, id).iter().enumerate() {
        for seg in 0..segment_count(sp) {
            if let Some((t, d2)) = SplineSolver::nearest_on_segment(sp, seg, local) {
                if d2.is_finite() && d2 <= tol * tol && best.is_none_or(|(bd, _)| d2 < bd) {
                    best = Some((d2, (si, seg, t.clamp(T_MIN, 1.0 - T_MIN))));
                }
            }
        }
    }
    best.map(|(_, k)| k)
}

/// Toggle an anchor of an existing path as a single command (Req 7.5).
fn toggle_existing(doc: &mut Document, id: NodeId, sp: usize, ai: usize) -> Result<(), CommandError> {
    let mode = match subpaths_of(&doc.graph, id).get(sp).and_then(|s| s.anchors.get(ai)).map(|a| a.mode) {
        Some(AnchorMode::Smooth) => AnchorMode::Corner,
        Some(_) => AnchorMode::Smooth,
        None => return Ok(()),
    };
    doc.execute(Box::new(SetAnchorMode::new(id, sp, ai, mode)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_doc::lamina_scene::kurbo::Size;
    use lamina_doc::lamina_scene::lamina_geom::sculpt::segment_cubic;

    fn doc_with_artboard() -> (Document, NodeId) {
        let mut d = Document::new();
        let root = d.graph.root();
        let ab = d.graph.insert(root, 0, Node::artboard("A", Size::new(500.0, 500.0))).unwrap();
        (d, ab)
    }

    fn tool() -> QuickPenTool {
        let mut t = QuickPenTool::new();
        t.snapper.settings.enabled = false;
        t
    }

    fn down(t: &mut QuickPenTool, d: &mut Document, x: f64, y: f64, mods: Modifiers) {
        t.handle(&InputEvent::Down { pos: Point::new(x, y), mods }, d, 1.0).unwrap();
        t.handle(&InputEvent::Up { pos: Point::new(x, y), mods }, d, 1.0).unwrap();
    }

    fn key(t: &mut QuickPenTool, d: &mut Document, k: Key) {
        t.handle(&InputEvent::Key { key: k, mods: Modifiers::NONE }, d, 1.0).unwrap();
    }

    fn path_of(d: &Document, id: NodeId) -> SubPath {
        subpaths_of(&d.graph, id)[0].clone()
    }

    #[test]
    fn click_places_smooth_and_alt_click_places_corner_then_enter_commits_once() {
        let (mut d, ab) = doc_with_artboard();
        let mut t = tool();
        down(&mut t, &mut d, 0.0, 0.0, Modifiers::NONE);
        down(&mut t, &mut d, 40.0, 30.0, Modifiers::NONE);
        down(&mut t, &mut d, 100.0, 0.0, Modifiers::ALT);
        assert_eq!(d.history.done().len(), 0);
        key(&mut t, &mut d, Key::Enter);
        assert_eq!(d.history.done().len(), 1);
        let id = t.last_committed().unwrap();
        assert_eq!(d.graph.get(id).unwrap().parent, Some(ab));
        let p = path_of(&d, id);
        assert_eq!(p.anchors.len(), 3);
        assert_eq!(p.anchors[1].mode, AnchorMode::Smooth);
        assert_eq!(p.anchors[2].mode, AnchorMode::Corner);
        assert!(!p.closed);
        assert!(!t.is_active());
        assert!(d.undo().unwrap());
        assert!(d.graph.get(id).is_none());
    }

    #[test]
    fn escape_commits_but_single_anchor_is_discarded() {
        let (mut d, _) = doc_with_artboard();
        let mut t = tool();
        down(&mut t, &mut d, 5.0, 5.0, Modifiers::NONE);
        key(&mut t, &mut d, Key::Escape);
        assert!(d.history.done().is_empty());
        assert!(!t.is_active());
        down(&mut t, &mut d, 0.0, 0.0, Modifiers::NONE);
        down(&mut t, &mut d, 50.0, 0.0, Modifiers::NONE);
        key(&mut t, &mut d, Key::Escape);
        assert_eq!(d.history.done().len(), 1);
    }

    #[test]
    fn clicking_first_anchor_closes_path_with_three_anchors() {
        let (mut d, _) = doc_with_artboard();
        let mut t = tool();
        down(&mut t, &mut d, 0.0, 0.0, Modifiers::NONE);
        down(&mut t, &mut d, 50.0, 0.0, Modifiers::NONE);
        // Only two anchors: clicking the first does not close.
        down(&mut t, &mut d, 25.0, 40.0, Modifiers::NONE);
        down(&mut t, &mut d, 1.0, 1.0, Modifiers::NONE);
        assert_eq!(d.history.done().len(), 1);
        let p = path_of(&d, t.last_committed().unwrap());
        assert!(p.closed);
        assert_eq!(p.anchors.len(), 3);
    }

    #[test]
    fn preview_matches_committed_segment() {
        let (mut d, _) = doc_with_artboard();
        let mut t = tool();
        down(&mut t, &mut d, 0.0, 0.0, Modifiers::NONE);
        down(&mut t, &mut d, 40.0, 30.0, Modifiers::NONE);
        let c = Point::new(90.0, 10.0);
        t.handle(&InputEvent::Move { pos: c, mods: Modifiers::NONE }, &mut d, 1.0).unwrap();
        let pv = t.preview().unwrap();
        t.handle(&InputEvent::Down { pos: c, mods: Modifiers::NONE }, &mut d, 1.0).unwrap();
        let p = t.drawing_path().unwrap();
        assert_eq!(segment_cubic(p, 1).unwrap(), pv.segment);
        assert_eq!(p.anchors[1], pv.last_anchor.unwrap().1);
    }

    #[test]
    fn double_click_and_alt_click_toggle_anchor_while_drawing() {
        let (mut d, _) = doc_with_artboard();
        let mut t = tool();
        down(&mut t, &mut d, 0.0, 0.0, Modifiers::NONE);
        down(&mut t, &mut d, 40.0, 30.0, Modifiers::NONE);
        down(&mut t, &mut d, 80.0, 0.0, Modifiers::NONE);
        // Typical double click: Down, Up, Down, Up, DoubleClick.
        down(&mut t, &mut d, 40.0, 30.0, Modifiers::NONE);
        down(&mut t, &mut d, 40.0, 30.0, Modifiers::NONE);
        t.handle(&InputEvent::DoubleClick { pos: Point::new(40.0, 30.0), mods: Modifiers::NONE }, &mut d, 1.0)
            .unwrap();
        let p = t.drawing_path().unwrap();
        assert_eq!(p.anchors.len(), 3);
        assert_eq!(p.anchors[1].mode, AnchorMode::Corner);
        down(&mut t, &mut d, 40.0, 30.0, Modifiers::ALT);
        assert_eq!(t.drawing_path().unwrap().anchors[1].mode, AnchorMode::Smooth);
    }

    #[test]
    fn toggle_on_existing_path_is_one_command_and_undoable() {
        let (mut d, _) = doc_with_artboard();
        let mut t = tool();
        for (x, y) in [(0.0, 0.0), (40.0, 30.0), (80.0, 0.0)] {
            down(&mut t, &mut d, x, y, Modifiers::NONE);
        }
        key(&mut t, &mut d, Key::Enter);
        let id = t.last_committed().unwrap();
        let before = path_of(&d, id);
        t.set_target(Some(id));
        down(&mut t, &mut d, 40.0, 30.0, Modifiers::ALT);
        assert_eq!(d.history.done().len(), 2);
        let p = path_of(&d, id);
        assert_eq!(p.anchors[1].mode, AnchorMode::Corner);
        t.handle(&InputEvent::DoubleClick { pos: Point::new(40.0, 30.0), mods: Modifiers::NONE }, &mut d, 1.0)
            .unwrap();
        assert_eq!(path_of(&d, id).anchors[1].mode, AnchorMode::Smooth);
        assert_eq!(d.history.done().len(), 3);
        d.undo().unwrap();
        d.undo().unwrap();
        assert_eq!(path_of(&d, id), before);
    }

    #[test]
    fn sculpt_gesture_is_one_command_and_keeps_anchors() {
        let (mut d, _) = doc_with_artboard();
        let mut t = tool();
        for (x, y) in [(0.0, 0.0), (100.0, 0.0)] {
            down(&mut t, &mut d, x, y, Modifiers::ALT);
        }
        key(&mut t, &mut d, Key::Enter);
        let id = t.last_committed().unwrap();
        let before = path_of(&d, id);
        t.set_target(Some(id));
        t.handle(&InputEvent::Down { pos: Point::new(50.0, 1.0), mods: Modifiers::NONE }, &mut d, 1.0).unwrap();
        assert!(t.is_active());
        for y in [10.0, 20.0, 30.0] {
            t.handle(&InputEvent::Move { pos: Point::new(50.0, y), mods: Modifiers::NONE }, &mut d, 1.0).unwrap();
        }
        assert_eq!(d.history.done().len(), 1);
        t.handle(&InputEvent::Up { pos: Point::new(50.0, 30.0), mods: Modifiers::NONE }, &mut d, 1.0).unwrap();
        assert_eq!(d.history.done().len(), 2);
        let after = path_of(&d, id);
        assert_eq!(before.anchors[0].pos, after.anchors[0].pos);
        assert_eq!(before.anchors[1].pos, after.anchors[1].pos);
        let c = segment_cubic(&after, 0).unwrap();
        let t_grab = SplineSolver::nearest_on_segment(&after, 0, Point::new(50.0, 30.0)).unwrap();
        assert!(t_grab.1 < 1e-6, "curve passes through cursor");
        let _ = c;
        d.undo().unwrap();
        assert_eq!(path_of(&d, id), before);
    }

    /// Open path of corner anchors, committed and set as the target.
    fn committed(d: &mut Document, t: &mut QuickPenTool, pts: &[(f64, f64)]) -> NodeId {
        for &(x, y) in pts {
            down(t, d, x, y, Modifiers::ALT);
        }
        key(t, d, Key::Enter);
        let id = t.last_committed().unwrap();
        t.set_target(Some(id));
        id
    }

    fn mv(t: &mut QuickPenTool, d: &mut Document, x: f64, y: f64, mods: Modifiers) {
        t.handle(&InputEvent::Move { pos: Point::new(x, y), mods }, d, 1.0).unwrap();
    }

    #[test]
    fn hover_shows_segment_and_click_inserts_one_undoable_anchor() {
        let (mut d, _) = doc_with_artboard();
        let mut t = tool();
        let id = committed(&mut d, &mut t, &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)]);
        mv(&mut t, &mut d, 50.0, 2.0, Modifiers::NONE);
        let h = *t.segment_hover().unwrap();
        assert_eq!((h.node, h.segment), (id, 0));
        assert!((h.t - 0.5).abs() < 1e-6 && h.point.distance(Point::new(50.0, 0.0)) < 1e-6);
        mv(&mut t, &mut d, 50.0, 40.0, Modifiers::NONE);
        assert!(t.segment_hover().is_none());
        let before = path_of(&d, id);
        down(&mut t, &mut d, 50.0, 2.0, Modifiers::NONE);
        assert_eq!(d.history.done().len(), 2);
        let p = path_of(&d, id);
        assert_eq!(p.anchors.len(), 4);
        assert!(p.anchors[1].pos.distance(Point::new(50.0, 0.0)) < 1e-6);
        d.undo().unwrap();
        assert_eq!(path_of(&d, id), before);
    }

    #[test]
    fn resume_from_end_then_close_on_opposite_end() {
        let (mut d, _) = doc_with_artboard();
        let mut t = tool();
        let id = committed(&mut d, &mut t, &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        down(&mut t, &mut d, 0.0, 100.0, Modifiers::NONE);
        assert!(t.is_active());
        down(&mut t, &mut d, 0.0, 0.0, Modifiers::NONE);
        assert!(!t.is_active());
        assert_eq!(d.history.done().len(), 2);
        let p = path_of(&d, id);
        assert!(p.closed);
        assert_eq!(p.anchors.len(), 4);
        d.undo().unwrap();
        assert!(!path_of(&d, id).closed);
    }

    #[test]
    fn resume_from_start_prepends_anchor() {
        let (mut d, _) = doc_with_artboard();
        let mut t = tool();
        let id = committed(&mut d, &mut t, &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)]);
        down(&mut t, &mut d, 0.0, 0.0, Modifiers::NONE);
        down(&mut t, &mut d, -50.0, 0.0, Modifiers::ALT);
        key(&mut t, &mut d, Key::Enter);
        assert_eq!(d.history.done().len(), 2);
        let p = path_of(&d, id);
        assert_eq!(p.anchors.len(), 4);
        assert_eq!(p.anchors[0].pos, Point::new(-50.0, 0.0));
        assert_eq!(p.anchors[3].pos, Point::new(100.0, 100.0));
    }

    #[test]
    fn ctrl_drag_sets_independent_and_symmetric_mirrors_handles() {
        for symmetric in [false, true] {
            let (mut d, _) = doc_with_artboard();
            let mut t = tool();
            t.symmetric = symmetric;
            let id = committed(&mut d, &mut t, &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)]);
            let c = Modifiers::CTRL;
            t.handle(&InputEvent::Down { pos: Point::new(100.0, 0.0), mods: c }, &mut d, 1.0).unwrap();
            mv(&mut t, &mut d, 130.0, 20.0, c);
            t.handle(&InputEvent::Up { pos: Point::new(130.0, 20.0), mods: c }, &mut d, 1.0).unwrap();
            assert_eq!(d.history.done().len(), 2);
            let a = path_of(&d, id).anchors[1];
            assert_eq!(a.mode, AnchorMode::Independent);
            assert_eq!(a.handle_out, Vec2::new(30.0, 20.0));
            assert_eq!(a.handle_in, if symmetric { Vec2::new(-30.0, -20.0) } else { Vec2::ZERO });
        }
    }

    #[test]
    fn delete_heals_path_and_removes_node_below_two_anchors() {
        let (mut d, _) = doc_with_artboard();
        let mut t = tool();
        let id = committed(&mut d, &mut t, &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)]);
        down(&mut t, &mut d, 100.0, 0.0, Modifiers::NONE);
        assert_eq!(t.selected_anchor(), Some((id, 0, 1)));
        key(&mut t, &mut d, Key::Delete);
        assert_eq!(d.history.done().len(), 2);
        assert_eq!(path_of(&d, id).anchors.len(), 2);
        d.undo().unwrap();
        assert_eq!(path_of(&d, id).anchors.len(), 3);
        // Two anchors left: deleting one removes the node.
        key(&mut t, &mut d, Key::Delete);
        assert_eq!(d.history.done().len(), 1);
        down(&mut t, &mut d, 100.0, 0.0, Modifiers::NONE);
        key(&mut t, &mut d, Key::Delete);
        assert_eq!(path_of(&d, id).anchors.len(), 2);
        // Select an end anchor with a Ctrl click (which does not resume) and delete it.
        t.handle(&InputEvent::Down { pos: Point::new(0.0, 0.0), mods: Modifiers::CTRL }, &mut d, 1.0).unwrap();
        t.handle(&InputEvent::Up { pos: Point::new(0.0, 0.0), mods: Modifiers::CTRL }, &mut d, 1.0).unwrap();
        key(&mut t, &mut d, Key::Delete);
        assert!(d.graph.get(id).is_none());
        d.undo().unwrap();
        assert!(d.graph.get(id).is_some());
    }
    #[test]
    fn fails_without_artboard_and_leaves_tool_idle() {
        let mut d = Document::new();
        let mut t = tool();
        let r = t.handle(&InputEvent::Down { pos: Point::ZERO, mods: Modifiers::NONE }, &mut d, 1.0);
        assert!(r.is_err());
        assert!(!t.is_active());
    }
}
