//! The play graph (Req 48): a copy of the document graph prepared for playing, and the
//! per-frame placement that goes on top of it.
//!
//! Preparation runs once per session: auto-layout is solved into plain transforms, and every
//! clipping or scrolling frame gets a clip mask. Placement runs for each drawn moment: node
//! overrides of a Smart Animate transition, scroll offsets, sticky layers and fixed layers are
//! written into the graph's transforms, the frame is drawn or hit tested, and [`Undo`] puts the
//! graph back. Nothing here touches the document: the graph belongs to the session snapshot.

use std::collections::{BTreeMap, BTreeSet};

use lamina_layout::connectors::node_world_rect;
use lamina_layout::solve_tree;
use lamina_proto::NodeOverride;
use lamina_scene::kurbo::{Affine, Point, Rect, Shape as _, Size, Vec2};
use lamina_scene::lamina_geom::{self, Anchor, SubPath};
use lamina_scene::{AbsolutePin, Fill, FillRule, MaskKind, MaskRef, Node, NodeId, NodeKind, PositionMode, SceneGraph};

/// Name of the unpainted rectangle that clips a frame.
pub(super) const CLIP_NAME: &str = "\u{1}play clip";

/// Scroll offsets in pixels per scroll container.
pub(super) type Scrolls = BTreeMap<NodeId, Vec2>;

/// Size of an Artboard or Frame.
pub(super) fn frame_size(n: &Node) -> Option<Size> {
    match &n.kind {
        NodeKind::Artboard { size } | NodeKind::Frame { size, .. } => Some(*size),
        _ => None,
    }
}

/// Solves auto-layout into transforms and child order, the way the canvas draws it, and
/// removes the layout so it is not applied twice.
pub(super) fn bake_layout(g: &mut SceneGraph) {
    let mut solved = BTreeSet::new();
    let mut stack = vec![g.root()];
    while let Some(id) = stack.pop() {
        let Some(node) = g.get(id) else { continue };
        stack.extend(node.children.iter().copied());
        if solved.contains(&id) || !matches!(node.kind, NodeKind::Frame { layout: Some(_), .. }) {
            continue;
        }
        for (fid, fl) in solve_tree(g, id) {
            solved.insert(fid);
            for c in &fl.children {
                if let Some(n) = g.get_mut(c.id) {
                    n.transform = Affine::translate(c.delta) * n.transform;
                }
            }
            if let Some(n) = g.get_mut(fid) {
                // Children that take no part in the layout stay below the laid out ones.
                let mut order: Vec<NodeId> = n.children.iter().copied().filter(|c| !fl.paint_order.contains(c)).collect();
                order.extend(fl.paint_order.iter().copied());
                n.children = order;
                if let NodeKind::Frame { layout, .. } = &mut n.kind {
                    *layout = None;
                }
            }
        }
    }
}

fn rect_path(size: Size) -> Vec<SubPath> {
    let pts = [(0.0, 0.0), (size.width, 0.0), (size.width, size.height), (0.0, size.height)];
    vec![SubPath::new(pts.iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect(), true)]
}

/// Adds a clip to every Artboard and every Frame that clips or scrolls, so the frame shows
/// nothing outside its bounds while playing. Frames that already have a mask keep it.
pub(super) fn add_clips(g: &mut SceneGraph) {
    let ids: Vec<NodeId> = g
        .iter()
        .filter(|n| {
            n.mask.is_none()
                && match &n.kind {
                    NodeKind::Artboard { .. } => true,
                    NodeKind::Frame { clip, .. } => *clip || n.layout_item.overflow.scrolls(),
                    _ => false,
                }
        })
        .map(|n| n.id)
        .collect();
    for id in ids {
        let Some(size) = g.get(id).and_then(frame_size) else { continue };
        let shape = Node::vector_path(CLIP_NAME, rect_path(size));
        let at = g.get(id).map_or(0, |n| n.children.len());
        if let Ok(shape) = g.insert(id, at, shape) {
            if let Some(n) = g.get_mut(id) {
                n.mask = Some(MaskRef { kind: MaskKind::Vector(shape), inverted: false });
            }
        }
    }
}

