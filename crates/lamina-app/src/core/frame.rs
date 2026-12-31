//! The editor canvas. The WebView covers the main window, so a wgpu surface on the window cannot
//! be seen. Frames are drawn offscreen instead, the way Play Mode and the view effects are, and
//! the page paints the returned RGBA on a `<canvas>`.
//!
//! The GPU path uses [`OffscreenRenderer`] (set `LAMINA_NO_GPU` to skip it). Without an adapter
//! the CPU path rasterises the viewport region with `resvg` (the slice exporter's rasteriser)
//! over the canvas colour and the Artboard fills. The CPU path does not draw raster layers,
//! smart containers, tables, effects, overlays or the pixel grid.

use lamina_export::slices::{SliceRasterizer as _, SvgRasterizer};
use lamina_render::{composite_over, OffscreenRenderer, RenderOptions, MAX_ZOOM, MIN_ZOOM};
use lamina_scene::kurbo::{Rect, Shape as _, Size};
use lamina_scene::{NodeKind, Rgba};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::play::base64;
use super::AppCore;
use crate::dto::ViewportDto;
use crate::error::BridgeError;

type Result<T> = std::result::Result<T, BridgeError>;

/// Largest side of a CPU frame, to bound memory.
const MAX_CPU_SIDE: f64 = 4096.0;
/// Space kept around the Artboards by Fit, in screen pixels.
const FIT_MARGIN: f64 = 40.0;
/// Fit never zooms in past this, so a tiny Artboard does not fill the screen.
const FIT_MAX_ZOOM: f64 = 4.0;

/// One editor frame: straight RGBA8 rows, base64 encoded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FrameDto {
    pub width: u32,
    pub height: u32,
    pub rgba: String,
}

pub(crate) struct FrameState {
    /// Device pixels per CSS pixel.
    scale: f64,
    gpu_tried: bool,
    gpu: Option<OffscreenRenderer>,
}

impl Default for FrameState {
    fn default() -> Self {
        Self { scale: 1.0, gpu_tried: false, gpu: None }
    }
}

fn quantise(c: Rgba) -> [u8; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [q(c.r), q(c.g), q(c.b), q(c.a)]
}

