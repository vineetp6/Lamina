//! The Quick Pen tool: click to place auto-smoothed anchors, live preview, Corner/Smooth
//! toggling, closing, and segment sculpting (Req 5, 6, 7, 8).
//!
//! A path being drawn lives inside the tool in world coordinates and reaches the document only
//! on commit, as one [`InsertNode`] command (Req 5.7, 5.8). Sculpting and anchor toggling on an
//! existing path set with [`QuickPenTool::set_target`] each emit exactly one command.

use kurbo::{Affine, CubicBez, Point};
use lamina_doc::lamina_scene::lamina_geom::sculpt::segment_count;
use lamina_doc::lamina_scene::lamina_geom::{Anchor, AnchorMode, SplineSolver, SubPath};
use lamina_doc::lamina_scene::{Node, NodeId, NodeKind, Rgba, SceneGraph, Stroke};
use lamina_doc::{CommandError, Document, InsertNode, SetAnchorMode, SetPathGeometry};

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
    target: Option<NodeId>,
    last_committed: Option<NodeId>,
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
            target: None,
            last_committed: None,
        }
    }

    /// Set the selected Vector_Path that sculpt and toggle gestures act on.
    pub fn set_target(&mut self, id: Option<NodeId>) {
        self.target = id;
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

    /// Path being sculpted, in the target Node's local space, for preview drawing.
    pub fn sculpt_preview(&self) -> Option<(NodeId, usize, &SubPath)> {
        match &self.state {
            State::Sculpting { node, subpath, working, .. } => Some((*node, *subpath, working)),
            _ => None,
        }
    }

    /// Commit the path in progress (also used when another tool is selected, Req 5.7).
    /// Paths with fewer than two anchors are discarded. Returns the new Node, if any.
    pub fn finish(&mut self, doc: &mut Document) -> Result<Option<NodeId>, CommandError> {
        match std::mem::replace(&mut self.state, State::Idle) {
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
            State::Sculpting { .. } | State::Idle => Ok(None),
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
                    if matches!(self.state, State::Sculpting { .. }) {
                        self.cancel();
                        Ok(())
                    } else {
                        self.finish(doc).map(|_| ())
                    }
                }
                _ => Ok(()),
            },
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
                if mods.alt {
                    if let Some((sp, ai)) = find_anchor(&doc.graph, id, local, hit_r * scale) {
                        return toggle_existing(doc, id, sp, ai);
                    }
                }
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
                        };
                        return Ok(());
                    }
                }
                if find_anchor(&doc.graph, id, local, hit_r * scale).is_some() {
                    return Ok(());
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
        self.state = State::Drawing { path, parent, to_parent, cursor: Some(p), corner_preview: mods.alt };
        Ok(())
    }

    fn on_move(&mut self, doc: &Document, pos: Point, mods: Modifiers, zoom: f64) {
        match &self.state {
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
                if let State::Sculpting { subpaths, subpath, seg, t, working, moved, .. } = &mut self.state {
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
        if let State::Sculpting { .. } = &self.state {
            let State::Sculpting { node, subpath, mut subpaths, working, moved, .. } =
                std::mem::replace(&mut self.state, State::Idle)
            else {
                return Ok(());
            };
            if moved && subpaths[subpath] != working {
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
            State::Sculpting { .. } => Ok(()),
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

    #[test]
    fn fails_without_artboard_and_leaves_tool_idle() {
        let mut d = Document::new();
        let mut t = tool();
        let r = t.handle(&InputEvent::Down { pos: Point::ZERO, mods: Modifiers::NONE }, &mut d, 1.0);
        assert!(r.is_err());
        assert!(!t.is_active());
    }
}
