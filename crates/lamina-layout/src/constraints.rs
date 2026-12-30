//! Pin constraints and breakpoints (Req 42).
//!
//! When a frame without auto-layout is resized, each child with a [`Pin`] is moved or resized
//! per axis. With the parent change `d = new - old`:
//!
//! | Pin (`PinMode`)           | Result                                          |
//! | ------------------------- | ----------------------------------------------- |
//! | Left / Top (`Start`)      | position and size unchanged                     |
//! | Right / Bottom (`End`)    | position += d                                   |
//! | Both (`Stretch`)          | size += d                                       |
//! | Centre (`Center`)         | position += d / 2                               |
//! | Scale (`Scale`)           | position and size multiplied by `new / old`     |
//!
//! Positions are relative to the parent frame's origin. The solver is pure: it reads the graph
//! and returns the new state ([`NodeGeom`]) without writing it. A pinned child that is itself
//! a frame without auto-layout is resized and its own children are solved in turn, before any
//! auto-layout of that frame's children. Auto-layout frames keep their size and leave the
//! placement of their children to the auto-layout engine.

use lamina_scene::kurbo::{Affine, Rect, Shape, Size};
use lamina_scene::{Breakpoint, NodeId, NodeKind, Pin, PinMode, SceneGraph};

const EPS: f64 = 1e-9;

/// New state of one node after a resize. `size` is `Some` for frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeGeom {
    pub id: NodeId,
    pub transform: Affine,
    pub size: Option<Size>,
}

/// Why a resize cannot be solved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResizeError {
    MissingNode(NodeId),
    NotAFrame(NodeId),
    /// The size is not finite or is negative.
    InvalidSize,
}

impl std::fmt::Display for ResizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResizeError::MissingNode(id) => write!(f, "node {} does not exist", id.0),
            ResizeError::NotAFrame(id) => write!(f, "node {} is not a frame", id.0),
            ResizeError::InvalidSize => write!(f, "size must be finite and non-negative"),
        }
    }
}

impl std::error::Error for ResizeError {}

/// The pin of a node: its own, or the legacy `Frame` constraints.
pub fn effective_pin(g: &SceneGraph, id: NodeId) -> Option<Pin> {
    let n = g.get(id)?;
    n.layout_item.pin.or(match &n.kind {
        NodeKind::Frame { constraints, .. } => *constraints,
        _ => None,
    })
}

/// Bounding box of `id` in its parent's space. A frame is its size, whatever its content.
fn bounds(g: &SceneGraph, id: NodeId) -> Option<Rect> {
    let n = g.get(id)?;
    let local = match &n.kind {
        NodeKind::Frame { size, .. } | NodeKind::Artboard { size } => Rect::new(0.0, 0.0, size.width, size.height),
        NodeKind::VectorPath { subpaths, .. } => {
            let mut path = lamina_scene::kurbo::BezPath::new();
            for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                path.extend(lamina_scene::lamina_geom::to_bez_path(sp).elements().iter().copied());
            }
            if path.elements().is_empty() {
                return None;
            }
            path.bounding_box()
        }
        _ => n.children.iter().filter_map(|c| bounds(g, *c)).reduce(|a, b| a.union(b))?,
    };
    let r = n.transform.transform_rect_bbox(local);
    r.is_finite().then_some(r)
}

fn axis(mode: PinMode, pos: f64, size: f64, old: f64, new: f64) -> (f64, f64) {
    let d = new - old;
    match mode {
        PinMode::Start => (pos, size),
        PinMode::End => (pos + d, size),
        PinMode::Stretch => (pos, (size + d).max(0.0)),
        PinMode::Center => (pos + d / 2.0, size),
        PinMode::Scale => {
            let ratio = if old > EPS { new / old } else { 1.0 };
            (pos * ratio, size * ratio)
        }
    }
}

fn size_of(g: &SceneGraph, id: NodeId) -> Option<Size> {
    match &g.get(id)?.kind {
        NodeKind::Frame { size, .. } => Some(*size),
        _ => None,
    }
}

fn has_auto_layout(g: &SceneGraph, id: NodeId) -> bool {
    matches!(g.get(id).map(|n| &n.kind), Some(NodeKind::Frame { layout: Some(_), .. }))
}

/// Resolves the pins of the children of `parent` for a resize from `old_size` to `new_size`.
/// Returns the new rectangle (in the parent's space) of every pinned child that changes, in
/// child order. Empty when `parent` is not a frame, or has auto-layout (the auto-layout engine
/// places its children).
pub fn apply_pins(g: &SceneGraph, parent: NodeId, old_size: Size, new_size: Size) -> Vec<(NodeId, Rect)> {
    let Some(p) = g.get(parent) else { return Vec::new() };
    if !matches!(p.kind, NodeKind::Frame { layout: None, .. }) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for &c in &p.children {
        let Some(pin) = effective_pin(g, c) else { continue };
        let Some(b) = bounds(g, c) else { continue };
        let (x, w) = axis(pin.horizontal, b.x0, b.width(), old_size.width, new_size.width);
        let (y, h) = axis(pin.vertical, b.y0, b.height(), old_size.height, new_size.height);
        let r = Rect::new(x, y, x + w, y + h);
        let same = (r.x0 - b.x0).abs() < EPS
            && (r.y0 - b.y0).abs() < EPS
            && (r.width() - b.width()).abs() < EPS
            && (r.height() - b.height()).abs() < EPS;
        if !same {
            out.push((c, r));
        }
    }
    out
}

