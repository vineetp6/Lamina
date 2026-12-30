//! Drawing of Smart Containers through their perspective warp (Req 26).
//!
//! A bitmap (embedded or linked) is warped on the CPU at its native resolution by
//! `lamina_raster::perspective`, uploaded once as a Vello image and redrawn until the content,
//! the warp or the filter stack changes. Sub-document content is drawn live by the scene
//! builder, so edits to the sub-document show up on the next frame (Req 26.4). A missing
//! linked file draws a placeholder (Req 26.5).

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use kurbo::{Affine, BezPath, Line, Point, Rect, Stroke};
use lamina_raster::perspective::{warp_quad, Pt};
use lamina_scene::symbols::MAX_NESTING;
use lamina_scene::{ContentRef, NodeId, NodeKind, PerspectiveWarp, SceneGraph, SmartFilter};
use peniko::{Blob, Brush, Color, Fill, ImageAlphaType, ImageBrush, ImageData, ImageFormat};
use vello::Scene;

use crate::{BuildStats, RenderOptions, SceneBuilder};

/// A decoded bitmap, straight-alpha RGBA8.
pub struct MockupBitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Supplies container bitmaps to the renderer.
pub trait MockupSource: Send {
    /// A value that changes when the content's pixels change (a hash for embedded blobs, the
    /// modification time for linked files). `None` when the content cannot be read.
    fn revision(&mut self, content: &ContentRef) -> Option<u64>;

    /// The bitmap. Only called when the cached copy is stale.
    fn bitmap(&mut self, content: &ContentRef) -> Option<MockupBitmap>;
}

/// What one draw call showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MockupDraw {
    Drawn,
    /// The content is missing; the placeholder was drawn.
    Placeholder,
    /// The container holds nothing.
    Empty,
}

struct Entry {
    key: u64,
    image: Option<(ImageBrush, f64, f64)>,
}

/// Draws bitmap containers and caches their warped images.
pub struct Mockups {
    source: Box<dyn MockupSource>,
    cache: HashMap<NodeId, Entry>,
    /// Warps computed, for tests and diagnostics.
    pub rebuilds: usize,
}

/// Size of the placeholder when there is no warp to take it from.
const PLACEHOLDER_SIZE: (f64, f64) = (240.0, 160.0);

fn key_of(content: &ContentRef, warp: Option<&PerspectiveWarp>, filters: &[SmartFilter], revision: u64) -> u64 {
    let mut h = DefaultHasher::new();
    format!("{content:?}").hash(&mut h);
    if let Some(w) = warp {
        for (x, y) in w.corners {
            x.to_bits().hash(&mut h);
            y.to_bits().hash(&mut h);
        }
    }
    for f in filters {
        f.name.hash(&mut h);
        f.enabled.hash(&mut h);
    }
    revision.hash(&mut h);
    h.finish()
}

impl Mockups {
    pub fn new(source: Box<dyn MockupSource>) -> Self {
        Self { source, cache: HashMap::new(), rebuilds: 0 }
    }

    /// Forgets the cached image of one container.
    pub fn invalidate(&mut self, id: NodeId) {
        self.cache.remove(&id);
    }

    /// Forgets every cached image.
    pub fn clear(&mut self) {
        self.cache.clear();
    }

