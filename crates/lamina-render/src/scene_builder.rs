//! Builds a `vello::Scene` from the scene graph with viewport culling and per-Node
//! path caches, plus the pixel grid and Quick Pen preview overlays.

use std::collections::HashMap;

use kurbo::{Affine, BezPath, Line, Point, Rect, Shape};
use lamina_scene::lamina_geom::{self, Anchor, SubPath};
use lamina_scene::{Cap, FillRule, Join, NodeId, NodeKind, Rgba, SceneGraph};
use peniko::{Brush, Color, Fill};
use vello::Scene;

use crate::overlay::{pixel_grid_lines, GridLines};
use crate::Viewport;

/// Options for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderOptions {
    /// Whether the pixel grid toggle is on (drawn only at 800% zoom and above).
    pub pixel_grid: bool,
    /// Canvas background colour.
    pub background: Rgba,
    /// Fill of Artboards.
    pub artboard_fill: Rgba,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            pixel_grid: false,
            background: Rgba::new(0.17, 0.17, 0.18, 1.0),
            artboard_fill: Rgba::new(1.0, 1.0, 1.0, 1.0),
        }
    }
}

/// Quick Pen preview, in world coordinates.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PreviewOverlay {
    /// Already committed part of the path being drawn.
    pub committed: Vec<SubPath>,
    /// Preview segment from the last Anchor to the cursor.
    pub preview: BezPath,
}

/// Counters for one built frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BuildStats {
    /// Vector_Path Nodes drawn.
    pub drawn: usize,
    /// Vector_Path Nodes skipped because they lie outside the viewport.
    pub culled: usize,
    /// Path caches rebuilt this frame.
    pub cache_rebuilds: usize,
}

struct CachedPath {
    subpaths: Vec<SubPath>,
    path: BezPath,
    bbox: Rect,
    generation: u64,
}

/// Stateful scene builder. Keeps a local-space path cache per Node, so unchanged
/// Nodes are not re-converted from anchors every frame.
#[derive(Default)]
pub struct SceneBuilder {
    cache: HashMap<NodeId, CachedPath>,
    generation: u64,
}

fn color(c: Rgba) -> Color {
    Color::new([c.r, c.g, c.b, c.a])
}

fn solid(c: Rgba) -> Brush {
    Brush::Solid(color(c))
}

fn rects_intersect(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && a.x1 >= b.x0 && a.y0 <= b.y1 && a.y1 >= b.y0
}

/// Accent colour for the Quick Pen preview.
const ACCENT: Rgba = Rgba::new(0.1, 0.5, 1.0, 1.0);
const GRID: Rgba = Rgba::new(0.5, 0.5, 0.5, 0.35);

