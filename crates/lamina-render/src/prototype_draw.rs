//! Connector drawing and Wireframe Mode (Req 49).
//!
//! Connector geometry is derived from the graph on every frame, so it follows its frames.
//! Wireframe Mode is a view option of the builder. It never touches the document: it draws a
//! neutral box with a cross in place of photographic content and shows fills in grey.

use kurbo::{Affine, BezPath, Rect, Shape, Size, Vec2};
use lamina_layout::connectors::{arrow_heads, connector_geometry};
use lamina_scene::{AppearanceItem, ConnectorProps, ContentRef, NodeId, NodeKind, Rgba, SceneGraph, TextContent, TextMode};
use peniko::Fill;
use vello::Scene;

use crate::scene_builder::{solid, BuildStats, SceneBuilder};

const CONNECTOR_COLOR: Rgba = Rgba::new(0.35, 0.37, 0.42, 1.0);
const CONNECTOR_PX: f64 = 2.0;
const PLACEHOLDER_FILL: Rgba = Rgba::new(0.86, 0.86, 0.86, 1.0);
const PLACEHOLDER_LINE: Rgba = Rgba::new(0.45, 0.45, 0.45, 1.0);
/// Size of a Smart Container placeholder when its content has no size of its own.
const DEFAULT_PLACEHOLDER: Size = Size::new(160.0, 120.0);

/// Grey with the same relative luminance as `c`.
pub(crate) fn grey(c: Rgba) -> Rgba {
    let y = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
    Rgba::new(y, y, y, c.a)
}

/// Converts every paint of the items to grey.
pub(crate) fn grey_items(items: &mut [AppearanceItem]) {
    for it in items {
        match it {
            AppearanceItem::Fill(f) => f.color = grey(f.color),
            AppearanceItem::Stroke(s) => s.stroke.color = grey(s.stroke.color),
        }
    }
}

/// Local-space size of the placeholder for a Smart Container.
pub(crate) fn container_placeholder_size(graph: &SceneGraph, content: &ContentRef, warp_box: Option<Rect>) -> Size {
    if let ContentRef::Node(n) = content {
        if let Some(NodeKind::Artboard { size } | NodeKind::Frame { size, .. }) = graph.get(*n).map(|x| &x.kind) {
            return *size;
        }
    }
    warp_box.map_or(DEFAULT_PLACEHOLDER, |b| b.size())
}

impl SceneBuilder {
    /// Draws a box with a cross over `size`, in the node's local space.
    pub(crate) fn draw_placeholder(&self, scene: &mut Scene, base: Affine, world: Affine, size: Size, stats: &mut BuildStats) {
        let t = base * world;
        let r = Rect::new(0.0, 0.0, size.width, size.height);
        if !t.as_coeffs().iter().all(|c| c.is_finite()) || !r.is_finite() || r.is_zero_area() {
            return;
        }
        scene.fill(Fill::NonZero, t, &solid(PLACEHOLDER_FILL), None, &r);
        let scale = t.determinant().abs().sqrt().max(f64::MIN_POSITIVE);
        let stroke = kurbo::Stroke::new(1.0 / scale);
        let brush = solid(PLACEHOLDER_LINE);
        let mut cross = BezPath::new();
        cross.move_to((0.0, 0.0));
        cross.line_to((size.width, size.height));
        cross.move_to((size.width, 0.0));
        cross.line_to((0.0, size.height));
        scene.stroke(&stroke, t, &brush, None, &r.to_path(0.1));
        scene.stroke(&stroke, t, &brush, None, &cross);
        stats.drawn += 1;
    }

