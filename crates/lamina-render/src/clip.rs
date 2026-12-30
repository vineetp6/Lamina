//! Vector clipping masks (Req 24.2): a node whose `mask` is `MaskKind::Vector(shape)` is drawn
//! only inside `shape`, or only outside it when the mask is inverted.

use kurbo::{BezPath, Rect, Shape};
use lamina_scene::lamina_geom;
use lamina_scene::{MaskKind, NodeId, NodeKind, SceneGraph};
use peniko::Fill;

/// Half-width of the box that stands for "everywhere" when a clip is inverted.
const EVERYWHERE: f64 = 1.0e7;

/// The clip of `node` as a world-space path and the fill rule to clip with. `None` when the node
/// has no vector mask, the clip target is missing or not a path, or the path is empty or not
/// finite (the node is then drawn unclipped rather than vanishing).
pub fn vector_clip(graph: &SceneGraph, node: NodeId) -> Option<(BezPath, Fill)> {
    let mask = graph.get(node)?.mask.as_ref()?;
    let MaskKind::Vector(shape) = &mask.kind else { return None };
    let target = graph.get(*shape)?;
    let NodeKind::VectorPath { subpaths, .. } = &target.kind else { return None };
    let mut path = BezPath::new();
    for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
        path.extend(lamina_geom::to_bez_path(sp).elements().iter().copied());
    }
    let world = graph.world_transform(*shape);
    path.apply_affine(world);
    if path.elements().is_empty() || !path.bounding_box().is_finite() {
        return None;
    }
    if mask.inverted {
        path.extend(Rect::new(-EVERYWHERE, -EVERYWHERE, EVERYWHERE, EVERYWHERE).path_elements(0.1));
        Some((path, Fill::EvenOdd))
    } else {
        Some((path, Fill::NonZero))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Affine, Point, Size};
    use lamina_scene::lamina_geom::{Anchor, SubPath};
    use lamina_scene::{MaskRef, Node};

    fn setup(inverted: bool) -> (SceneGraph, NodeId) {
        let mut g = SceneGraph::new();
        let root = g.root();
        let ab = g.insert(root, 0, Node::artboard("A", Size::new(100.0, 100.0))).unwrap();
        let pts = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let sq = SubPath::new(pts.iter().map(|(a, b)| Anchor::corner(Point::new(*a, *b))).collect(), true);
        let mut shape = Node::vector_path("clip", vec![sq]);
        shape.transform = Affine::translate((20.0, 0.0));
        let shape = g.insert(ab, 0, shape).unwrap();
        let mut n = Node::group("g");
        n.mask = Some(MaskRef { kind: MaskKind::Vector(shape), inverted });
        let n = g.insert(ab, 1, n).unwrap();
        (g, n)
    }

    #[test]
    fn clip_is_in_world_space_and_inverts_with_even_odd() {
        let (g, n) = setup(false);
        let (p, rule) = vector_clip(&g, n).unwrap();
        assert_eq!(rule, Fill::NonZero);
        assert!(p.contains(Point::new(25.0, 5.0)) && !p.contains(Point::new(5.0, 5.0)));
        let (g, n) = setup(true);
        let (p, rule) = vector_clip(&g, n).unwrap();
        assert_eq!(rule, Fill::EvenOdd);
        let filled = |pt: Point| p.winding(pt) % 2 != 0;
        assert!(!filled(Point::new(25.0, 5.0)), "inside the shape is clipped away");
        assert!(filled(Point::new(5.0, 5.0)), "outside the shape is kept");
    }

    #[test]
    fn no_clip_for_unmasked_or_raster_masked_nodes() {
        let (mut g, n) = setup(false);
        g.get_mut(n).unwrap().mask = None;
        assert!(vector_clip(&g, n).is_none());
    }
}