    /// Draws a bitmap container. `world` maps container space to document space and `base`
    /// document space to the screen.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        scene: &mut Scene,
        id: NodeId,
        content: &ContentRef,
        warp: Option<&PerspectiveWarp>,
        filters: &[SmartFilter],
        base: Affine,
        world: Affine,
    ) -> MockupDraw {
        if matches!(content, ContentRef::Empty) {
            self.cache.remove(&id);
            return MockupDraw::Empty;
        }
        let t = base * world;
        let Some(revision) = self.source.revision(content) else {
            self.cache.remove(&id);
            draw_placeholder(scene, warp, t);
            return MockupDraw::Placeholder;
        };
        let key = key_of(content, warp, filters, revision);
        if self.cache.get(&id).is_none_or(|e| e.key != key) {
            let image = self.source.bitmap(content).and_then(|b| build(&b, warp));
            if image.is_none() {
                self.cache.remove(&id);
                draw_placeholder(scene, warp, t);
                return MockupDraw::Placeholder;
            }
            self.rebuilds += 1;
            self.cache.insert(id, Entry { key, image });
        }
        match self.cache.get(&id).and_then(|e| e.image.as_ref()) {
            Some((brush, x, y)) => {
                scene.draw_image(brush, t * Affine::translate((*x, *y)));
                MockupDraw::Drawn
            }
            None => MockupDraw::Placeholder,
        }
    }
}

fn build(b: &MockupBitmap, warp: Option<&PerspectiveWarp>) -> Option<(ImageBrush, f64, f64)> {
    let (rgba, w, h, x, y) = match warp {
        Some(wp) => {
            let q: [Pt; 4] = wp.corners;
            let out = warp_quad(&b.rgba, b.width, b.height, q).ok()?;
            (out.rgba, out.width, out.height, f64::from(out.x), f64::from(out.y))
        }
        None => (b.rgba.clone(), b.width, b.height, 0.0, 0.0),
    };
    if w == 0 || h == 0 || rgba.len() as u64 != u64::from(w) * u64::from(h) * 4 {
        return None;
    }
    let data = ImageData { data: Blob::from(rgba), format: ImageFormat::Rgba8, alpha_type: ImageAlphaType::Alpha, width: w, height: h };
    Some((ImageBrush::new(data), x, y))
}

fn draw_placeholder(scene: &mut Scene, warp: Option<&PerspectiveWarp>, t: Affine) {
    let mut path = BezPath::new();
    let corners = match warp {
        Some(w) => w.corners,
        None => [(0.0, 0.0), (PLACEHOLDER_SIZE.0, 0.0), PLACEHOLDER_SIZE, (0.0, PLACEHOLDER_SIZE.1)],
    };
    path.move_to(Point::new(corners[0].0, corners[0].1));
    for c in &corners[1..] {
        path.line_to(Point::new(c.0, c.1));
    }
    path.close_path();
    let fill = Brush::Solid(Color::from_rgba8(190, 190, 190, 255));
    scene.fill(Fill::NonZero, t, &fill, None, &path);
    let line = Brush::Solid(Color::from_rgba8(120, 120, 120, 255));
    let stroke = Stroke::new(2.0);
    for (a, b) in [(0, 2), (1, 3)] {
        let l = Line::new((corners[a].0, corners[a].1), (corners[b].0, corners[b].1));
        scene.stroke(&stroke, t, &line, None, &l);
    }
    scene.stroke(&stroke, t, &line, None, &path);
}

/// Affine that maps a `w` x `h` source rectangle onto the first three corners of the warp,
/// the closest affine fit. Used to draw a sub-document, which is vector and cannot be sent
/// through a homography.
pub fn affine_fit(w: f64, h: f64, warp: Option<&PerspectiveWarp>) -> Affine {
    let Some(wp) = warp else { return Affine::IDENTITY };
    if w <= 0.0 || h <= 0.0 {
        return Affine::IDENTITY;
    }
    let [(x0, y0), (x1, y1), _, (x3, y3)] = wp.corners;
    Affine::new([(x1 - x0) / w, (y1 - y0) / w, (x3 - x0) / h, (y3 - y0) / h, x0, y0])
}

impl SceneBuilder {
    /// Drops the cached image of one container. Use after its source changed.
    pub fn invalidate_mockup(&mut self, id: NodeId) {
        if let Some(m) = self.mockups.as_mut() {
            m.invalidate(id);
        }
    }