fn ratio(new: f64, old: f64) -> f64 {
    if old.abs() > EPS {
        new / old
    } else {
        1.0
    }
}

/// New state of child `id` so that its bounding box (currently `old`) becomes `new`.
fn place(g: &SceneGraph, id: NodeId, old: Rect, new: Rect) -> Option<NodeGeom> {
    let n = g.get(id)?;
    let c = n.transform.as_coeffs();
    let axis_aligned = c[1] == 0.0 && c[2] == 0.0 && c[0].abs() > EPS && c[3].abs() > EPS;
    if let (NodeKind::Frame { .. }, true) = (&n.kind, axis_aligned) {
        let (sx, sy) = (c[0], c[3]);
        let new_size = Size::new(new.width() / sx.abs(), new.height() / sy.abs());
        let tx = if sx > 0.0 { new.x0 } else { new.x1 };
        let ty = if sy > 0.0 { new.y0 } else { new.y1 };
        let mut t = [c[0], c[1], c[2], c[3], tx, ty];
        // Keep the transform exact when the axis did not move.
        if (new.x0 - old.x0).abs() < EPS && (new.width() - old.width()).abs() < EPS {
            t[4] = c[4];
        }
        if (new.y0 - old.y0).abs() < EPS && (new.height() - old.height()).abs() < EPS {
            t[5] = c[5];
        }
        return Some(NodeGeom { id, transform: Affine::new(t), size: Some(new_size) });
    }
    let a = Affine::translate(new.origin().to_vec2())
        * Affine::scale_non_uniform(ratio(new.width(), old.width()), ratio(new.height(), old.height()))
        * Affine::translate(-old.origin().to_vec2());
    Some(NodeGeom { id, transform: a * n.transform, size: size_of(g, id) })
}

fn solve_frame(g: &SceneGraph, frame: NodeId, old: Size, new: Size, out: &mut Vec<NodeGeom>) {
    for (child, rect) in apply_pins(g, frame, old, new) {
        let Some(b) = bounds(g, child) else { continue };
        let Some(geom) = place(g, child, b, rect) else { continue };
        let resized_frame = match (size_of(g, child), geom.size) {
            (Some(o), Some(n)) if !has_auto_layout(g, child) => Some((o, n)),
            _ => None,
        };
        out.push(geom);
        if let Some((o, n)) = resized_frame {
            solve_frame(g, child, o, n, out);
        }
    }
}

/// Pure preview of resizing `frame` to `new_size`. Returns the new state of the frame (first)
/// and of every descendant the pins change. Nothing is written, so a bridge can call this on
/// every pointer move and only commit (with `ResizeFrame` in `lamina-doc`) on release.
pub fn preview_resize(g: &SceneGraph, frame: NodeId, new_size: Size) -> Result<Vec<NodeGeom>, ResizeError> {
    if !(new_size.width.is_finite() && new_size.height.is_finite() && new_size.width >= 0.0 && new_size.height >= 0.0) {
        return Err(ResizeError::InvalidSize);
    }
    let n = g.get(frame).ok_or(ResizeError::MissingNode(frame))?;
    let old = size_of(g, frame).ok_or(ResizeError::NotAFrame(frame))?;
    let mut out = vec![NodeGeom { id: frame, transform: n.transform, size: Some(new_size) }];
    solve_frame(g, frame, old, new_size, &mut out);
    Ok(out)
}