/// The rectangle a frame is clipped to, when it has one from [`add_clips`].
fn clip_size(g: &SceneGraph, n: &Node) -> Option<Size> {
    let MaskKind::Vector(shape) = &n.mask.as_ref()?.kind else { return None };
    let s = g.get(*shape)?;
    if s.name == CLIP_NAME {
        frame_size(n)
    } else {
        None
    }
}

#[derive(Clone, Copy)]
struct Saved {
    id: NodeId,
    transform: Affine,
    opacity: f32,
    visible: bool,
    size: Option<Size>,
    fill: Option<Option<Fill>>,
}

/// What placement changed, so that [`Undo::restore`] can put it back.
#[derive(Default)]
pub(super) struct Undo {
    saved: Vec<Saved>,
    seen: BTreeSet<NodeId>,
}

impl Undo {
    fn touch(&mut self, g: &SceneGraph, id: NodeId) {
        if !self.seen.insert(id) {
            return;
        }
        let Some(n) = g.get(id) else { return };
        self.saved.push(Saved {
            id,
            transform: n.transform,
            opacity: n.opacity,
            visible: n.visible,
            size: frame_size(n),
            fill: if let NodeKind::VectorPath { fill, .. } = &n.kind { Some(*fill) } else { None },
        });
    }

    pub(super) fn restore(self, g: &mut SceneGraph) {
        for s in self.saved.into_iter().rev() {
            let Some(n) = g.get_mut(s.id) else { continue };
            n.transform = s.transform;
            n.opacity = s.opacity;
            n.visible = s.visible;
            match &mut n.kind {
                NodeKind::Artboard { size } | NodeKind::Frame { size, .. } => {
                    if let Some(old) = s.size {
                        *size = old;
                    }
                }
                NodeKind::VectorPath { fill, .. } => {
                    if let Some(old) = s.fill {
                        *fill = old;
                    }
                }
                _ => {}
            }
        }
    }
}

/// Hides layers (used for the matched layers of the outgoing Smart Animate frame).
pub(super) fn hide(g: &mut SceneGraph, nodes: &[NodeId], undo: &mut Undo) {
    for id in nodes {
        undo.touch(g, *id);
        if let Some(n) = g.get_mut(*id) {
            n.visible = false;
        }
    }
}

/// Draws nodes in the state of a Smart Animate step.
pub(super) fn apply_overrides(g: &mut SceneGraph, overrides: &[NodeOverride], undo: &mut Undo) {
    for o in overrides {
        undo.touch(g, o.node);
        let Some(n) = g.get_mut(o.node) else { continue };
        let s = &o.state;
        if s.position.0.is_finite() && s.position.1.is_finite() && s.rotation.is_finite() {
            let c = n.transform.as_coeffs();
            let rot = c[1].atan2(c[0]);
            let same = (s.position.0 - c[4]).abs() < 1e-9 && (s.position.1 - c[5]).abs() < 1e-9 && (s.rotation - rot).abs() < 1e-9;
            if !same {
                let sx = c[0].hypot(c[1]);
                let det = c[0] * c[3] - c[1] * c[2];
                let sy = if sx > 0.0 { det / sx } else { c[2].hypot(c[3]) };
                n.transform = Affine::translate(s.position) * Affine::rotate(s.rotation) * Affine::scale_non_uniform(sx, sy);
            }
        }
        if s.opacity.is_finite() {
            n.opacity = s.opacity.clamp(0.0, 1.0) as f32;
        }
        match &mut n.kind {
            NodeKind::Artboard { size } | NodeKind::Frame { size, .. } => {
                if let Some((w, h)) = s.size.filter(|(w, h)| w.is_finite() && h.is_finite()) {
                    *size = Size::new(w.max(0.0), h.max(0.0));
                }
            }
            NodeKind::VectorPath { fill: Some(f), .. } => {
                if let Some(c) = s.fill {
                    f.color = c;
                }
            }
            _ => {}
        }
    }
}