impl AppCore {
    /// Sets the device pixel ratio frames are drawn at.
    pub fn set_frame_scale(&mut self, scale: f64) -> Result<()> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(BridgeError::invalid("the frame scale must be a positive number"));
        }
        self.frame.scale = scale.clamp(0.25, 4.0);
        Ok(())
    }

    /// Draws the current viewport (all Artboards, content and overlays) to RGBA.
    pub fn render_frame_dto(&mut self) -> Result<FrameDto> {
        self.draw_frame(true)
    }

    /// `allow_gpu` false forces the CPU path, whatever the machine has.
    pub(super) fn draw_frame(&mut self, allow_gpu: bool) -> Result<FrameDto> {
        let mut gpu = if allow_gpu {
            if !self.frame.gpu_tried {
                self.frame.gpu_tried = true;
                self.frame.gpu = OffscreenRenderer::try_new();
            }
            self.frame.gpu.take()
        } else {
            None
        };
        let result = self.draw_frame_with(gpu.as_mut());
        if allow_gpu {
            self.frame.gpu = gpu;
        }
        result
    }

    fn draw_frame_with(&mut self, gpu: Option<&mut OffscreenRenderer>) -> Result<FrameDto> {
        let Size { width: cw, height: ch } = self.viewport.size;
        let max_side = gpu.as_ref().map_or(MAX_CPU_SIDE, |g| f64::from(g.max_side()));
        let mut scale = self.frame.scale;
        let longest = cw.max(ch) * scale;
        if longest > max_side {
            scale *= max_side / longest;
        }
        let w = (cw * scale).floor().max(1.0) as u32;
        let h = (ch * scale).floor().max(1.0) as u32;

        let opts = RenderOptions { pixel_grid: self.pixel_grid, ..Default::default() };
        let overlay = self.overlay();
        self.sync_text_styles();
        let scene = self.build_scene(&opts, overlay.as_ref());
        let mut rgba = None;
        if let Some(g) = gpu {
            match g.render_viewport_scaled(&scene, scale, w, h, opts.background) {
                Ok(px) => rgba = Some(px),
                Err(e) => eprintln!("lamina: GPU frame failed, drawing on the CPU: {e}"),
            }
        }
        let rgba = match rgba {
            Some(px) => px,
            None => self.draw_frame_cpu(&opts, scale, w, h),
        };
        Ok(FrameDto { width: w, height: h, rgba: base64(&rgba) })
    }

    fn draw_frame_cpu(&self, opts: &RenderOptions, scale: f64, w: u32, h: u32) -> Vec<u8> {
        let vp = &self.viewport;
        let mut px = quantise(opts.background).repeat(w as usize * h as usize);
        // Artboard fills, so an Artboard stands out from the canvas colour.
        let fill = quantise(opts.artboard_fill);
        for b in self.artboard_bounds() {
            let sx = |x: f64| ((x * vp.zoom + vp.pan.x) * scale).round().clamp(0.0, f64::from(w)) as usize;
            let sy = |y: f64| ((y * vp.zoom + vp.pan.y) * scale).round().clamp(0.0, f64::from(h)) as usize;
            let (x0, x1, y0, y1) = (sx(b.x0), sx(b.x1), sy(b.y0), sy(b.y1));
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * w as usize + x) * 4;
                    px[i..i + 4].copy_from_slice(&fill);
                }
            }
        }
        let region = Rect::from_points(vp.to_world((0.0, 0.0).into()), vp.to_world((vp.size.width, vp.size.height).into()));
        match (SvgRasterizer { graph: &self.doc.graph }).render(region, w, h) {
            Ok(top) => composite_over(&mut px, &top),
            Err(e) => eprintln!("lamina: CPU frame drew only the Artboards: {e}"),
        }
        px
    }

    /// World bounds of every top-level Artboard.
    fn artboard_bounds(&self) -> Vec<Rect> {
        let g = &self.doc.graph;
        let Some(root) = g.get(g.root()) else { return Vec::new() };
        root.children
            .iter()
            .filter_map(|id| match &g.get(*id)?.kind {
                NodeKind::Artboard { size } => Some((g.world_transform(*id) * Rect::from_origin_size((0.0, 0.0), *size).to_path(0.1)).bounding_box()),
                _ => None,
            })
            .collect()
    }

    /// Zooms and pans so every Artboard is visible with a margin. Returns the new viewport.
    pub fn fit_view(&mut self) -> ViewportDto {
        let Some(all) = self.artboard_bounds().into_iter().reduce(|a, b| a.union(b)) else {
            return self.viewport_dto();
        };
        let size = self.viewport.size;
        if all.width() > 0.0 && all.height() > 0.0 && size.width > 0.0 && size.height > 0.0 {
            let aw = (size.width - 2.0 * FIT_MARGIN).max(1.0);
            let ah = (size.height - 2.0 * FIT_MARGIN).max(1.0);
            let zoom = (aw / all.width()).min(ah / all.height()).clamp(MIN_ZOOM, FIT_MAX_ZOOM.min(MAX_ZOOM));
            let c = all.center();
            self.viewport.zoom = zoom;
            self.viewport.pan = lamina_scene::kurbo::Vec2::new(size.width / 2.0 - c.x * zoom, size.height / 2.0 - c.y * zoom);
        }
        self.viewport_dto()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::lamina_geom::primitives;
    use lamina_scene::{Fill, FillRule, Node};

    fn decode(s: &str) -> Vec<u8> {
        const A: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let (mut acc, mut bits) = (0u32, 0);
        for c in s.bytes().filter(|c| *c != b'=') {
            acc = (acc << 6) | A.find(c as char).unwrap() as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        out
    }

    /// The CPU path (forced, so `LAMINA_NO_GPU` is not needed) is deterministic: canvas colour,
    /// white Artboard, red rectangle.
    #[test]
    fn cpu_frame_shows_canvas_artboard_and_a_filled_rect_at_known_pixels() {
        let mut c = AppCore::new();
        c.set_viewport(&ViewportDto { zoom: 1.0, pan_x: 10.0, pan_y: 10.0, width: 120.0, height: 80.0 }).unwrap();
        let artboard = c.doc.graph.get(c.doc.graph.root()).unwrap().children[0];
        let rect = Rect::new(0.0, 0.0, 20.0, 20.0);
        let mut n = Node::vector_path("R", vec![primitives::rectangle(rect)]);
        n.kind = NodeKind::VectorPath {
            subpaths: vec![primitives::rectangle(rect)],
            fill: Some(Fill { color: Rgba::new(1.0, 0.0, 0.0, 1.0), rule: FillRule::NonZero }),
            stroke: None,
        };
        c.doc.graph.insert(artboard, 0, n).unwrap();

        let f = c.draw_frame(false).unwrap();
        assert_eq!((f.width, f.height), (120, 80));
        let px = decode(&f.rgba);
        assert_eq!(px.len(), 120 * 80 * 4);
        let at = |x: usize, y: usize| px[(y * 120 + x) * 4..(y * 120 + x) * 4 + 4].to_vec();
        assert_eq!(at(20, 20), [255, 0, 0, 255], "inside the rectangle");
        assert_eq!(at(60, 50), [255, 255, 255, 255], "on the Artboard");
        assert_eq!(at(3, 3), quantise(RenderOptions::default().background).to_vec(), "on the canvas");
    }

    #[test]
    fn fit_view_centres_the_artboard_inside_the_viewport() {
        let mut c = AppCore::new();
        c.set_viewport(&ViewportDto { zoom: 1.0, pan_x: 0.0, pan_y: 0.0, width: 1000.0, height: 600.0 }).unwrap();
        let v = c.fit_view();
        let (aw, ah) = crate::core::DEFAULT_ARTBOARD_SIZE;
        assert!(v.zoom < 1.0 && aw * v.zoom <= 1000.0 && ah * v.zoom <= 600.0);
        assert!((v.pan_x + aw * v.zoom / 2.0 - 500.0).abs() < 1e-6 && (v.pan_y + ah * v.zoom / 2.0 - 300.0).abs() < 1e-6);
    }
}
