//! Component instances: drawn through their resolved subtree (Req 43).
//!
//! An Instance is resolved to a tree of copies (variant, properties, slot fills and overrides
//! applied), which is loaded into a scratch scene graph and drawn like any other subtree. The
//! scratch nodes get ids far above any document id, derived from the instance id, so the path
//! and text caches that are keyed by node id never mix them up with real nodes.

use kurbo::{Affine, Rect};
use lamina_scene::{Node, NodeId, ResolvedNode, SceneGraph};
use vello::Scene;
use lamina_system::instance::resolve_instance;

use crate::scene_builder::{BuildStats, RenderOptions, SceneBuilder};

/// First scratch id. Document ids are allocated upward from 1 and never get near this.
const SCRATCH_BASE: u64 = 1 << 62;
/// Scratch ids reserved per instance. An instance with more resolved nodes is not drawn.
const SCRATCH_SPAN: u64 = 1 << 20;

fn flatten(r: &ResolvedNode, parent: Option<NodeId>, next: &mut u64, out: &mut Vec<Node>) -> NodeId {
    let id = NodeId(*next);
    *next += 1;
    let at = out.len();
    let mut node = r.node.clone();
    node.id = id;
    node.parent = parent;
    node.children.clear();
    out.push(node);
    let kids: Vec<NodeId> = r.children.iter().map(|c| flatten(c, Some(id), next, out)).collect();
    out[at].children = kids;
    id
}

/// The resolved content of Instance `id` as a scratch graph, and the id of its root node. The
/// root carries the instance's own transform; callers draw the root's children under the
/// instance's world transform. `None` when the instance does not resolve (missing component,
/// cycle, depth) or is too large.
pub(crate) fn instance_graph(graph: &SceneGraph, id: NodeId) -> Option<(SceneGraph, NodeId)> {
    if id.0 >= SCRATCH_BASE / SCRATCH_SPAN {
        return None;
    }
    let resolved = resolve_instance(graph, id).ok()?;
    if resolved.count() as u64 >= SCRATCH_SPAN {
        return None;
    }
    let start = SCRATCH_BASE + id.0 * SCRATCH_SPAN;
    let mut next = start;
    let mut nodes = Vec::with_capacity(resolved.count());
    let root = flatten(&resolved, None, &mut next, &mut nodes);
    SceneGraph::from_parts(nodes, root, next).ok().map(|g| (g, root))
}

impl SceneBuilder {
    /// Draw Instance `id` through its resolved subtree. An instance that does not resolve draws
    /// nothing.
    pub(crate) fn draw_instance(
        &mut self,
        graph: &SceneGraph,
        id: NodeId,
        (world, base, view): (Affine, Affine, Rect),
        opts: &RenderOptions,
        scene: &mut Scene,
        stats: &mut BuildStats,
    ) {
        let Some((scratch, root)) = instance_graph(graph, id) else { return };
        let kids = scratch.get(root).map(|n| n.children.clone()).unwrap_or_default();
        for c in kids {
            self.visit(&scratch, c, world, base, view, opts, scene, stats);
        }
    }
}
#[cfg(test)]
mod tests {
    use kurbo::{Point, Size, Vec2};
    use lamina_scene::lamina_geom::{Anchor, SubPath};
    use lamina_scene::{override_key, Fill, FillRule, NodeKind, Override, Rgba, VariantSel};

    use super::*;
    use crate::Viewport;

    /// An artboard holding component "C" (one square named "s") and one instance of it moved
    /// 300 units right. Returns the graph and the instance id.
    fn setup() -> (SceneGraph, NodeId) {
        let mut g = SceneGraph::new();
        let ab = g.insert(g.root(), 0, Node::artboard("A", Size::new(1000.0, 1000.0))).unwrap();
        let comp = g
            .insert(ab, 0, Node::new("C", NodeKind::Component { variants: Default::default(), props: vec![], slots: vec![] }))
            .unwrap();
        let pts = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let sp = SubPath::new(pts.iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect(), true);
        let mut sq = Node::vector_path("s", vec![sp]);
        if let NodeKind::VectorPath { fill, .. } = &mut sq.kind {
            *fill = Some(Fill { color: Rgba::BLACK, rule: FillRule::NonZero });
        }
        g.insert(comp, 0, sq).unwrap();
        let mut inst = Node::new(
            "i",
            NodeKind::Instance { component: comp, variant: VariantSel::default(), overrides: vec![], prop_values: vec![], slots: vec![] },
        );
        inst.transform = kurbo::Affine::translate(Vec2::new(300.0, 0.0));
        let inst = g.insert(ab, 1, inst).unwrap();
        (g, inst)
    }

    fn drawn(g: &SceneGraph) -> usize {
        let vp = Viewport::new(Size::new(800.0, 600.0));
        SceneBuilder::new().build(g, &vp, &RenderOptions::default(), None).1.drawn
    }

    #[test]
    fn an_instance_draws_its_resolved_subtree_and_overrides_apply() {
        let (mut g, inst) = setup();
        // The main component's square plus the instance's copy.
        assert_eq!(drawn(&g), 2);
        if let NodeKind::Instance { overrides, .. } = &mut g.get_mut(inst).unwrap().kind {
            overrides.push(Override { path: override_key("s", "visible"), value: "false".into() });
        }
        assert_eq!(drawn(&g), 1);
    }

    #[test]
    fn scratch_ids_stay_out_of_the_document_id_range() {
        let (g, inst) = setup();
        let (scratch, root) = instance_graph(&g, inst).unwrap();
        assert!(scratch.iter().all(|n| n.id.0 >= SCRATCH_BASE));
        assert_eq!(scratch.get(root).unwrap().children.len(), 1);
    }
}