/// How far the content of a scroll container extends past its frame, per axis. Fixed layers
/// and the clip do not count. Zero for axes that do not scroll.
pub(super) fn max_scroll(g: &SceneGraph, id: NodeId) -> Vec2 {
    let Some(n) = g.get(id) else { return Vec2::ZERO };
    let Some(size) = frame_size(n) else { return Vec2::ZERO };
    let to_local = g.world_transform(id);
    if to_local.determinant().abs() < 1e-12 || !to_local.determinant().is_finite() {
        return Vec2::ZERO;
    }
    let to_local = to_local.inverse();
    let mut content: Option<Rect> = None;
    for c in &n.children {
        let Some(cn) = g.get(*c) else { continue };
        if !cn.visible || cn.name == CLIP_NAME || cn.layout_item.position == PositionMode::Fixed {
            continue;
        }
        if let Some(r) = node_world_rect(g, *c) {
            let r = to_local.transform_rect_bbox(r);
            if r.is_finite() {
                content = Some(content.map_or(r, |a| a.union(r)));
            }
        }
    }
    let Some(r) = content else { return Vec2::ZERO };
    let ov = n.layout_item.overflow;
    Vec2::new(
        if ov.scrolls_x() { (r.x1 - size.width).max(0.0) } else { 0.0 },
        if ov.scrolls_y() { (r.y1 - size.height).max(0.0) } else { 0.0 },
    )
}

/// Moves `id` so that its world rectangle starts at `target`.
fn move_to(g: &mut SceneGraph, id: NodeId, target: Point, undo: &mut Undo) {
    let Some(cur) = node_world_rect(g, id) else { return };
    let dw = Vec2::new(target.x - cur.x0, target.y - cur.y0);
    if !(dw.x.is_finite() && dw.y.is_finite()) || (dw.x == 0.0 && dw.y == 0.0) {
        return;
    }
    let Some(parent) = g.get(id).and_then(|n| n.parent) else { return };
    let pw = g.world_transform(parent);
    if !pw.determinant().is_finite() || pw.determinant().abs() < 1e-12 {
        return;
    }
    let inv = pw.inverse();
    let d = inv * Point::new(dw.x, dw.y) - inv * Point::ORIGIN;
    undo.touch(g, id);
    if let Some(n) = g.get_mut(id) {
        n.transform = Affine::translate(d) * n.transform;
    }
}

/// Pins a fixed layer to its inset from the viewport, or keeps it where it rests.
fn place_fixed(g: &mut SceneGraph, id: NodeId, rest: Rect, viewport: Rect, inset: Option<AbsolutePin>, undo: &mut Undo) {
    let p = inset.unwrap_or_default();
    let x = match (p.left, p.right) {
        (Some(l), _) => viewport.x0 + l,
        (None, Some(r)) => viewport.x1 - r - rest.width(),
        _ => rest.x0,
    };
    let y = match (p.top, p.bottom) {
        (Some(t), _) => viewport.y0 + t,
        (None, Some(b)) => viewport.y1 - b - rest.height(),
        _ => rest.y0,
    };
    move_to(g, id, Point::new(x, y), undo);
}

/// Keeps a sticky layer within its inset from the scroll container's edges. Without an inset
/// a layer in the top half sticks to the top edge and one in the bottom half to the bottom.
fn place_sticky(g: &mut SceneGraph, id: NodeId, scroller: NodeId, pre: Rect, inset: Option<AbsolutePin>, undo: &mut Undo) {
    let (Some(r), Some(area)) = (node_world_rect(g, id), node_world_rect(g, scroller)) else { return };
    let p = inset.unwrap_or_default();
    let (top, bottom) = if p.top.is_none() && p.bottom.is_none() {
        if pre.center().y < area.center().y {
            (Some(0.0), None)
        } else {
            (None, Some(0.0))
        }
    } else {
        (p.top, p.bottom)
    };
    let mut y = r.y0;
    if let Some(t) = top {
        y = y.max(area.y0 + t);
    }
    if let Some(b) = bottom {
        y = y.min(area.y1 - b - r.height());
    }
    let mut x = r.x0;
    if let Some(l) = p.left {
        x = x.max(area.x0 + l);
    }
    if let Some(rr) = p.right {
        x = x.min(area.x1 - rr - r.width());
    }
    move_to(g, id, Point::new(x, y), undo);
}