    /// Draws a Smart Container. `at` is (container to document, document to screen, view).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_container(
        &mut self,
        graph: &SceneGraph,
        id: NodeId,
        content: &ContentRef,
        filters: &[SmartFilter],
        warp: Option<&PerspectiveWarp>,
        at: (Affine, Affine, Rect),
        opts: &RenderOptions,
        scene: &mut Scene,
        stats: &mut BuildStats,
    ) {
        let (world, base, view) = at;
        if let ContentRef::Node(n) = content {
            // Sub-document: drawn live, so any edit to it shows on the next frame (Req 26.4).
            if self.nesting >= MAX_NESTING {
                return;
            }
            let size = match graph.get(*n).map(|x| &x.kind) {
                Some(NodeKind::Artboard { size } | NodeKind::Frame { size, .. }) => (size.width, size.height),
                _ => return,
            };
            let inner = world * affine_fit(size.0, size.1, warp);
            self.nesting += 1;
            self.visit(graph, *n, inner, base, view, opts, scene, stats);
            self.nesting -= 1;
            return;
        }
        if let Some(m) = self.mockups.as_mut() {
            m.draw(scene, id, content, warp, filters, base, world);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    struct Src {
        rev: Option<u64>,
        loads: usize,
    }

    impl MockupSource for Src {
        fn revision(&mut self, _: &ContentRef) -> Option<u64> {
            self.rev
        }
        fn bitmap(&mut self, _: &ContentRef) -> Option<MockupBitmap> {
            self.loads += 1;
            Some(MockupBitmap { width: 4, height: 4, rgba: vec![255; 64] })
        }
    }

    fn warp() -> PerspectiveWarp {
        PerspectiveWarp { corners: [(0.0, 0.0), (40.0, 4.0), (36.0, 30.0), (2.0, 26.0)] }
    }

    #[test]
    fn draws_caches_and_rebuilds_on_change() {
        let mut m = Mockups::new(Box::new(Src { rev: Some(1), loads: 0 }));
        let c = ContentRef::Linked("a.png".into());
        let mut scene = Scene::new();
        let id = NodeId(5);
        let w = warp();
        for _ in 0..3 {
            assert_eq!(m.draw(&mut scene, id, &c, Some(&w), &[], Affine::IDENTITY, Affine::IDENTITY), MockupDraw::Drawn);
        }
        assert_eq!(m.rebuilds, 1);
        let w2 = PerspectiveWarp { corners: [(0.0, 0.0), (50.0, 4.0), (36.0, 30.0), (2.0, 26.0)] };
        m.draw(&mut scene, id, &c, Some(&w2), &[], Affine::IDENTITY, Affine::IDENTITY);
        assert_eq!(m.rebuilds, 2);
        m.invalidate(id);
        m.draw(&mut scene, id, &c, Some(&w2), &[], Affine::IDENTITY, Affine::IDENTITY);
        assert_eq!(m.rebuilds, 3);
    }

    #[test]
    fn missing_content_draws_a_placeholder_and_empty_draws_nothing() {
        let mut m = Mockups::new(Box::new(Src { rev: None, loads: 0 }));
        let mut scene = Scene::new();
        let c = ContentRef::Linked("gone.png".into());
        assert_eq!(m.draw(&mut scene, NodeId(1), &c, None, &[], Affine::IDENTITY, Affine::IDENTITY), MockupDraw::Placeholder);
        assert_eq!(m.draw(&mut scene, NodeId(1), &ContentRef::Empty, None, &[], Affine::IDENTITY, Affine::IDENTITY), MockupDraw::Empty);
    }

    #[test]
    fn affine_fit_maps_source_corners() {
        let w = warp();
        let a = affine_fit(10.0, 5.0, Some(&w));
        let p = a * Point::new(10.0, 0.0);
        assert!((p.x - 40.0).abs() < 1e-9 && (p.y - 4.0).abs() < 1e-9);
        let q = a * Point::new(0.0, 5.0);
        assert!((q.x - 2.0).abs() < 1e-9 && (q.y - 26.0).abs() < 1e-9);
    }
}
