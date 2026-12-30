//! Drawing of raster layers from 256 px tiles (Req 9.1 to 9.3).
//!
//! Only the tiles that intersect the visible rectangle are requested, at the mip level that
//! matches the zoom (`lamina_raster::visible_tiles`). Tiles come from a [`RasterTileSource`],
//! the upload hook, and stay resident as Vello images in an LRU cache bounded in bytes. When a
//! tile falls out of the cache its image is dropped, which releases the GPU texture Vello made
//! for it, and the source is told through [`RasterTileSource::tile_evicted`].

use kurbo::{Affine, Rect};
use lamina_raster::{visible_tiles, LruCache, PixelRect, TileKey, TILE_SIZE};
use lamina_scene::{AdjustmentKind, BlobRef, TileMeta};
use peniko::{Blob, ImageAlphaType, ImageBrush, ImageData, ImageFormat};
use vello::Scene;

/// Decoded pixels of one tile, straight-alpha RGBA8.
pub struct TilePixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Supplies tile pixels to the renderer. Implementations decode from the blob store, the
/// scratch cache or a worker pool.
pub trait RasterTileSource: Send {
    /// Pixels of the tile, or `None` while it is not available yet. The first request for a
    /// tile is the signal to start decoding it (Req 9.2); the renderer asks again next frame.
    fn tile(&mut self, image: &BlobRef, key: TileKey) -> Option<TilePixels>;

    /// A tile left GPU residency. Optional bookkeeping.
    fn tile_evicted(&mut self, _image: &BlobRef, _key: TileKey) {}

    /// Coverage (0..=255, row-major, `width * height` of the tile) of a raster mask over a tile
    /// of the layer, or `None` when the mask is not available. Masks live in layer pixel space.
    fn mask_tile(&mut self, _mask: &BlobRef, _key: TileKey, _width: u32, _height: u32) -> Option<Vec<u8>> {
        None
    }
}

/// One Adjustment Layer applied to the layer below it, with its optional raster mask.
#[derive(Debug, Clone, PartialEq)]
pub struct AdjustStep {
    pub kind: AdjustmentKind,
    /// Mask blob and whether it is inverted.
    pub mask: Option<(BlobRef, bool)>,
}

impl AdjustStep {
    pub fn new(kind: AdjustmentKind) -> Self {
        Self { kind, mask: None }
    }
}

/// What one draw call did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RasterDrawStats {
    /// Tiles drawn.
    pub drawn: usize,
    /// Tiles in view that the source could not supply yet.
    pub pending: usize,
    /// Tiles uploaded this call.
    pub uploaded: usize,
    /// Tiles evicted this call.
    pub evicted: usize,
}

/// Draws raster layers and owns the GPU residency cache.
pub struct RasterTiles {
    source: Box<dyn RasterTileSource>,
    /// Keyed by image, tile and the hash of the adjustment stack the pixels were baked with.
    resident: LruCache<(BlobRef, TileKey, u64), ImageBrush>,
}

impl RasterTiles {
    /// `budget` is the most tile bytes kept resident.
    pub fn new(source: Box<dyn RasterTileSource>, budget: usize) -> Self {
        Self { source, resident: LruCache::new(budget) }
    }

    pub fn resident_tiles(&self) -> usize {
        self.resident.len()
    }

    pub fn resident_bytes(&self) -> usize {
        self.resident.used()
    }

    /// Changes the residency budget, evicting as needed.
    pub fn set_budget(&mut self, budget: usize) {
        for ((image, key, _), _) in self.resident.set_budget(budget) {
            self.source.tile_evicted(&image, key);
        }
    }