/// Everything below `root` that is Fixed, with its rectangle at rest.
fn fixed_rests(g: &SceneGraph, root: NodeId) -> BTreeMap<NodeId, Rect> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(n) = g.get(id) else { continue };
        stack.extend(n.children.iter().copied());
        if id != root && n.layout_item.position == PositionMode::Fixed {
            if let Some(r) = node_world_rect(g, id) {
                out.insert(id, r);
            }
        }
    }
    out
}

/// The scroll offset of `id` clamped to what its content allows.
pub(super) fn clamped_offset(g: &SceneGraph, id: NodeId, scrolls: &Scrolls) -> Vec2 {
    let max = max_scroll(g, id);
    let o = scrolls.get(&id).copied().unwrap_or(Vec2::ZERO);
    Vec2::new(if o.x.is_finite() { o.x.clamp(0.0, max.x) } else { 0.0 }, if o.y.is_finite() { o.y.clamp(0.0, max.y) } else { 0.0 })
}

/// Applies scroll offsets, sticky layers and fixed layers for the frame `root`.
pub(super) fn place(g: &mut SceneGraph, root: NodeId, scrolls: &Scrolls, undo: &mut Undo) {
    let Some(viewport) = node_world_rect(g, root) else { return };
    let rests = fixed_rests(g, root);
    place_children(g, root, None, viewport, &rests, scrolls, undo);
}

fn place_children(g: &mut SceneGraph, id: NodeId, scroller: Option<NodeId>, viewport: Rect, rests: &BTreeMap<NodeId, Rect>, scrolls: &Scrolls, undo: &mut Undo) {
    let Some(n) = g.get(id) else { return };
    let kids = n.children.clone();
    let (offset, scroller) = if n.layout_item.overflow.scrolls() { (Some(clamped_offset(g, id, scrolls)), Some(id)) } else { (None, scroller) };
    for c in kids {
        let Some(cn) = g.get(c) else { continue };
        if cn.name == CLIP_NAME {
            continue;
        }
        let li = cn.layout_item.clone();
        let pre = node_world_rect(g, c);
        if let Some(o) = offset.filter(|o| o.x != 0.0 || o.y != 0.0) {
            undo.touch(g, c);
            if let Some(n) = g.get_mut(c) {
                n.transform = Affine::translate(-o) * n.transform;
            }
        }
        match li.position {
            PositionMode::Fixed => {
                if let Some(rest) = rests.get(&c) {
                    place_fixed(g, c, *rest, viewport, li.inset, undo);
                }
            }
            PositionMode::Sticky => {
                if let (Some(s), Some(pre)) = (scroller, pre) {
                    place_sticky(g, c, s, pre, li.inset, undo);
                }
            }
            PositionMode::Static => {}
        }
        place_children(g, c, scroller, viewport, rests, scrolls, undo);
    }
}

/// The scroll containers under `root` that contain the world point `p`, innermost first.
pub(super) fn scrollers_at(g: &SceneGraph, root: NodeId, p: Point) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(n) = g.get(id) else { continue };
        if !n.visible {
            continue;
        }
        if n.layout_item.overflow.scrolls() {
            if let (Some(size), w) = (frame_size(n), g.world_transform(id)) {
                if w.determinant().is_finite() && w.determinant().abs() > 1e-12 {
                    let q = w.inverse() * p;
                    if Rect::from_origin_size(Point::ORIGIN, size).contains(q) {
                        out.push((depth(g, id), id));
                    }
                }
            }
        }
        stack.extend(n.children.iter().copied());
    }
    out.sort_by_key(|(d, _)| std::cmp::Reverse(*d));
    out.into_iter().map(|(_, id)| id).collect()
}

fn depth(g: &SceneGraph, mut id: NodeId) -> usize {
    let mut d = 0;
    while let Some(p) = g.get(id).and_then(|n| n.parent) {
        d += 1;
        id = p;
    }
    d
}

/// The topmost node that can receive a pointer event at the world point `p`: a painted path
/// or a frame. Clipped frames only pass the point on inside their bounds.
pub(super) fn hit(g: &SceneGraph, root: NodeId, p: Point) -> Option<NodeId> {
    let parent = g.get(root)?.parent.map_or(Affine::IDENTITY, |q| g.world_transform(q));
    hit_in(g, root, parent, p)
}

