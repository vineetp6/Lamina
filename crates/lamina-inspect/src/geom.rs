//! Geometry for Inspect: a resolved copy of the scene (token values applied, auto-layout
//! positions applied) and world-space boxes of nodes.

use std::collections::BTreeMap;

use lamina_layout::solve_tree;
use lamina_scene::kurbo::{Affine, BezPath, Rect, Shape, Vec2};
use lamina_scene::lamina_geom::to_bez_path;
use lamina_scene::{DocumentModel, Node, NodeId, NodeKind, SceneGraph, TextMode};
use lamina_system::bindings::BindingResolver;

/// The scene as the viewport shows it: every token binding resolved and every auto-layout
/// frame laid out. The document itself is never changed.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub graph: SceneGraph,
    /// Bindings that failed, as `(node, message)`.
    pub token_errors: Vec<(NodeId, String)>,
}

/// Resolves bindings and layout on a copy of the model's graph.
pub fn resolve(model: &DocumentModel) -> Resolved {
    let (bound, errors) = BindingResolver::new().bound_graph(model);
    let mut graph = bound.unwrap_or_else(|| model.graph.clone());
    apply_layout(&mut graph);
    Resolved { graph, token_errors: errors.into_iter().map(|(id, e)| (id, e.to_string())).collect() }
}

fn has_layout(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Frame { layout: Some(_), .. })
}

fn has_layout_ancestor(g: &SceneGraph, id: NodeId) -> bool {
    let mut cur = g.get(id).and_then(|n| n.parent);
    while let Some(p) = cur {
        let Some(n) = g.get(p) else { return false };
        if has_layout(n) {
            return true;
        }
        cur = n.parent;
    }
    false
}

/// Moves every child of an auto-layout frame to the place the layout gives it.
fn apply_layout(g: &mut SceneGraph) {
    let tops: Vec<NodeId> = g.iter().filter(|n| has_layout(n) && !has_layout_ancestor(g, n.id)).map(|n| n.id).collect();
    let mut deltas: BTreeMap<NodeId, Vec2> = BTreeMap::new();
    for top in tops {
        for layout in solve_tree(g, top).values() {
            for c in &layout.children {
                deltas.insert(c.id, c.delta);
            }
        }
    }
    for (id, d) in deltas {
        if let Some(n) = g.get_mut(id) {
            n.transform = Affine::translate(d) * n.transform;
        }
    }
}

fn path_bounds(n: &Node) -> Option<Rect> {
    let NodeKind::VectorPath { subpaths, .. } = &n.kind else { return None };
    let mut path = BezPath::new();
    for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
        path.extend(to_bez_path(sp).elements().iter().copied());
    }
    if path.elements().is_empty() {
        return None;
    }
    let b = path.bounding_box();
    (b.x0.is_finite() && b.y0.is_finite() && b.x1.is_finite() && b.y1.is_finite()).then_some(b)
}

/// Text box. Area text has its frame size; point text is estimated from the character count
/// and the font size, because Inspect does not shape text.
fn text_bounds(n: &Node) -> Option<Rect> {
    let t = n.text.as_ref()?;
    match &t.mode {
        TextMode::Area { size } => Some(Rect::from_origin_size((0.0, 0.0), *size)),
        TextMode::Point => {
            let size = t.base.size.max(1.0);
            let line_h = t.paragraph.leading.unwrap_or(size * 1.2);
            let lines: Vec<&str> = t.text.lines().collect();
            let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0).max(1);
            Some(Rect::new(0.0, 0.0, longest as f64 * size * 0.55, line_h * lines.len().max(1) as f64))
        }
        TextMode::OnPath { .. } => None,
    }
}

/// Box of a node in its own coordinate space (its own transform is not applied).
pub fn local_bounds(g: &SceneGraph, id: NodeId) -> Option<Rect> {
    let n = g.get(id)?;
    let own = match &n.kind {
        NodeKind::Artboard { size } | NodeKind::Frame { size, .. } => return Some(Rect::from_origin_size((0.0, 0.0), *size)),
        NodeKind::TextFrame { .. } => {
            if let Some(r) = text_bounds(n) {
                return Some(r);
            }
            None
        }
        NodeKind::VectorPath { .. } => path_bounds(n),
        _ => None,
    };
    let mut out = own;
    for c in &n.children {
        let Some(child) = g.get(*c).filter(|c| c.visible) else { continue };
        if let Some(b) = local_bounds(g, *c) {
            let b = child.transform.transform_rect_bbox(b);
            out = Some(out.map_or(b, |o| o.union(b)));
        }
    }
    out.filter(|r| r.is_finite())
}

/// World-space box of a node, after layout.
pub fn world_rect(g: &SceneGraph, id: NodeId) -> Option<Rect> {
    let local = local_bounds(g, id)?;
    let r = g.world_transform(id).transform_rect_bbox(local);
    r.is_finite().then_some(r)
}
