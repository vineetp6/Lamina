//! Production layers in the viewport (Req 39.3). Dieline nodes stay visible while editing, drawn
//! as thin dashed spot-colour lines whatever paint their paths carry, so they cannot be mistaken
//! for artwork. Export builds turn them off with `RenderOptions::show_production`.

use kurbo::{Affine, BezPath};
use lamina_scene::lamina_geom::to_bez_path;
use lamina_scene::{DielineTag, NodeId, NodeKind, Rgba, SceneGraph};
use vello::Scene;

use crate::scene_builder::{solid, BuildStats, SceneBuilder};

/// Stroke width of a production line on screen, in pixels.
pub const DIELINE_WIDTH_PX: f64 = 1.5;

/// Overlay look of one Dieline tag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DielineStyle {
    pub color: Rgba,
    /// Dash pattern (dash, gap) in screen pixels. `None` draws a solid line.
    pub dash_px: Option<(f64, f64)>,
}

/// Overlay style of `tag`. Each tag has its own colour; every dashed style is distinct from
/// ordinary solid artwork strokes.
pub fn dieline_style(tag: DielineTag) -> DielineStyle {
    let (color, dash_px) = match tag {
        DielineTag::Cut => (Rgba::new(1.0, 0.0, 0.35, 1.0), None),
        DielineTag::Crease => (Rgba::new(0.0, 0.7, 0.9, 1.0), Some((8.0, 4.0))),
        DielineTag::Perforation => (Rgba::new(0.0, 0.7, 0.9, 1.0), Some((2.0, 3.0))),
        DielineTag::Fold => (Rgba::new(0.55, 0.2, 0.9, 1.0), Some((10.0, 3.0))),
        DielineTag::Foil => (Rgba::new(0.9, 0.7, 0.1, 1.0), Some((6.0, 3.0))),
        DielineTag::Emboss => (Rgba::new(0.3, 0.75, 0.3, 1.0), Some((6.0, 3.0))),
        DielineTag::SpotUv => (Rgba::new(0.95, 0.5, 0.1, 1.0), Some((6.0, 3.0))),
    };
    DielineStyle { color, dash_px }
}

/// Outlines (in the Dieline's local space) of every visible path inside `dieline`.
pub fn dieline_paths(graph: &SceneGraph, dieline: NodeId) -> Vec<(Affine, BezPath)> {
    fn walk(g: &SceneGraph, id: NodeId, at: Affine, out: &mut Vec<(Affine, BezPath)>) {
        let Some(n) = g.get(id).filter(|n| n.visible) else { return };
        let at = at * n.transform;
        if let NodeKind::VectorPath { subpaths, .. } = &n.kind {
            let mut path = BezPath::new();
            for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                path.extend(to_bez_path(sp).elements().iter().copied());
            }
            if !path.elements().is_empty() {
                out.push((at, path));
            }
        }
        for c in &n.children {
            walk(g, *c, at, out);
        }
    }
    let mut out = Vec::new();
    if let Some(n) = graph.get(dieline) {
        for c in &n.children {
            walk(graph, *c, Affine::IDENTITY, &mut out);
        }
    }
    out
}

impl SceneBuilder {
    /// Draws the production lines of the Dieline `id` (world transform `world`) as an overlay.
    pub(crate) fn draw_dieline(
        &mut self,
        graph: &SceneGraph,
        id: NodeId,
        world: Affine,
        base: Affine,
        scene: &mut Scene,
        stats: &mut BuildStats,
    ) {
        let Some(NodeKind::Dieline { tag }) = graph.get(id).map(|n| n.kind.clone()) else { return };
        let style = dieline_style(tag);
        let scale = base.determinant().abs().sqrt().max(f64::MIN_POSITIVE);
        let mut stroke = kurbo::Stroke::new(DIELINE_WIDTH_PX / scale);
        if let Some((d, g)) = style.dash_px {
            stroke = stroke.with_dashes(0.0, [d / scale, g / scale]);
        }
        let brush = solid(style.color);
        for (local, path) in dieline_paths(graph, id) {
            scene.stroke(&stroke, base * world * local, &brush, None, &path);
            stats.drawn += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RenderOptions, Viewport};
    use kurbo::Size;
    use lamina_scene::lamina_geom::{Anchor, SubPath};
    use lamina_scene::Node;

    fn line() -> Node {
        let a = |x: f64| Anchor::corner(kurbo::Point::new(x, 0.0));
        Node::vector_path("line", vec![SubPath::new(vec![a(0.0), a(50.0)], false)])
    }

    fn doc() -> SceneGraph {
        let mut g = SceneGraph::new();
        let ab = g.insert(g.root(), 0, Node::artboard("a", Size::new(100.0, 100.0))).unwrap();
        let d = g.insert(ab, 0, Node::new("die", NodeKind::Dieline { tag: DielineTag::Cut })).unwrap();
        g.insert(d, 0, line()).unwrap();
        g
    }

    #[test]
    fn tags_have_distinct_overlay_styles() {
        let styles: Vec<DielineStyle> = DielineTag::ALL.iter().map(|t| dieline_style(*t)).collect();
        for (i, a) in styles.iter().enumerate() {
            for b in &styles[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn viewport_draws_dielines_and_export_omits_them() {
        let g = doc();
        let vp = Viewport::new(Size::new(200.0, 200.0));
        let shown = SceneBuilder::new().build(&g, &vp, &RenderOptions::default(), None).1.drawn;
        let opts = RenderOptions { show_production: false, ..Default::default() };
        let hidden = SceneBuilder::new().build(&g, &vp, &opts, None).1.drawn;
        assert_eq!((shown, hidden), (1, 0));
    }
}
