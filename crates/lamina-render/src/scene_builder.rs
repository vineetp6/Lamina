//! Builds a `vello::Scene` from the scene graph with viewport culling and per-Node
//! path caches, plus the pixel grid and Quick Pen preview overlays.

use std::collections::HashMap;

use kurbo::{Affine, BezPath, Line, Point, Rect, Shape};
use lamina_scene::lamina_geom::{self, Anchor, SubPath};
use lamina_scene::lamina_geom::stroke::{stroke_outline as geom_stroke_outline, StrokeGeometry};
use lamina_scene::lamina_geom::pattern::{pattern_geometry, PatternSpec};
use lamina_scene::symbols::{master, override_transform, tint_color, MAX_NESTING};
use lamina_scene::{effective_items, AppearanceItem, AppearanceStroke, Cap, FillRule, Join, NodeId, NodeKind, PatternFill, Rgba, SceneGraph};
use peniko::{Brush, Color, Fill};
use vello::Scene;

use crate::compositor::{gpu_blend_mode, layer_alpha, needs_layer};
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
    /// Draw production layers (Dielines) as an overlay. On for the viewport, off for artwork
    /// export (Req 39.3).
    pub show_production: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            show_production: true,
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
    /// Outlines of strokes that cannot use the native stroker (alignment, dashes, arrowheads).
    outlines: Option<OutlineCache>,
    /// Tile geometry of pattern fills, keyed by their layout and tile (colour is not part of it).
    patterns: Option<PatternCache>,
}

struct PatternCache {
    keys: Vec<(PatternSpec, Vec<SubPath>)>,
    paths: Vec<BezPath>,
}

struct OutlineCache {
    strokes: Vec<AppearanceStroke>,
    tol_exp: i32,
    geometry: Vec<StrokeGeometry>,
}

/// Stateful scene builder. Keeps a local-space path cache per Node, so unchanged
/// Nodes are not re-converted from anchors every frame.
#[derive(Default)]
pub struct SceneBuilder {
    cache: HashMap<NodeId, CachedPath>,
    generation: u64,
    /// Tint of the symbol instance being drawn (Req 14.3).
    tint: Option<Rgba>,
    /// Symbol instances currently being expanded.
    pub(crate) nesting: usize,
    /// Draws raster layers when a tile source is attached (Req 9).
    raster: Option<crate::raster_tiles::RasterTiles>,
    /// Draws bitmap Smart Containers through their warp (Req 26).
    pub(crate) mockups: Option<crate::mockup::Mockups>,
    /// Adjustment Layers above the node being drawn, bottom to top (Req 27.2).
    adjust: Vec<crate::raster_tiles::AdjustStep>,
    /// Shaped text drawn as glyph runs (Req 35).
    pub(crate) text: crate::text_draw::TextDrawer,
    /// Styled tables (Req 38).
    tables: crate::table_draw::TableDrawer,
    /// Resolved auto-layout of this built frame (Req 41).
    layout: crate::autolayout_draw::LayoutPass,
    /// Wireframe Mode: placeholders instead of photographic content, greyscale fills (Req 49.4).
    pub(crate) wireframe: bool,
    /// Collapsed Sections hide their children (Req 49.3). Off for artwork export.
    pub(crate) honor_collapsed: bool,
}

fn color(c: Rgba) -> Color {
    Color::new([c.r, c.g, c.b, c.a])
}