impl SceneBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of cached Node paths.
    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    /// World-space rectangle visible in the viewport.
    pub fn visible_world_rect(vp: &Viewport) -> Rect {
        let a = vp.to_world(Point::ORIGIN);
        let b = vp.to_world(Point::new(vp.size.width, vp.size.height));
        Rect::new(a.x, a.y, b.x, b.y).abs()
    }

    /// Build the full frame: scene content, pixel grid and preview overlay.
    pub fn build(
        &mut self,
        graph: &SceneGraph,
        vp: &Viewport,
        opts: &RenderOptions,
        preview: Option<&PreviewOverlay>,
    ) -> (Scene, BuildStats) {
        let mut scene = Scene::new();
        let mut stats = BuildStats::default();
        self.generation += 1;

        let view = Self::visible_world_rect(vp);
        let base = Affine::translate(vp.pan) * Affine::scale(vp.zoom);
        let screen = Rect::new(0.0, 0.0, vp.size.width, vp.size.height);
        scene.fill(Fill::NonZero, Affine::IDENTITY, &solid(opts.background), None, &screen);

        self.visit(graph, graph.root(), Affine::IDENTITY, base, view, opts, &mut scene, &mut stats);
        let gen = self.generation;
        self.cache.retain(|_, c| c.generation == gen);

        if let Some(grid) = pixel_grid_lines(vp, opts.pixel_grid) {
            draw_grid(&mut scene, vp, &grid);
        }
        if let Some(p) = preview {
            draw_preview(&mut scene, base, vp.zoom, p);
        }
        (scene, stats)
    }

    #[allow(clippy::too_many_arguments)]
    fn visit(
        &mut self,
        graph: &SceneGraph,
        id: NodeId,
        parent_world: Affine,
        base: Affine,
        view: Rect,
        opts: &RenderOptions,
        scene: &mut Scene,
        stats: &mut BuildStats,
    ) {
        let Some(node) = graph.get(id) else { return };
        // Hidden Nodes and all their descendants are omitted (Req 3.11).
        if !node.visible {
            return;
        }
        let world = parent_world * node.transform;
        match &node.kind {
            NodeKind::Artboard { size } => {
                let r = Rect::new(0.0, 0.0, size.width, size.height);
                if rects_intersect(world.transform_rect_bbox(r), view) {
                    scene.fill(Fill::NonZero, base * world, &solid(opts.artboard_fill), None, &r);
                }
            }
            NodeKind::Group => {}
            NodeKind::VectorPath { subpaths, fill, stroke } => {
                if fill.is_some() || stroke.is_some() {
                    self.draw_path(id, subpaths, *fill, *stroke, world, base, view, scene, stats);
                }
            }
        }
        for c in &node.children {
            self.visit(graph, *c, world, base, view, opts, scene, stats);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_path(
        &mut self,
        id: NodeId,
        subpaths: &[SubPath],
        fill: Option<lamina_scene::Fill>,
        stroke: Option<lamina_scene::Stroke>,
        world: Affine,
        base: Affine,
        view: Rect,
        scene: &mut Scene,
        stats: &mut BuildStats,
    ) {
        if !world.as_coeffs().iter().all(|c| c.is_finite()) {
            return;
        }
        let gen = self.generation;
        let stale = self.cache.get(&id).is_none_or(|c| c.subpaths != subpaths);
        if stale {
            let mut path = BezPath::new();
            for sp in subpaths.iter().filter(|s| !s.anchors.is_empty()) {
                path.extend(lamina_geom::to_bez_path(sp).elements().iter().copied());
            }
            let bbox = path.bounding_box();
            self.cache
                .insert(id, CachedPath { subpaths: subpaths.to_vec(), path, bbox, generation: gen });
            stats.cache_rebuilds += 1;
        }
        let entry = self.cache.get_mut(&id).expect("just ensured");
        entry.generation = gen;
        if entry.path.elements().is_empty() || !entry.bbox.is_finite() {
            return;
        }

        let scale = world.determinant().abs().sqrt();
        let pad = stroke.map_or(0.0, |s| stroke_reach(&s) * scale);
        let wb = world.transform_rect_bbox(entry.bbox).inflate(pad, pad);
        if !rects_intersect(wb, view) {
            stats.culled += 1;
            return;
        }
        stats.drawn += 1;

        let t = base * world;
        if let Some(f) = fill {
            let rule = match f.rule {
                FillRule::NonZero => Fill::NonZero,
                FillRule::EvenOdd => Fill::EvenOdd,
            };
            scene.fill(rule, t, &solid(f.color), None, &entry.path);
        }
        if let Some(s) = stroke {
            scene.stroke(&kurbo_stroke(&s), t, &solid(s.color), None, &entry.path);
        }
    }
}

/// Half the stroke width times the worst-case join/cap extension factor.
fn stroke_reach(s: &lamina_scene::Stroke) -> f64 {
    let half = s.width.max(0.0) * 0.5;
    let mut factor: f64 = 1.0;
    if s.join == Join::Miter {
        factor = factor.max(s.miter_limit);
    }
    if s.cap == Cap::Square {
        factor = factor.max(std::f64::consts::SQRT_2);
    }
    half * factor
}

fn kurbo_stroke(s: &lamina_scene::Stroke) -> kurbo::Stroke {
    let cap = match s.cap {
        Cap::Butt => kurbo::Cap::Butt,
        Cap::Round => kurbo::Cap::Round,
        Cap::Square => kurbo::Cap::Square,
    };
    let join = match s.join {
        Join::Miter => kurbo::Join::Miter,
        Join::Round => kurbo::Join::Round,
        Join::Bevel => kurbo::Join::Bevel,
    };
    kurbo::Stroke::new(s.width.max(0.0))
        .with_caps(cap)
        .with_join(join)
        .with_miter_limit(s.miter_limit)
}

/// Draw grid lines in screen space, one pixel wide, aligned to whole document pixels.
fn draw_grid(scene: &mut Scene, vp: &Viewport, grid: &GridLines) {
    let brush = solid(GRID);
    let style = kurbo::Stroke::new(1.0);
    let mut path = BezPath::new();
    for x in &grid.xs {
        let sx = *x as f64 * vp.zoom + vp.pan.x;
        path.extend(Line::new((sx, 0.0), (sx, vp.size.height)).path_elements(0.0));
    }
    for y in &grid.ys {
        let sy = *y as f64 * vp.zoom + vp.pan.y;
        path.extend(Line::new((0.0, sy), (vp.size.width, sy)).path_elements(0.0));
    }
    if !path.elements().is_empty() {
        scene.stroke(&style, Affine::IDENTITY, &brush, None, &path);
    }
}

/// Draw the Quick Pen preview: committed path, preview segment and anchor markers.
/// Line widths and marker sizes are constant in screen pixels.
fn draw_preview(scene: &mut Scene, base: Affine, zoom: f64, p: &PreviewOverlay) {
    let brush = solid(ACCENT);
    let style = kurbo::Stroke::new(1.5 / zoom.max(f64::MIN_POSITIVE));
    let mut path = BezPath::new();
    for sp in p.committed.iter().filter(|s| !s.anchors.is_empty()) {
        path.extend(lamina_geom::to_bez_path(sp).elements().iter().copied());
    }
    path.extend(p.preview.elements().iter().copied());
    if path.elements().is_empty() || !path.is_finite() {
        return;
    }
    scene.stroke(&style, base, &brush, None, &path);

    let half = 3.0;
    for sp in &p.committed {
        for a in &sp.anchors {
            draw_anchor_marker(scene, base, a, half, &brush);
        }
    }
}

fn draw_anchor_marker(scene: &mut Scene, base: Affine, a: &Anchor, half: f64, brush: &Brush) {
    let c = base * a.pos;
    if !(c.x.is_finite() && c.y.is_finite()) {
        return;
    }
    let r = Rect::new(c.x - half, c.y - half, c.x + half, c.y + half);
    scene.fill(Fill::NonZero, Affine::IDENTITY, brush, None, &r);
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Size, Vec2};
    use lamina_scene::{Fill as SFill, Node, Stroke as SStroke};

    fn square(g: &mut SceneGraph, parent: NodeId, x: f64, y: f64) -> NodeId {
        let pts = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let sp = SubPath::new(pts.iter().map(|(a, b)| Anchor::corner(Point::new(*a, *b))).collect(), true);
        let mut n = Node::vector_path("s", vec![sp]);
        if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
            *fill = Some(SFill { color: Rgba::BLACK, rule: FillRule::NonZero });
        }
        n.transform = Affine::translate(Vec2::new(x, y));
        let at = g.get(parent).unwrap().children.len();
        g.insert(parent, at, n).unwrap()
    }

    fn setup() -> (SceneGraph, NodeId) {
        let mut g = SceneGraph::new();
        let a = g.insert(g.root(), 0, Node::artboard("A", Size::new(1000.0, 1000.0))).unwrap();
        (g, a)
    }

    #[test]
    fn culls_offscreen_nodes() {
        let (mut g, a) = setup();
        square(&mut g, a, 10.0, 10.0);
        square(&mut g, a, 5000.0, 10.0);
        square(&mut g, a, -500.0, 10.0);
        let vp = Viewport::new(Size::new(800.0, 600.0));
        let mut b = SceneBuilder::new();
        let (_, s) = b.build(&g, &vp, &RenderOptions::default(), None);
        assert_eq!((s.drawn, s.culled), (1, 2));
    }

    #[test]
    fn culling_follows_pan_and_zoom() {
        let (mut g, a) = setup();
        square(&mut g, a, 5000.0, 10.0);
        let mut vp = Viewport::new(Size::new(800.0, 600.0));
        let mut b = SceneBuilder::new();
        assert_eq!(b.build(&g, &vp, &RenderOptions::default(), None).1.culled, 1);
        vp.pan_by(Vec2::new(-4900.0, 0.0));
        assert_eq!(b.build(&g, &vp, &RenderOptions::default(), None).1.drawn, 1);
    }

    #[test]
    fn stroke_width_keeps_edge_nodes_visible() {
        let (mut g, a) = setup();
        let id = square(&mut g, a, 805.0, 10.0);
        if let NodeKind::VectorPath { stroke, .. } = &mut g.get_mut(id).unwrap().kind {
            *stroke = Some(SStroke::new(Rgba::BLACK, 20.0));
        }
        let vp = Viewport::new(Size::new(800.0, 600.0));
        let mut b = SceneBuilder::new();
        assert_eq!(b.build(&g, &vp, &RenderOptions::default(), None).1.drawn, 1);
    }

    #[test]
    fn hidden_nodes_and_descendants_are_omitted() {
        let (mut g, a) = setup();
        let grp = g.insert(a, 0, Node::group("g")).unwrap();
        square(&mut g, grp, 0.0, 0.0);
        let top = square(&mut g, a, 20.0, 0.0);
        let vp = Viewport::new(Size::new(800.0, 600.0));
        let mut b = SceneBuilder::new();
        let opts = RenderOptions::default();
        assert_eq!(b.build(&g, &vp, &opts, None).1.drawn, 2);
        g.get_mut(grp).unwrap().visible = false;
        assert_eq!(b.build(&g, &vp, &opts, None).1.drawn, 1);
        g.get_mut(top).unwrap().visible = false;
        assert_eq!(b.build(&g, &vp, &opts, None).1.drawn, 0);
    }

    #[test]
    fn path_cache_reused_and_invalidated() {
        let (mut g, a) = setup();
        let id = square(&mut g, a, 0.0, 0.0);
        let mut vp = Viewport::new(Size::new(800.0, 600.0));
        let mut b = SceneBuilder::new();
        let o = RenderOptions::default();
        assert_eq!(b.build(&g, &vp, &o, None).1.cache_rebuilds, 1);
        vp.zoom_at(Point::ORIGIN, 3.0);
        g.get_mut(id).unwrap().transform = Affine::translate(Vec2::new(5.0, 5.0));
        assert_eq!(b.build(&g, &vp, &o, None).1.cache_rebuilds, 0);
        if let NodeKind::VectorPath { subpaths, .. } = &mut g.get_mut(id).unwrap().kind {
            subpaths[0].anchors[0].pos = Point::new(-1.0, -1.0);
        }
        assert_eq!(b.build(&g, &vp, &o, None).1.cache_rebuilds, 1);
        g.remove(id).unwrap();
        b.build(&g, &vp, &o, None);
        assert_eq!(b.cache_len(), 0);
    }

    #[test]
    fn grid_and_preview_build_without_panicking() {
        let (g, _) = setup();
        let mut vp = Viewport::new(Size::new(800.0, 600.0));
        vp.zoom = 10.0;
        let mut b = SceneBuilder::new();
        let o = RenderOptions { pixel_grid: true, ..Default::default() };
        let mut pv = PreviewOverlay::default();
        pv.committed.push(SubPath::new(vec![Anchor::smooth(Point::new(1.0, 1.0))], false));
        pv.preview.move_to((1.0, 1.0));
        pv.preview.line_to((5.0, 5.0));
        b.build(&g, &vp, &o, Some(&pv));
    }
}
