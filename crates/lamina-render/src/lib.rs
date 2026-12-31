//! lamina-render: viewport camera, Vello scene builder, overlays.

mod a11y_view;
mod adjustments;
mod autolayout_draw;
mod clip;
mod compositor;
mod effects;
mod gpu;
mod instances;
mod mockup;
mod offscreen;
mod overlay;
mod pages;
mod play_draw;
mod production;
mod prototype_draw;
mod raster_tiles;
mod scene_builder;
mod softproof;
mod table_draw;
mod text_draw;
mod token_bind;
mod width;

pub use a11y_view::{apply_cvd, draw_order_overlay, A11yViewOptions};
pub use adjustments::{adjust_tile, adjust_tiles};
pub use compositor::*;
pub use effects::{apply_node_filters, apply_node_styles, node_styles_css, StyledImage};
pub use gpu::*;
pub use mockup::{affine_fit, MockupBitmap, MockupDraw, MockupSource, Mockups};
pub use offscreen::{composite_over, OffscreenRenderer};
pub use overlay::*;
pub use pages::{draw_page_guides, PageGuideOptions};
pub use play_draw::{play_layout, Bezel, PlayLayer, PlayLayout, ScaleMode};
pub use production::{dieline_paths, dieline_style, DielineStyle, DIELINE_WIDTH_PX};
pub use raster_tiles::{AdjustStep, RasterDrawStats, RasterTileSource, RasterTiles, TilePixels};
pub use scene_builder::*;
pub use softproof::{intent_of, ProofError, ProofOptions, ProofPass, ProofStats};
pub use table_draw::{draw_slice, table_slices, TableDrawer, TableStats};
pub use text_draw::{TextDrawer, TextStats};
pub use token_bind::graph_with_tokens;
pub use vello::Scene;

use kurbo::{Point, Size, Vec2};

/// Minimum zoom level (1%).
pub const MIN_ZOOM: f64 = 0.01;
/// Maximum zoom level (25600%).
pub const MAX_ZOOM: f64 = 256.0;

/// Camera mapping world space to screen space: `screen = world * zoom + pan`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub zoom: f64,
    pub pan: Vec2,
    pub size: Size,
}

impl Viewport {
    pub fn new(size: Size) -> Self {
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
            size,
        }
    }

    /// Multiplies the zoom by `factor`, clamped to `[MIN_ZOOM, MAX_ZOOM]`,
    /// keeping the world point under `screen_pt` fixed. Non-finite or
    /// non-positive factors are ignored.
    pub fn zoom_at(&mut self, screen_pt: Point, factor: f64) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let new_zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let world = self.to_world(screen_pt);
        self.zoom = new_zoom;
        // screen_pt = world * zoom + pan  =>  pan = screen_pt - world * zoom
        self.pan = screen_pt.to_vec2() - world.to_vec2() * new_zoom;
    }

    /// Translates the view by `delta` screen pixels.
    pub fn pan_by(&mut self, delta: Vec2) {
        self.pan += delta;
    }

    /// Converts a screen point to world coordinates.
    pub fn to_world(&self, p: Point) -> Point {
        ((p.to_vec2() - self.pan) / self.zoom).to_point()
    }

    /// Converts a world point to screen coordinates.
    pub fn to_screen(&self, p: Point) -> Point {
        (p.to_vec2() * self.zoom + self.pan).to_point()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp() -> Viewport {
        Viewport::new(Size::new(800.0, 600.0))
    }

    #[test]
    fn zoom_keeps_pointer_anchored() {
        let mut v = vp();
        v.pan = Vec2::new(30.0, -20.0);
        let p = Point::new(250.0, 130.0);
        let before = v.to_world(p);
        v.zoom_at(p, 2.5);
        let after = v.to_world(p);
        assert!((before - after).hypot() < 1e-9);
        assert_eq!(v.zoom, 2.5);
    }

    #[test]
    fn zoom_clamps_to_range() {
        let mut v = vp();
        let p = Point::new(100.0, 100.0);
        let before = v.to_world(p);
        v.zoom_at(p, 1e9);
        assert_eq!(v.zoom, MAX_ZOOM);
        assert!((v.to_world(p) - before).hypot() < 1e-9);
        v.zoom_at(p, 1e-12);
        assert_eq!(v.zoom, MIN_ZOOM);
    }

    #[test]
    fn invalid_factor_is_ignored() {
        let mut v = vp();
        let orig = v;
        v.zoom_at(Point::ORIGIN, f64::NAN);
        v.zoom_at(Point::ORIGIN, 0.0);
        v.zoom_at(Point::ORIGIN, -2.0);
        assert_eq!(v, orig);
    }

    #[test]
    fn pan_round_trip_and_shift() {
        let mut v = vp();
        v.zoom = 4.0;
        let orig = v;
        let w = Point::new(10.0, 20.0);
        let s0 = v.to_screen(w);
        let d = Vec2::new(13.0, -7.0);
        v.pan_by(d);
        assert_eq!(v.to_screen(w) - s0, d);
        v.pan_by(-d);
        assert_eq!(v, orig);
    }
}