    /// Draws a connector from its current anchors: line, arrowheads and label. Nothing is drawn
    /// when an end cannot be resolved.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_connector(&mut self, scene: &mut Scene, graph: &SceneGraph, id: NodeId, props: &ConnectorProps, base: Affine, view: Rect, stats: &mut BuildStats) {
        let Some(geo) = connector_geometry(graph, id) else { return };
        let bounds = geo.path.bounding_box();
        if !bounds.is_finite() || !bounds.inflate(40.0, 40.0).overlaps(view) {
            return;
        }
        let scale = base.determinant().abs().sqrt().max(f64::MIN_POSITIVE);
        let color = if self.wireframe { grey(CONNECTOR_COLOR) } else { CONNECTOR_COLOR };
        let brush = solid(color);
        let stroke = kurbo::Stroke::new(CONNECTOR_PX / scale).with_caps(kurbo::Cap::Round).with_join(kurbo::Join::Round);
        scene.stroke(&stroke, base, &brush, None, &geo.path);
        for head in arrow_heads(&geo, props) {
            scene.fill(Fill::NonZero, base, &brush, None, &head);
        }
        if !props.label.trim().is_empty() {
            let mut node = lamina_scene::Node::new("label", NodeKind::TextFrame {
                story: lamina_scene::StoryId(0),
                column: Default::default(),
                auto_size: Default::default(),
                thread_next: None,
            });
            let mut content = TextContent::new(props.label.clone(), TextMode::Point);
            content.base.size = 13.0;
            node.text = Some(content);
            let at = geo.label_at + Vec2::new(6.0, -6.0);
            self.text.draw_node(scene, id, &node, base, Affine::translate(at.to_vec2()), view);
        }
        stats.drawn += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{RenderOptions, Viewport};
    use lamina_scene::{BlobRef, ConnectorAnchor, ConnectorStyle, Node, TileMeta};

    fn paths(b: &mut SceneBuilder, g: &SceneGraph) -> usize {
        let vp = Viewport::new(Size::new(800.0, 600.0));
        b.build(g, &vp, &RenderOptions::default(), None).0.encoding().n_paths as usize
    }

    #[test]
    fn wireframe_draws_placeholders_and_leaves_the_document_alone() {
        let mut g = SceneGraph::new();
        let board = g.insert(g.root(), 0, Node::artboard("a", Size::new(400.0, 300.0))).unwrap();
        let raster = Node::new("photo", NodeKind::RasterLayer { image: BlobRef("x".into()), tiles: TileMeta { width: 200, height: 100, tile_size: 256 }, alpha_lock: false });
        g.insert(board, 0, raster).unwrap();
        let before = g.clone();
        let mut b = SceneBuilder::new();
        let plain = paths(&mut b, &g);
        b.set_wireframe(true);
        let wire = paths(&mut b, &g);
        assert!(wire >= plain + 3, "a box and a cross are drawn: {plain} -> {wire}");
        assert_eq!(g, before);
    }

    #[test]
    fn connector_is_drawn_from_current_frame_positions() {
        let mut g = SceneGraph::new();
        let board = g.insert(g.root(), 0, Node::artboard("a", Size::new(600.0, 300.0))).unwrap();
        let mk = |x: f64| {
            let mut n = Node::new("f", NodeKind::Frame { size: Size::new(80.0, 60.0), clip: false, constraints: None, layout: None });
            n.transform = Affine::translate((x, 20.0));
            n
        };
        let a = g.insert(board, 0, mk(10.0)).unwrap();
        let c = g.insert(board, 1, mk(300.0)).unwrap();
        let mut b = SceneBuilder::new();
        let base = paths(&mut b, &g);
        let conn = Node::new("c", NodeKind::Connector {
            from: ConnectorAnchor::Node { node: a, site: 1 },
            to: ConnectorAnchor::Node { node: c, site: 3 },
            style: ConnectorStyle::Elbow,
            props: ConnectorProps::default(),
        });
        let cid = g.insert(g.root(), 1, conn).unwrap();
        assert!(paths(&mut b, &g) >= base + 2, "line and arrowhead");
        g.remove(c).unwrap();
        assert!(lamina_layout::connectors::connector_geometry(&g, cid).is_none());
        assert_eq!(paths(&mut b, &g), base, "an unresolved connector draws nothing");
    }
    #[test]
    fn grey_keeps_luminance_and_alpha() {
        let g = grey(Rgba::new(1.0, 0.0, 0.0, 0.5));
        assert!((g.r - 0.2126).abs() < 1e-6 && g.r == g.g && g.g == g.b);
        assert_eq!(g.a, 0.5);
    }
}