pub(crate) fn solid(c: Rgba) -> Brush {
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

    /// Attaches the tile source that raster layers draw from, with a GPU residency budget in bytes.
    /// Attaches the bitmap source for Smart Containers (Req 26).
    pub fn set_mockup_source(&mut self, source: Box<dyn crate::mockup::MockupSource>) {
        self.mockups = Some(crate::mockup::Mockups::new(source));
    }

    /// Turns Wireframe Mode on or off. It changes only how the view is drawn, never the document.
    pub fn set_wireframe(&mut self, on: bool) {
        self.wireframe = on;
    }

    /// Whether Wireframe Mode is on.
    pub fn wireframe(&self) -> bool {
        self.wireframe
    }

    /// Makes collapsed Sections hide their children, as the viewport does.
    pub fn set_honor_collapsed(&mut self, on: bool) {
        self.honor_collapsed = on;
    }

    /// Sets the style table used to resolve text styles (Req 37.1).
    pub fn set_text_styles(&mut self, styles: lamina_scene::StyleTable) {
        self.text.set_styles(styles);
    }

    pub fn set_raster_source(&mut self, source: Box<dyn crate::raster_tiles::RasterTileSource>, budget: usize) {
        self.raster = Some(crate::raster_tiles::RasterTiles::new(source, budget));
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

    /// Starts a built frame: a new cache generation and a fresh auto-layout solve.
    pub(crate) fn begin_pass(&mut self) {
        self.generation += 1;
        self.layout.reset();
    }

    /// Ends a built frame: drops caches of nodes that were not drawn.
    pub(crate) fn end_pass(&mut self) {
        let gen = self.generation;
        self.cache.retain(|_, c| c.generation == gen);
        self.text.end_frame();
        self.tables.end_frame();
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
        self.begin_pass();

        let view = Self::visible_world_rect(vp);
        let base = Affine::translate(vp.pan) * Affine::scale(vp.zoom);
        let screen = Rect::new(0.0, 0.0, vp.size.width, vp.size.height);
        scene.fill(Fill::NonZero, Affine::IDENTITY, &solid(opts.background), None, &screen);

        self.visit(graph, graph.root(), Affine::IDENTITY, base, view, opts, &mut scene, &mut stats);
        self.end_pass();

        if let Some(grid) = pixel_grid_lines(vp, opts.pixel_grid) {
            draw_grid(&mut scene, vp, &grid);
        }
        if let Some(p) = preview {
            draw_preview(&mut scene, base, vp.zoom, p);
        }
        (scene, stats)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn visit(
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
        // A collapsed Section shows nothing of its content. Internal sections have a role and
        // are never user content.
        if self.honor_collapsed && node.a11y.role.is_none() && matches!(node.kind, NodeKind::Section { collapsed: true, .. }) {
            return;
        }
        self.layout.ensure(graph, id, node);
        let world = parent_world * self.layout.transform(id, node.transform);
        // Production layers are an overlay, never artwork: drawn in the viewport only (Req 39.3).
        if matches!(node.kind, NodeKind::Dieline { .. }) {
            if opts.show_production {
                self.draw_dieline(graph, id, world, base, scene, stats);
            }
            return;
        }
        // Group opacity and blend run in an offscreen Vello layer (Req 23); the clip is the
        // visible area, so the layer never grows beyond the frame.
        let layered = needs_layer(node.opacity, node.fill_opacity, node.blend);
        if layered {
            let (clip, tr) = (Rect::new(view.x0, view.y0, view.x1, view.y1), base);
            scene.push_layer(Fill::NonZero, gpu_blend_mode(node.blend), layer_alpha(node.opacity, node.fill_opacity), tr, &clip);
        }
        let clipped = crate::clip::vector_clip(graph, id).inspect(|(p, rule)| scene.push_clip_layer(*rule, base, p)).is_some();
        match &node.kind {
            NodeKind::Artboard { size } => {
                let r = Rect::new(0.0, 0.0, size.width, size.height);
                if rects_intersect(world.transform_rect_bbox(r), view) {
                    scene.fill(Fill::NonZero, base * world, &solid(opts.artboard_fill), None, &r);
                }
            }
            NodeKind::Group => {}
            // Paper and Parent Page items sit under the page's own children (Req 33.2).
            NodeKind::Page { .. } => self.draw_page_base(graph, id, world, base, view, opts, scene, stats),
            NodeKind::VectorPath { subpaths, fill, stroke } => {
                // The Appearance Stack wins when it has paint; otherwise the legacy fill and stroke.
                let mut items = effective_items(*fill, *stroke, &node.appearance);
                if let Some(t) = self.tint {
                    tint_items(&mut items, t);
                }
                if self.wireframe {
                    crate::prototype_draw::grey_items(&mut items);
                }
                let patterns: &[PatternFill] = if self.wireframe { &[] } else { &node.appearance.patterns };
                if !items.is_empty() || !patterns.is_empty() {
                    self.draw_path(id, subpaths, &items, patterns, node.width_profile.as_ref(), world, base, view, scene, stats);
                }
            }
            // An instance draws its definition's content under its own transform (Req 14.2).
            NodeKind::SymbolInstance { symbol, tint, overrides } if self.nesting < MAX_NESTING => {
                if let Some(m) = master(graph, *symbol).and_then(|m| graph.get(m)) {
                    let at = world * override_transform(overrides);
                    let outer = self.tint;
                    self.tint = outer.or(*tint);
                    self.nesting += 1;
                    for c in &m.children {
                        self.visit(graph, *c, at, base, view, opts, scene, stats);
                    }
                    self.nesting -= 1;
                    self.tint = outer;
                }
            }
            // A component instance draws its resolved subtree (Req 43).
            NodeKind::Instance { .. } => self.draw_instance(graph, id, (world, base, view), opts, scene, stats),
            NodeKind::SmartContainer { content, filters, warp } if self.wireframe => {
                let warp_box = warp.as_ref().map(|w| {
                    let pts: Vec<Point> = w.corners.iter().map(|c| Point::new(c.0, c.1)).collect();
                    pts.iter().fold(Rect::from_points(pts[0], pts[0]), |r, p| r.union_pt(*p))
                });
                let size = crate::prototype_draw::container_placeholder_size(graph, content, warp_box);
                self.draw_placeholder(scene, base, world, size, stats);
            }
            NodeKind::SmartContainer { content, filters, warp } => {
                self.draw_container(graph, id, content, filters, warp.as_ref(), (world, base, view), opts, scene, stats);
            }
            NodeKind::RasterLayer { tiles, .. } if self.wireframe => {
                self.draw_placeholder(scene, base, world, kurbo::Size::new(f64::from(tiles.width), f64::from(tiles.height)), stats);
            }
            NodeKind::Connector { props, .. } => self.draw_connector(scene, graph, id, props, base, view, stats),
            NodeKind::RasterLayer { image, tiles, .. } => {
                if let Some(r) = self.raster.as_mut() {
                    r.draw(scene, image, tiles, base, world, view, &self.adjust);
                }
            }
            NodeKind::TextFrame { .. } => {
                self.text.draw_node_in(scene, graph, id, node, base, world, view);
            }
            NodeKind::Table { .. } => {
                self.tables.draw_node(scene, &mut self.text, id, node, base, world, view);
            }
            // Unpainted paths and extended kinds are not drawn yet; their children still are.
            _ => {}
        }
        // An auto-layout Frame paints its children by z-index (Req 41.5).
        let laid = self.layout.paint_order(id).map(<[NodeId]>::to_vec);
        let kids: &[NodeId] = laid.as_deref().unwrap_or(&node.children);
        // An instance's own children are slot fills, drawn inside the resolved subtree.
        let kids: &[NodeId] = if matches!(node.kind, NodeKind::Instance { .. }) { &[] } else { kids };
        // Visible Adjustment siblings, found once per parent so a flat list of n children costs
        // O(n) here rather than O(n^2).
        let adjustments: Vec<usize> = kids
            .iter()
            .enumerate()
            .filter(|(_, s)| graph.get(**s).is_some_and(|n| n.visible && matches!(n.kind, NodeKind::Adjustment { .. })))
            .map(|(i, _)| i)
            .collect();
        for (i, c) in kids.iter().enumerate() {
            // Visible Adjustment siblings later in the list sit above this child and apply to it.
            let before = self.adjust.len();
            for s in adjustments.iter().filter(|&&j| j > i).map(|&j| &kids[j]) {
                if let Some(a) = graph.get(*s).filter(|n| n.visible) {
                    if let NodeKind::Adjustment { kind } = &a.kind {
                        let mask = a.mask.as_ref().and_then(|m| match &m.kind {
                            lamina_scene::MaskKind::Raster(b) => Some((b.clone(), m.inverted)),
                            lamina_scene::MaskKind::Vector(_) => None,
                        });
                        self.adjust.push(crate::raster_tiles::AdjustStep { kind: kind.clone(), mask });
                    }
                }
            }
            self.visit(graph, *c, world, base, view, opts, scene, stats);
            self.adjust.truncate(before);
        }
        if clipped {
            scene.pop_layer();
        }
        if layered {
            scene.pop_layer();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_path(
        &mut self,
        id: NodeId,
        subpaths: &[SubPath],
        items: &[AppearanceItem],
        patterns: &[PatternFill],
        widths: Option<&lamina_geom::width::WidthProfile>,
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
                .insert(id, CachedPath { subpaths: subpaths.to_vec(), path, bbox, generation: gen, outlines: None, patterns: None });
            stats.cache_rebuilds += 1;
        }
        let entry = self.cache.get_mut(&id).expect("just ensured");
        entry.generation = gen;
        if entry.path.elements().is_empty() || !entry.bbox.is_finite() {
            return;
        }

        let scale = world.determinant().abs().sqrt();
        // A variable-width stroke reaches as far as its widest point.
        let widest = widths.and_then(|w| w.points.iter().map(|p| p.width).reduce(f64::max));
        let pad = items
            .iter()
            .map(|i| match i {
                AppearanceItem::Stroke(s) => stroke_reach(s, widest) * scale,
                AppearanceItem::Fill(_) => 0.0,
            })
            .fold(0.0, f64::max);
        let wb = world.transform_rect_bbox(entry.bbox).inflate(pad, pad);
        if !rects_intersect(wb, view) {
            stats.culled += 1;
            return;
        }
        stats.drawn += 1;

        let t = base * world;
        // Outline tolerance in path units, quantised to a power of two so zooming does not
        // rebuild the cache every frame.
        let tol_exp = (0.25 / t.determinant().abs().sqrt().max(1e-9)).log2().floor().clamp(-24.0, 12.0) as i32;
        let has_widths = widths.is_some_and(|w| !w.is_empty());
        let complex: Vec<&AppearanceStroke> = items
            .iter()
            .filter_map(|i| match i {
                AppearanceItem::Stroke(s) if !has_widths && !s.is_plain() => Some(s),
                _ => None,
            })
            .collect();
        if complex.is_empty() {
            entry.outlines = None;
        } else if entry.outlines.as_ref().is_none_or(|c| c.tol_exp != tol_exp || !c.strokes.iter().eq(complex.iter().copied())) {
            let tol = 2f64.powi(tol_exp);
            let geometry = complex.iter().map(|s| geom_stroke_outline(&entry.path, &s.spec(), tol)).collect();
            entry.outlines = Some(OutlineCache { strokes: complex.iter().map(|s| (*s).clone()).collect(), tol_exp, geometry });
        }

        // Pattern tiles are laid out over the path's bounds once and reused until they change.
        if patterns.is_empty() {
            entry.patterns = None;
        } else if entry.patterns.as_ref().is_none_or(|c| !(c.keys.len() == patterns.len() && c.keys.iter().zip(patterns).all(|(k, p)| k.0 == p.spec && k.1 == p.tile))) {
            let paths = patterns.iter().map(|p| tile_path(p, entry.bbox)).collect();
            entry.patterns = Some(PatternCache { keys: patterns.iter().map(|p| (p.spec, p.tile.clone())).collect(), paths });
        }
        let tint = self.tint;
        let mut patterns_drawn = patterns.is_empty();

        // Items are drawn in stack order, bottom first (Req 12.6). Pattern fills go above the
        // fills and below the first stroke.
        let mut next_complex = 0;
        for item in items {
            if !patterns_drawn && matches!(item, AppearanceItem::Stroke(_)) {
                draw_patterns(scene, t, &entry.path, patterns, entry.patterns.as_ref(), tint);
                patterns_drawn = true;
            }
            match item {
                AppearanceItem::Fill(f) => {
                    let rule = match f.rule {
                        FillRule::NonZero => Fill::NonZero,
                        FillRule::EvenOdd => Fill::EvenOdd,
                    };
                    scene.fill(rule, t, &solid(f.color), None, &entry.path);
                }
                AppearanceItem::Stroke(s) => {
                    let brush = solid(s.stroke.color);
                    if has_widths {
                        // Variable width: drawn as a filled outline (Req 13.2).
                        if let Some(w) = widths {
                            let outline = crate::width::stroke_outline(&entry.path, w, &s.stroke);
                            scene.fill(Fill::NonZero, t, &brush, None, &outline);
                        }
                    } else if s.is_plain() {
                        scene.stroke(&kurbo_stroke(&s.stroke), t, &brush, None, &entry.path);
                    } else if let Some(g) = entry.outlines.as_ref().and_then(|c| c.geometry.get(next_complex)) {
                        next_complex += 1;
                        scene.fill(Fill::NonZero, t, &brush, None, &g.body);
                        scene.fill(Fill::NonZero, t, &brush, None, &g.heads);
                    }
                }
            }
        }
        if !patterns_drawn {
            draw_patterns(scene, t, &entry.path, patterns, entry.patterns.as_ref(), tint);
        }
    }
}

/// Recolours fills and strokes with an instance tint, keeping alpha.
fn tint_items(items: &mut [AppearanceItem], tint: Rgba) {
    for it in items {
        match it {
            AppearanceItem::Fill(f) => f.color = tint_color(f.color, tint),
            AppearanceItem::Stroke(s) => s.stroke.color = tint_color(s.stroke.color, tint),
        }
    }
}

/// Tile copies of p over ounds as one path. Empty if the pattern cannot be laid out.
fn tile_path(p: &PatternFill, bounds: Rect) -> BezPath {
    let mut path = BezPath::new();
    if let Ok(sps) = pattern_geometry(&p.tile, &p.spec, bounds) {
        for sp in sps.iter().filter(|s| !s.anchors.is_empty()) {
            path.extend(lamina_geom::to_bez_path(sp).elements().iter().copied());
        }
    }
    path
}

/// Fills each pattern's tiles, clipped to the path.
fn draw_patterns(scene: &mut Scene, t: Affine, clip: &BezPath, patterns: &[PatternFill], cache: Option<&PatternCache>, tint: Option<Rgba>) {
    let Some(cache) = cache else { return };
    for (p, tiles) in patterns.iter().zip(&cache.paths) {
        if tiles.elements().is_empty() {
            continue;
        }
        let color = solid(tint.map_or(p.color, |t| tint_color(p.color, t)));
        scene.push_clip_layer(Fill::NonZero, t, clip);
        scene.fill(Fill::NonZero, t, &color, None, tiles);
        scene.pop_layer();
    }
}

/// Distance the stroke can reach from the path: half the width times the worst-case join and
/// cap extension. Outside alignment, arrowheads and variable width can reach further, so those
/// use the full width (arrowheads are sized from it).
fn stroke_reach(s: &AppearanceStroke, widest: Option<f64>) -> f64 {
    let width = widest.unwrap_or(s.stroke.width).max(s.stroke.width).max(0.0);
    let half = width * 0.5;
    let mut factor: f64 = 1.0;
    if s.stroke.join == Join::Miter {
        factor = factor.max(s.stroke.miter_limit);
    }
    if s.stroke.cap == Cap::Square {
        factor = factor.max(std::f64::consts::SQRT_2);
    }
    if s.is_plain() {
        half * factor
    } else {
        width * factor.max(2.0)
    }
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
    fn blended_and_translucent_nodes_build_with_layers() {
        let (mut g, a) = setup();
        let s = square(&mut g, a, 10.0, 10.0);
        let n = g.get_mut(s).unwrap();
        n.opacity = 0.5;
        n.blend = lamina_scene::BlendMode::LinearBurn;
        let vp = Viewport::new(Size::new(800.0, 600.0));
        let (_, st) = SceneBuilder::new().build(&g, &vp, &RenderOptions::default(), None);
        assert_eq!(st.drawn, 1);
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
    fn appearance_stack_draws_without_legacy_paint_and_pads_outside_strokes() {
        use lamina_scene::lamina_geom::stroke::StrokeAlign;
        use lamina_scene::AppearanceItem;
        let (mut g, a) = setup();
        // Square spans x = 805..815, just right of the 800 px viewport.
        let id = square(&mut g, a, 805.0, 10.0);
        if let NodeKind::VectorPath { fill, .. } = &mut g.get_mut(id).unwrap().kind {
            *fill = None;
        }
        let vp = Viewport::new(Size::new(800.0, 600.0));
        let mut b = SceneBuilder::new();
        let o = RenderOptions::default();
        assert_eq!(b.build(&g, &vp, &o, None).1.drawn, 0, "no paint, nothing drawn");

        let mut stroke = lamina_scene::AppearanceStroke::new(SStroke::new(Rgba::BLACK, 20.0));
        stroke.align = StrokeAlign::Outside;
        stroke.dashes = vec![4.0, 2.0];
        let fill = SFill { color: Rgba::BLACK, rule: FillRule::NonZero };
        g.get_mut(id).unwrap().appearance.set_items(vec![AppearanceItem::Stroke(stroke), AppearanceItem::Fill(fill)]);
        let (_, s) = b.build(&g, &vp, &o, None);
        assert_eq!(s.drawn, 1, "an outside stroke reaches into the viewport");
        // A second frame reuses the cached outlines.
        assert_eq!(b.build(&g, &vp, &o, None).1.drawn, 1);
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

    #[test]
    fn symbol_instances_draw_the_definition_and_pattern_only_paths_draw() {
        use lamina_scene::symbols::{LIBRARY_ROLE, MASTER_ROLE};
        use lamina_scene::{PatternFill, SymbolId};
        let (mut g, a) = setup();
        let mut lib = Node::new("Symbols", NodeKind::Section { label: "Symbols".into(), collapsed: true });
        lib.visible = false;
        lib.a11y.role = Some(LIBRARY_ROLE.into());
        let lib = g.insert(g.root(), 1, lib).unwrap();
        let mut m = Node::group("S");
        m.a11y.role = Some(MASTER_ROLE.into());
        let m = g.insert(lib, 0, m).unwrap();
        square(&mut g, m, 0.0, 0.0);
        for x in [10.0, 300.0] {
            let mut inst = Node::new("i", NodeKind::SymbolInstance { symbol: SymbolId(m.0), tint: None, overrides: vec![] });
            inst.transform = Affine::translate(Vec2::new(x, 10.0));
            g.insert(a, 0, inst).unwrap();
        }
        let vp = Viewport::new(Size::new(800.0, 600.0));
        let mut b = SceneBuilder::new();
        assert_eq!(b.build(&g, &vp, &RenderOptions::default(), None).1.drawn, 2);

        // A path with only a pattern fill is drawn.
        let id = square(&mut g, a, 400.0, 10.0);
        if let NodeKind::VectorPath { fill, .. } = &mut g.get_mut(id).unwrap().kind {
            *fill = None;
        }
        g.get_mut(id).unwrap().appearance.patterns.push(PatternFill {
            name: "p".into(),
            spec: lamina_scene::lamina_geom::pattern::PatternSpec::new(lamina_scene::lamina_geom::pattern::PatternLayout::Grid, 4.0, 4.0),
            tile: vec![],
            color: Rgba::BLACK,
        });
        assert_eq!(b.build(&g, &vp, &RenderOptions::default(), None).1.drawn, 3);
    }
}