fn hit_in(g: &SceneGraph, id: NodeId, parent_world: Affine, p: Point) -> Option<NodeId> {
    let n = g.get(id)?;
    if !n.visible || n.name == CLIP_NAME {
        return None;
    }
    let world = parent_world * n.transform;
    let det = world.determinant();
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let local = world.inverse() * p;
    if let Some(size) = clip_size(g, n) {
        if !Rect::from_origin_size(Point::ORIGIN, size).contains(local) {
            return None;
        }
    }
    for c in n.children.iter().rev() {
        if let Some(h) = hit_in(g, *c, world, p) {
            return Some(h);
        }
    }
    match &n.kind {
        NodeKind::Artboard { size } | NodeKind::Frame { size, .. } => Rect::from_origin_size(Point::ORIGIN, *size).contains(local).then_some(id),
        NodeKind::VectorPath { subpaths, fill, stroke } => {
            if fill.is_none() && stroke.is_none() {
                return None;
            }
            let mut path = lamina_scene::kurbo::BezPath::new();
            for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                path.extend(lamina_geom::to_bez_path(sp).elements().iter().copied());
            }
            let half = stroke.map_or(0.0, |s| s.width.max(0.0) * 0.5);
            if let Some(f) = fill {
                let w = path.winding(local);
                let inside = match f.rule {
                    FillRule::NonZero => w != 0,
                    FillRule::EvenOdd => w % 2 != 0,
                };
                if inside {
                    return Some(id);
                }
            }
            (stroke.is_some() && path.bounding_box().inflate(half, half).contains(local)).then_some(id)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::{AutoLayout, AxisSizing, OverflowMode, Sizing};

    fn frame(g: &mut SceneGraph, parent: NodeId, name: &str, x: f64, y: f64, w: f64, h: f64) -> NodeId {
        let mut n = Node::new(name, NodeKind::Frame { size: Size::new(w, h), clip: false, constraints: None, layout: None });
        n.transform = Affine::translate((x, y));
        let at = g.get(parent).unwrap().children.len();
        g.insert(parent, at, n).unwrap()
    }

    /// A 100 x 200 artboard at x = 1000 with a scrolling frame (100 x 100) holding a 400 high
    /// content frame, a sticky header at its top, a sticky footer at the end of the content
    /// and a fixed button on the artboard.
    struct Fix {
        g: SceneGraph,
        board: NodeId,
        scroller: NodeId,
        content: NodeId,
        header: NodeId,
        footer: NodeId,
        fixed: NodeId,
    }

    fn fix() -> Fix {
        let mut g = SceneGraph::new();
        let root = g.root();
        let board = g.insert(root, 0, Node::artboard("A", Size::new(100.0, 200.0))).unwrap();
        g.get_mut(board).unwrap().transform = Affine::translate((1000.0, 0.0));
        let scroller = frame(&mut g, board, "list", 0.0, 50.0, 100.0, 100.0);
        g.get_mut(scroller).unwrap().layout_item.overflow = OverflowMode::ScrollY;
        let content = frame(&mut g, scroller, "content", 0.0, 0.0, 100.0, 400.0);
        let header = frame(&mut g, scroller, "header", 0.0, 0.0, 100.0, 20.0);
        g.get_mut(header).unwrap().layout_item.position = PositionMode::Sticky;
        let footer = frame(&mut g, scroller, "footer", 0.0, 380.0, 100.0, 20.0);
        g.get_mut(footer).unwrap().layout_item.position = PositionMode::Sticky;
        let fixed = frame(&mut g, board, "fab", 70.0, 160.0, 20.0, 20.0);
        g.get_mut(fixed).unwrap().layout_item.position = PositionMode::Fixed;
        Fix { g, board, scroller, content, header, footer, fixed }
    }

    fn top(g: &SceneGraph, id: NodeId) -> f64 {
        node_world_rect(g, id).unwrap().y0
    }

    #[test]
    fn scrolling_moves_content_but_not_the_frame_and_restores() {
        let mut f = fix();
        add_clips(&mut f.g);
        let before = f.g.clone();
        assert_eq!(max_scroll(&f.g, f.scroller), Vec2::new(0.0, 300.0));
        let mut scrolls = Scrolls::new();
        scrolls.insert(f.scroller, Vec2::new(0.0, 120.0));
        let mut undo = Undo::default();
        place(&mut f.g, f.board, &scrolls, &mut undo);
        assert_eq!(top(&f.g, f.content), 50.0 - 120.0);
        assert_eq!(top(&f.g, f.scroller), 50.0, "the container itself stays");
        // The offset is clamped to the content.
        scrolls.insert(f.scroller, Vec2::new(0.0, 9000.0));
        undo.restore(&mut f.g);
        assert_eq!(f.g, before, "placement leaves the graph as it was");
        let mut undo = Undo::default();
        place(&mut f.g, f.board, &scrolls, &mut undo);
        assert_eq!(top(&f.g, f.content), 50.0 - 300.0);
        undo.restore(&mut f.g);
        assert_eq!(f.g, before);
    }

    #[test]
    fn sticky_header_and_footer_pin_inside_the_container() {
        let mut f = fix();
        let mut scrolls = Scrolls::new();
        let mut at = |g: &mut SceneGraph, y: f64| {
            scrolls.insert(f.scroller, Vec2::new(0.0, y));
            let mut undo = Undo::default();
            place(g, f.board, &scrolls, &mut undo);
            let out = (top(g, f.header), top(g, f.footer));
            undo.restore(g);
            out
        };
        // The footer rests at the end of the content, below the visible area, so it is pinned to
        // the container's bottom edge. The header sits at the top edge.
        assert_eq!(at(&mut f.g, 0.0), (50.0, 130.0));
        // Scrolled by 40 the header would leave the container, so it stays at its top edge.
        assert_eq!(at(&mut f.g, 40.0), (50.0, 130.0));
        assert_eq!(at(&mut f.g, 300.0), (50.0, 130.0));
    }

    #[test]
    fn sticky_with_an_inset_keeps_that_distance() {
        let mut f = fix();
        f.g.get_mut(f.header).unwrap().layout_item.inset = Some(AbsolutePin { top: Some(10.0), ..Default::default() });
        let mut scrolls = Scrolls::new();
        scrolls.insert(f.scroller, Vec2::new(0.0, 100.0));
        let mut undo = Undo::default();
        place(&mut f.g, f.board, &scrolls, &mut undo);
        assert_eq!(top(&f.g, f.header), 60.0);
        undo.restore(&mut f.g);
        assert_eq!(top(&f.g, f.header), 50.0);
    }

    #[test]
    fn a_sticky_layer_scrolls_until_it_reaches_its_edge() {
        let mut f = fix();
        // Move the header down to y = 60 inside the container: it scrolls up, then sticks at 0.
        f.g.get_mut(f.header).unwrap().transform = Affine::translate((0.0, 10.0));
        f.g.get_mut(f.header).unwrap().layout_item.inset = Some(AbsolutePin { top: Some(0.0), ..Default::default() });
        let y = |f: &mut Fix, off: f64| {
            let mut scrolls = Scrolls::new();
            scrolls.insert(f.scroller, Vec2::new(0.0, off));
            let mut undo = Undo::default();
            place(&mut f.g, f.board, &scrolls, &mut undo);
            let t = top(&f.g, f.header);
            undo.restore(&mut f.g);
            t
        };
        assert_eq!(y(&mut f, 0.0), 60.0);
        assert_eq!(y(&mut f, 4.0), 56.0);
        assert_eq!(y(&mut f, 200.0), 50.0, "pinned to the container's top edge");
    }

    #[test]
    fn fixed_layers_keep_their_place_in_the_viewport() {
        let mut f = fix();
        // A fixed layer inside the scroll content: pinned 8 from the board's right and bottom.
        let inner = frame(&mut f.g, f.content, "toast", 10.0, 300.0, 30.0, 30.0);
        f.g.get_mut(inner).unwrap().layout_item.position = PositionMode::Fixed;
        f.g.get_mut(inner).unwrap().layout_item.inset = Some(AbsolutePin { right: Some(8.0), bottom: Some(8.0), ..Default::default() });
        let mut scrolls = Scrolls::new();
        scrolls.insert(f.scroller, Vec2::new(0.0, 250.0));
        let mut undo = Undo::default();
        place(&mut f.g, f.board, &scrolls, &mut undo);
        assert_eq!(node_world_rect(&f.g, f.fixed).unwrap().y0, 160.0, "without an inset it stays where it rests");
        let r = node_world_rect(&f.g, inner).unwrap();
        assert_eq!((r.x1, r.y1), (1000.0 + 100.0 - 8.0, 200.0 - 8.0));
        undo.restore(&mut f.g);
        assert_eq!(node_world_rect(&f.g, inner).unwrap().y0, 300.0 + 50.0);
    }

    #[test]
    fn clipped_frames_only_pass_hits_inside_their_bounds() {
        let mut f = fix();
        add_clips(&mut f.g);
        let board_world = f.g.world_transform(f.board);
        let p = |x: f64, y: f64| board_world * Point::new(x, y);
        // Scrolled by 200: the content frame spans y = -150..250 in board coordinates, so it
        // reaches below the container (y 50..150), where it must not be hit.
        let mut scrolls = Scrolls::new();
        scrolls.insert(f.scroller, Vec2::new(0.0, 200.0));
        let mut undo = Undo::default();
        place(&mut f.g, f.board, &scrolls, &mut undo);
        assert_eq!(hit(&f.g, f.board, p(50.0, 100.0)), Some(f.content));
        assert_eq!(hit(&f.g, f.board, p(50.0, 190.0)), Some(f.board), "below the container only the board answers");
        assert_eq!(hit(&f.g, f.board, p(80.0, 170.0)), Some(f.fixed));
        assert_eq!(hit(&f.g, f.board, p(50.0, 55.0)), Some(f.header), "the sticky header sits on top");
        assert_eq!(scrollers_at(&f.g, f.board, p(50.0, 100.0)), vec![f.scroller]);
        assert!(scrollers_at(&f.g, f.board, p(50.0, 190.0)).is_empty());
        undo.restore(&mut f.g);
    }

    #[test]
    fn auto_layout_is_baked_into_transforms() {
        let mut g = SceneGraph::new();
        let board = g.insert(g.root(), 0, Node::artboard("A", Size::new(300.0, 300.0))).unwrap();
        let al = AutoLayout { gap: 10.0, ..Default::default() };
        let col = g.insert(board, 0, Node::new("col", NodeKind::Frame { size: Size::new(200.0, 100.0), clip: false, constraints: None, layout: Some(al) })).unwrap();
        let mut kids = Vec::new();
        for i in 0..2 {
            let mut n = Node::new("c", NodeKind::Frame { size: Size::new(30.0, 30.0), clip: false, constraints: None, layout: None });
            n.layout_item.width = AxisSizing::new(Sizing::Fixed(30.0));
            n.layout_item.height = AxisSizing::new(Sizing::Fixed(30.0));
            kids.push(g.insert(col, i, n).unwrap());
        }
        bake_layout(&mut g);
        assert_eq!(node_world_rect(&g, kids[1]).unwrap().x0, 40.0);
        assert!(matches!(g.get(col).unwrap().kind, NodeKind::Frame { layout: None, .. }));
    }

    #[test]
    fn overrides_apply_and_undo() {
        let mut f = fix();
        let before = f.g.clone();
        let state = lamina_proto::LayerState { position: (5.0, 6.0), size: Some((10.0, 12.0)), opacity: 0.25, rotation: 0.0, corner_radius: 0.0, fill: None };
        let mut undo = Undo::default();
        apply_overrides(&mut f.g, &[NodeOverride { node: f.header, state }], &mut undo);
        let n = f.g.get(f.header).unwrap();
        assert_eq!((n.opacity, frame_size(n)), (0.25, Some(Size::new(10.0, 12.0))));
        assert_eq!(n.transform.translation(), Vec2::new(5.0, 6.0));
        undo.restore(&mut f.g);
        assert_eq!(f.g, before);
    }
}