    /// Draws the visible tiles of one layer.
    ///
    /// * `base`: document to screen (pan and zoom).
    /// * `world`: layer pixels to document space.
    /// * `view`: visible rectangle in document space.
    /// * `adjust`: Adjustment Layers above this layer, bottom to top. They run on the CPU over
    ///   each visible tile before upload (Req 27.2). The stack's hash is part of the cache key,
    ///   so a parameter change re-bakes only the tiles that are drawn again.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        scene: &mut Scene,
        image: &BlobRef,
        tiles: &TileMeta,
        base: Affine,
        world: Affine,
        view: Rect,
        adjust: &[AdjustStep],
    ) -> RasterDrawStats {
        let mut stats = RasterDrawStats::default();
        let to_screen = base * world;
        let det = to_screen.determinant();
        if tiles.width == 0 || tiles.height == 0 || !det.is_finite() || det.abs() < 1e-18 {
            return stats;
        }
        // Visible rectangle in layer pixels. A rotated layer uses the bounds of the inverse
        // image, which may add a few tiles but never drops one.
        let inv = world.inverse();
        if !inv.as_coeffs().iter().all(|c| c.is_finite()) {
            return stats;
        }
        let r = inv.transform_rect_bbox(view);
        let rect = PixelRect { x0: r.x0, y0: r.y0, x1: r.x1, y1: r.y1 };
        let zoom = det.abs().sqrt();
        let stack = stack_hash(adjust);
        for key in visible_tiles(rect, zoom, tiles.width, tiles.height) {
            let id = (image.clone(), key, stack);
            if !self.resident.contains(&id) {
                let Some(mut px) = self.source.tile(image, key) else {
                    stats.pending += 1;
                    continue;
                };
                for step in adjust {
                    let mask = step.mask.as_ref().and_then(|(blob, inverted)| {
                        let mut m = self.source.mask_tile(blob, key, px.width, px.height)?;
                        if m.len() != px.width as usize * px.height as usize {
                            return None;
                        }
                        if *inverted {
                            m.iter_mut().for_each(|v| *v = 255 - *v);
                        }
                        Some(m)
                    });
                    // Commands reject invalid parameters, so an error here means a stale
                    // document; the tile then shows unadjusted.
                    let _ = crate::adjust_tile(&step.kind, &mut px, mask.as_deref());
                }
                let Some(brush) = to_brush(px) else {
                    stats.pending += 1;
                    continue;
                };
                let size = brush.image.data.len();
                for ((img, k, _), _) in self.resident.insert(id.clone(), brush, size) {
                    stats.evicted += 1;
                    self.source.tile_evicted(&img, k);
                }
                stats.uploaded += 1;
            }
            if let Some(brush) = self.resident.get(&id) {
                let scale = f64::from(1u32 << key.level.min(31));
                let span = f64::from(TILE_SIZE) * scale;
                let t = to_screen * Affine::translate((f64::from(key.x) * span, f64::from(key.y) * span)) * Affine::scale(scale);
                scene.draw_image(brush, t);
                stats.drawn += 1;
            }
        }
        stats
    }
}

fn stack_hash(adjust: &[AdjustStep]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    adjust.len().hash(&mut h);
    for k in adjust {
        format!("{k:?}").hash(&mut h);
    }
    h.finish()
}

