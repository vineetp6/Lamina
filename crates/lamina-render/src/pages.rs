//! Drawing of resolved pages (Req 33, 34): paper, Parent Page items under the page's own
//! content, and margin, column and baseline guides on top.
//!
//! Resolution comes from `lamina_layout` and is recomputed per frame, never stored.

use kurbo::{Affine, BezPath, Line, Rect, Shape};
use lamina_layout::{baseline_grid, resolve_page_content, resolve_pages};
use lamina_scene::{NodeId, Rgba, SceneGraph};
use peniko::Fill;
use vello::Scene;

use crate::scene_builder::{solid, BuildStats, RenderOptions, SceneBuilder};
use crate::Viewport;

const MARGIN_GUIDE: Rgba = Rgba::new(1.0, 0.2, 0.7, 0.9);
const COLUMN_GUIDE: Rgba = Rgba::new(0.3, 0.5, 1.0, 0.7);
const BASELINE_GUIDE: Rgba = Rgba::new(0.2, 0.75, 0.9, 0.45);

/// Which page guides to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageGuideOptions {
    pub margins: bool,
    pub columns: bool,
    pub baseline: bool,
}

impl Default for PageGuideOptions {
    fn default() -> Self {
        Self { margins: true, columns: true, baseline: true }
    }
}

impl SceneBuilder {
    /// Draws the paper of `page` and its Parent Page items. Called for each `Page` node before
    /// the page's own children, so the page's content sits on top.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_page_base(
        &mut self,
        graph: &SceneGraph,
        page: NodeId,
        world: Affine,
        base: Affine,
        view: Rect,
        opts: &RenderOptions,
        scene: &mut Scene,
        stats: &mut BuildStats,
    ) {
        let Some(content) = resolve_page_content(graph, page) else { return };
        let paper = Rect::new(0.0, 0.0, content.size.width, content.size.height);
        scene.fill(Fill::NonZero, base * world, &solid(opts.artboard_fill), None, &paper);
        for item in content.items.iter().filter(|i| i.from_parent && i.visible) {
            // `visit` applies the item's own transform; the override is the remaining factor.
            let own = graph.get(item.source).map_or(Affine::IDENTITY, |n| n.transform);
            let extra = item.transform * own.inverse();
            let extra = if extra.as_coeffs().iter().all(|c| c.is_finite()) { extra } else { Affine::IDENTITY };
            self.visit(graph, item.source, world * extra, base, view, opts, scene, stats);
        }
    }
}

/// Draws margin, column and baseline-grid guides of every document page onto `scene`.
/// Call this after `SceneBuilder::build` so the guides sit above the page content.
pub fn draw_page_guides(scene: &mut Scene, graph: &SceneGraph, vp: &Viewport, opts: PageGuideOptions) {
    let base = Affine::translate(vp.pan) * Affine::scale(vp.zoom);
    let width = 1.0 / vp.zoom.max(f64::MIN_POSITIVE);
    let style = kurbo::Stroke::new(width);
    let baseline = if opts.baseline { baseline_grid(graph) } else { None };
    let view = SceneBuilder::visible_world_rect(vp);
    for page in resolve_pages(graph) {
        let at = Affine::translate(page.rect.origin().to_vec2());
        let size = page.content.size;
        let r = page.rect;
        if r.x1 < view.x0 || r.x0 > view.x1 || r.y1 < view.y0 || r.y0 > view.y1 {
            continue;
        }
        let content = page.content_rect();
        if opts.margins {
            scene.stroke(&style, base * at, &solid(MARGIN_GUIDE), None, &content.to_path(0.1));
        }
        if opts.columns {
            let mut path = BezPath::new();
            for c in page.content.grid.column_rects(size, page.side) {
                path.extend(c.to_path(0.1).elements().iter().copied());
            }
            scene.stroke(&style, base * at, &solid(COLUMN_GUIDE), None, &path);
        }
        if let Some(b) = baseline {
            let mut path = BezPath::new();
            for y in b.lines_in(content.y0, content.y1) {
                path.extend(Line::new((content.x0, y), (content.x1, y)).path_elements(0.0));
            }
            if !path.elements().is_empty() {
                scene.stroke(&style, base * at, &solid(BASELINE_GUIDE), None, &path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Point, Size};
    use lamina_layout::{BaselineGrid, PARENT_PAGE_ROLE};
    use lamina_scene::lamina_geom::{Anchor, SubPath};
    use lamina_scene::{Fill as SFill, FillRule, Node, NodeKind};

    fn square(g: &mut SceneGraph, parent: NodeId) {
        let pts = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let sp = SubPath::new(pts.iter().map(|(a, b)| Anchor::corner(Point::new(*a, *b))).collect(), true);
        let mut n = Node::vector_path("s", vec![sp]);
        if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
            *fill = Some(SFill { color: Rgba::BLACK, rule: FillRule::NonZero });
        }
        g.insert(parent, 0, n).unwrap();
    }

    fn page(g: &mut SceneGraph, parent: Option<NodeId>, is_parent: bool, x: f64) -> NodeId {
        let mut n = Node::new("p", NodeKind::Page { spread: None, parent_page: parent, overrides: vec![] });
        n.transform = Affine::translate((x, 0.0));
        if is_parent {
            n.a11y.role = Some(PARENT_PAGE_ROLE.into());
        }
        let at = g.get(g.root()).unwrap().children.len();
        let id = g.insert(g.root(), at, n).unwrap();
        lamina_layout::put_override(g, id, lamina_layout::KEY_SIZE, Some("200 300".into())).unwrap();
        id
    }

    #[test]
    fn parent_items_are_drawn_once_per_page_that_uses_them() {
        let mut g = SceneGraph::new();
        let master = page(&mut g, None, true, 0.0);
        square(&mut g, master);
        let (p1, p2) = (page(&mut g, Some(master), false, 300.0), page(&mut g, Some(master), false, 600.0));
        square(&mut g, p2);
        let _ = p1;
        let vp = Viewport::new(Size::new(2000.0, 2000.0));
        let (_, stats) = SceneBuilder::new().build(&g, &vp, &RenderOptions::default(), None);
        // Master's own square, one inherited square per page, and page 2's own square.
        assert_eq!(stats.drawn, 4);
    }

    #[test]
    fn guides_draw_only_with_pages_and_enabled_options() {
        let mut g = SceneGraph::new();
        let vp = Viewport::new(Size::new(2000.0, 2000.0));
        let mut scene = Scene::new();
        draw_page_guides(&mut scene, &g, &vp, PageGuideOptions::default());
        let empty = scene.encoding().n_paths;
        let p = page(&mut g, None, false, 0.0);
        lamina_layout::put_baseline_grid(&mut g, Some(BaselineGrid { offset: 0.0, spacing: 20.0 })).unwrap();
        draw_page_guides(&mut scene, &g, &vp, PageGuideOptions::default());
        assert_eq!(scene.encoding().n_paths - empty, 3);
        let before = scene.encoding().n_paths;
        draw_page_guides(&mut scene, &g, &vp, PageGuideOptions { margins: false, columns: false, baseline: false });
        assert_eq!(scene.encoding().n_paths, before);
        let _ = p;
    }
}