/// Pure preview of resizing `frame` to the width of `bp`, keeping its height. It uses the same
/// solver as a manual resize.
pub fn resize_to_breakpoint(g: &SceneGraph, frame: NodeId, bp: &Breakpoint) -> Result<Vec<NodeGeom>, ResizeError> {
    let old = size_of(g, frame).ok_or_else(|| {
        if g.get(frame).is_some() {
            ResizeError::NotAFrame(frame)
        } else {
            ResizeError::MissingNode(frame)
        }
    })?;
    preview_resize(g, frame, Size::new(bp.width, old.height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::{AutoLayout, Node};

    fn frame(g: &mut SceneGraph, parent: NodeId, w: f64, h: f64, pos: (f64, f64), pin: Option<Pin>) -> NodeId {
        let mut n = Node::new("f", NodeKind::Frame { size: Size::new(w, h), clip: false, constraints: None, layout: None });
        n.transform = Affine::translate((pos.0, pos.1));
        n.layout_item.pin = pin;
        g.insert(parent, g.get(parent).map_or(0, |p| p.children.len()), n).expect("insert")
    }

    fn root_frame(g: &mut SceneGraph) -> NodeId {
        let ab = g.insert(g.root(), 0, Node::artboard("a", Size::new(2000.0, 2000.0))).expect("artboard");
        frame(g, ab, 100.0, 100.0, (0.0, 0.0), None)
    }

    fn pin(h: PinMode, v: PinMode) -> Option<Pin> {
        Some(Pin { horizontal: h, vertical: v })
    }

    fn rect_of(plan: &[(NodeId, Rect)], id: NodeId) -> Rect {
        plan.iter().find(|(i, _)| *i == id).expect("entry").1
    }

    #[test]
    fn each_mode_follows_the_design_table() {
        let mut g = SceneGraph::new();
        let p = root_frame(&mut g);
        let start = frame(&mut g, p, 20.0, 20.0, (10.0, 10.0), pin(PinMode::Start, PinMode::Start));
        let end = frame(&mut g, p, 20.0, 20.0, (10.0, 10.0), pin(PinMode::End, PinMode::End));
        let both = frame(&mut g, p, 20.0, 20.0, (10.0, 10.0), pin(PinMode::Stretch, PinMode::Stretch));
        let centre = frame(&mut g, p, 20.0, 20.0, (10.0, 10.0), pin(PinMode::Center, PinMode::Center));
        let scale = frame(&mut g, p, 20.0, 20.0, (10.0, 10.0), pin(PinMode::Scale, PinMode::Scale));
        let plan = apply_pins(&g, p, Size::new(100.0, 100.0), Size::new(300.0, 200.0));
        assert!(plan.iter().all(|(i, _)| *i != start));
        assert_eq!(rect_of(&plan, end), Rect::new(210.0, 110.0, 230.0, 130.0));
        assert_eq!(rect_of(&plan, both), Rect::new(10.0, 10.0, 230.0, 130.0));
        assert_eq!(rect_of(&plan, centre), Rect::new(110.0, 60.0, 130.0, 80.0));
        assert_eq!(rect_of(&plan, scale), Rect::new(30.0, 20.0, 90.0, 60.0));
    }

    #[test]
    fn preview_nests_and_does_not_mutate() {
        let mut g = SceneGraph::new();
        let p = root_frame(&mut g);
        let inner = frame(&mut g, p, 50.0, 50.0, (0.0, 0.0), pin(PinMode::Stretch, PinMode::Start));
        let leaf = frame(&mut g, inner, 10.0, 10.0, (40.0, 0.0), pin(PinMode::End, PinMode::Start));
        let before = g.clone();
        let plan = preview_resize(&g, p, Size::new(200.0, 100.0)).expect("plan");
        assert_eq!(g, before);
        assert_eq!(plan[0].size, Some(Size::new(200.0, 100.0)));
        let i = plan.iter().find(|x| x.id == inner).expect("inner");
        assert_eq!(i.size, Some(Size::new(150.0, 50.0)));
        let l = plan.iter().find(|x| x.id == leaf).expect("leaf");
        assert_eq!(l.transform.translation().x, 140.0);
    }

    #[test]
    fn auto_layout_frames_keep_their_children() {
        let mut g = SceneGraph::new();
        let p = root_frame(&mut g);
        let al = frame(&mut g, p, 50.0, 50.0, (0.0, 0.0), pin(PinMode::Stretch, PinMode::Stretch));
        if let Some(NodeKind::Frame { layout, .. }) = g.get_mut(al).map(|n| &mut n.kind) {
            *layout = Some(AutoLayout::default());
        }
        let inner = frame(&mut g, al, 10.0, 10.0, (40.0, 0.0), pin(PinMode::End, PinMode::Start));
        let plan = preview_resize(&g, p, Size::new(200.0, 200.0)).expect("plan");
        assert!(plan.iter().any(|x| x.id == al && x.size == Some(Size::new(150.0, 150.0))));
        assert!(plan.iter().all(|x| x.id != inner));
        assert!(apply_pins(&g, al, Size::new(50.0, 50.0), Size::new(150.0, 150.0)).is_empty());
    }

    #[test]
    fn breakpoint_resize_keeps_height_and_uses_same_solver() {
        let mut g = SceneGraph::new();
        let p = root_frame(&mut g);
        let c = frame(&mut g, p, 20.0, 20.0, (10.0, 10.0), pin(PinMode::End, PinMode::Start));
        let bp = Breakpoint { name: "Phone".into(), width: 390.0 };
        let plan = resize_to_breakpoint(&g, p, &bp).expect("plan");
        assert_eq!(plan[0].size, Some(Size::new(390.0, 100.0)));
        assert_eq!(plan, preview_resize(&g, p, Size::new(390.0, 100.0)).expect("plan"));
        assert_eq!(plan.iter().find(|x| x.id == c).expect("c").transform.translation().x, 300.0);
        assert_eq!(preview_resize(&g, p, Size::new(f64::NAN, 1.0)), Err(ResizeError::InvalidSize));
    }
}