fn to_brush(px: TilePixels) -> Option<ImageBrush> {
    let need = 4usize.checked_mul(px.width as usize)?.checked_mul(px.height as usize)?;
    if px.width == 0 || px.height == 0 || px.rgba.len() != need {
        return None;
    }
    Some(ImageBrush::new(ImageData {
        data: Blob::from(px.rgba),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::Alpha,
        width: px.width,
        height: px.height,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Log {
        requested: Vec<TileKey>,
        evicted: Vec<TileKey>,
    }

    struct Fake(Arc<Mutex<Log>>, bool);

    impl RasterTileSource for Fake {
        fn tile(&mut self, _image: &BlobRef, key: TileKey) -> Option<TilePixels> {
            self.0.lock().unwrap().requested.push(key);
            self.1.then(|| TilePixels { width: 256, height: 256, rgba: vec![255; 256 * 256 * 4] })
        }
        fn tile_evicted(&mut self, _image: &BlobRef, key: TileKey) {
            self.0.lock().unwrap().evicted.push(key);
        }
    }

    const TILE_BYTES: usize = 256 * 256 * 4;

    fn meta(w: u32, h: u32) -> TileMeta {
        TileMeta { width: w, height: h, tile_size: 256 }
    }

    #[test]
    fn requests_only_visible_tiles_at_the_matching_level() {
        let log = Arc::new(Mutex::new(Log::default()));
        let mut r = RasterTiles::new(Box::new(Fake(log.clone(), true)), 100 * TILE_BYTES);
        let mut scene = Scene::new();
        let id = BlobRef("img".into());
        // A 2048x2048 image, only the top-left 300x100 px in view at 1:1.
        let s = r.draw(&mut scene, &id, &meta(2048, 2048), Affine::IDENTITY, Affine::IDENTITY, Rect::new(0.0, 0.0, 300.0, 100.0), &[]);
        assert_eq!((s.drawn, s.uploaded), (2, 2));
        assert!(log.lock().unwrap().requested.iter().all(|k| k.level == 0 && k.y == 0 && k.x < 2));
        // Zoomed out 4x selects level 2 and the whole image is 2x2 tiles at that level.
        let s = r.draw(&mut scene, &id, &meta(2048, 2048), Affine::scale(0.25), Affine::IDENTITY, Rect::new(0.0, 0.0, 2048.0, 2048.0), &[]);
        assert_eq!(s.drawn, 4);
        assert!(log.lock().unwrap().requested.iter().any(|k| k.level == 2));
        // Already resident tiles are not requested again.
        let before = log.lock().unwrap().requested.len();
        let s = r.draw(&mut scene, &id, &meta(2048, 2048), Affine::scale(0.25), Affine::IDENTITY, Rect::new(0.0, 0.0, 2048.0, 2048.0), &[]);
        assert_eq!((s.drawn, s.uploaded), (4, 0));
        assert_eq!(log.lock().unwrap().requested.len(), before);
    }

    #[test]
    fn changing_the_adjustment_stack_rebakes_tiles() {
        let log = Arc::new(Mutex::new(Log::default()));
        let mut r = RasterTiles::new(Box::new(Fake(log, true)), 100 * TILE_BYTES);
        let mut scene = Scene::new();
        let id = BlobRef("img".into());
        let view = Rect::new(0.0, 0.0, 10.0, 10.0);
        let draw = |r: &mut RasterTiles, s: &mut Scene, a: &[AdjustStep]| {
            r.draw(s, &id, &meta(256, 256), Affine::IDENTITY, Affine::IDENTITY, view, a)
        };
        let inv = [AdjustStep::new(AdjustmentKind::Invert)];
        assert_eq!(draw(&mut r, &mut scene, &inv).uploaded, 1);
        assert_eq!(draw(&mut r, &mut scene, &inv).uploaded, 0);
        let exp = [AdjustStep::new(AdjustmentKind::Exposure { exposure: 1.0, offset: 0.0, gamma: 1.0 })];
        assert_eq!(draw(&mut r, &mut scene, &exp).uploaded, 1);
    }

    struct Masked;

    impl RasterTileSource for Masked {
        fn tile(&mut self, _image: &BlobRef, _key: TileKey) -> Option<TilePixels> {
            Some(TilePixels { width: 256, height: 256, rgba: vec![255; 256 * 256 * 4] })
        }
        fn mask_tile(&mut self, _mask: &BlobRef, _key: TileKey, w: u32, h: u32) -> Option<Vec<u8>> {
            Some(vec![0; (w * h) as usize])
        }
    }

    #[test]
    fn adjustment_mask_limits_the_adjusted_area() {
        let id = BlobRef("img".into());
        let view = Rect::new(0.0, 0.0, 10.0, 10.0);
        let first_byte = |mask: Option<(BlobRef, bool)>| {
            let mut r = RasterTiles::new(Box::new(Masked), 100 * TILE_BYTES);
            let steps = [AdjustStep { kind: AdjustmentKind::Invert, mask }];
            r.draw(&mut Scene::new(), &id, &meta(256, 256), Affine::IDENTITY, Affine::IDENTITY, view, &steps);
            let key = TileKey { level: 0, x: 0, y: 0 };
            r.resident.get(&(id.clone(), key, stack_hash(&steps))).map(|b| b.image.data.data()[0])
        };
        // Mask of zeros: nothing is inverted. Inverted mask: everything is.
        assert_eq!(first_byte(Some((BlobRef("m".into()), false))), Some(255));
        assert_eq!(first_byte(Some((BlobRef("m".into()), true))), Some(0));
        assert_eq!(first_byte(None), Some(0));
    }

    #[test]
    fn residency_stays_within_budget_and_reports_evictions() {
        let log = Arc::new(Mutex::new(Log::default()));
        let mut r = RasterTiles::new(Box::new(Fake(log.clone(), true)), 2 * TILE_BYTES);
        let mut scene = Scene::new();
        let id = BlobRef("img".into());
        let s = r.draw(&mut scene, &id, &meta(1024, 256), Affine::IDENTITY, Affine::IDENTITY, Rect::new(0.0, 0.0, 1024.0, 256.0), &[]);
        assert_eq!(s.uploaded, 4);
        assert_eq!(s.evicted, 2);
        assert!(r.resident_bytes() <= 2 * TILE_BYTES);
        assert_eq!(log.lock().unwrap().evicted.len(), 2);
        r.set_budget(TILE_BYTES);
        assert_eq!(r.resident_tiles(), 1);
    }

    #[test]
    fn unavailable_tiles_are_pending_and_offscreen_layers_draw_nothing() {
        let log = Arc::new(Mutex::new(Log::default()));
        let mut r = RasterTiles::new(Box::new(Fake(log.clone(), false)), TILE_BYTES);
        let mut scene = Scene::new();
        let id = BlobRef("img".into());
        let s = r.draw(&mut scene, &id, &meta(256, 256), Affine::IDENTITY, Affine::IDENTITY, Rect::new(0.0, 0.0, 10.0, 10.0), &[]);
        assert_eq!((s.drawn, s.pending), (0, 1));
        let s = r.draw(&mut scene, &id, &meta(256, 256), Affine::IDENTITY, Affine::translate((5000.0, 0.0)), Rect::new(0.0, 0.0, 10.0, 10.0), &[]);
        assert_eq!((s.drawn, s.pending), (0, 0));
        let s = r.draw(&mut scene, &id, &meta(256, 256), Affine::IDENTITY, Affine::scale(0.0), Rect::new(0.0, 0.0, 10.0, 10.0), &[]);
        assert_eq!(s, RasterDrawStats::default());
    }
}
