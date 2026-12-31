//! Headless rendering of a world rectangle to RGBA8 (Req 56.1), used by Asset Slice export.
//!
//! [`OffscreenRenderer::try_new`] creates a wgpu device without a surface, on a hardware adapter
//! or else the fallback adapter, and a Vello renderer on it. It returns `None` when the machine
//! has no adapter at all, and the caller then falls back to a CPU rasteriser.
//!
//! The scene is built by a [`SceneBuilder`] at 1x for the region and then scaled by
//! `width / region width` and `height / region height`, so the output is exactly the requested
//! pixel size whatever the rounding. Artboard and canvas backgrounds are transparent.

use std::future::Future;
use std::pin::pin;
use std::sync::mpsc;
use std::task::{Context, Poll, Waker};

use kurbo::{Affine, Rect, Size, Vec2};
use lamina_scene::{Rgba, SceneGraph};
use vello::{AaConfig, AaSupport, RenderParams, RendererOptions, Scene};

use crate::{RenderOptions, SceneBuilder, Viewport};

fn block_on<F: Future>(fut: F) -> F::Output {
    let mut cx = Context::from_waker(Waker::noop());
    let mut fut = pin!(fut);
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// A wgpu device with a Vello renderer that draws to textures.
pub struct OffscreenRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    vello: vello::Renderer,
    /// Name of the adapter, for reports.
    adapter_name: String,
}

impl OffscreenRenderer {
    /// Creates the device, or `None` when no adapter (hardware or fallback) is available.
    pub fn try_new() -> Option<Self> {
        // CI runners have no usable GPU and their software drivers can crash the process.
        // Setting LAMINA_NO_GPU skips device creation so callers use the CPU path.
        if std::env::var_os("LAMINA_NO_GPU").is_some() {
            return None;
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        for fallback in [false, true] {
            let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: fallback,
                compatible_surface: None,
                ..Default::default()
            }));
            let Ok(adapter) = adapter else { continue };
            let adapter_name = adapter.get_info().name;
            let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("slice export device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            })) else {
                continue;
            };
            let Ok(vello) = vello::Renderer::new(
                &device,
                RendererOptions { antialiasing_support: AaSupport::area_only(), ..Default::default() },
            ) else {
                continue;
            };
            return Some(Self { device, queue, vello, adapter_name });
        }
        None
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Largest width or height this device can draw.
    pub fn max_side(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// Draws `region` of `graph` into a `width` by `height` image and returns straight (not
    /// premultiplied) RGBA8 rows without padding.
    pub fn render_region(
        &mut self,
        builder: &mut SceneBuilder,
        graph: &SceneGraph,
        region: Rect,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        if width == 0 || height == 0 || width > self.max_side() || height > self.max_side() {
            return Err(format!("{width}x{height} pixels is outside what this GPU can draw ({} per side)", self.max_side()));
        }
        if !(region.width() > 0.0 && region.height() > 0.0) {
            return Err("the region is empty".into());
        }
        let mut vp = Viewport::new(Size::new(region.width(), region.height()));
        vp.pan = Vec2::new(-region.x0, -region.y0);
        let clear = Rgba::new(0.0, 0.0, 0.0, 0.0);
        let opts = RenderOptions { pixel_grid: false, background: clear, artboard_fill: clear, show_production: false };
        let (inner, _) = builder.build(graph, &vp, &opts, None);
        let mut scene = Scene::new();
        scene.append(&inner, Some(Affine::scale_non_uniform(f64::from(width) / region.width(), f64::from(height) / region.height())));
        self.render_scene(&scene, width, height, vello::peniko::Color::TRANSPARENT)
    }

    /// Draws one Play Mode image (Req 48): the layers in the layout's window, as straight RGBA8.
    pub fn render_play(
        &mut self,
        builder: &mut SceneBuilder,
        graph: &SceneGraph,
        layers: &[crate::PlayLayer],
        layout: &crate::PlayLayout,
        opts: &RenderOptions,
    ) -> Result<Vec<u8>, String> {
        let (scene, _) = builder.build_play(graph, layers, layout, opts);
        self.render_scene(&scene, layout.window.width as u32, layout.window.height as u32, vello::peniko::Color::BLACK)
    }

    /// Draws a finished scene into a `width` by `height` image on `base_color` and returns
    /// straight (not premultiplied) RGBA8 rows without padding. Play Mode draws its frames
    /// through this (Req 48).
    pub fn render_scene(&mut self, scene: &Scene, width: u32, height: u32, base_color: vello::peniko::Color) -> Result<Vec<u8>, String> {
        if width == 0 || height == 0 || width > self.max_side() || height > self.max_side() {
            return Err(format!("{width}x{height} pixels is outside what this GPU can draw ({} per side)", self.max_side()));
        }
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("slice target"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let params = RenderParams { base_color, width, height, antialiasing_method: AaConfig::Area };
        self.vello.render_to_texture(&self.device, &self.queue, scene, &view, &params).map_err(|e| e.to_string())?;

        let padded = (width * 4).next_multiple_of(256);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("slice readback"),
            size: u64::from(padded) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("slice copy") });
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(height) },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let (tx, rx) = mpsc::channel();
        buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let mut data = Vec::with_capacity(width as usize * height as usize * 4);
        {
            let view = buf.slice(..).get_mapped_range().map_err(|e| e.to_string())?;
            for row in 0..height as usize {
                let start = row * padded as usize;
                data.extend_from_slice(&view[start..start + width as usize * 4]);
            }
        }
        buf.unmap();
        if PREMULTIPLIED_OUTPUT {
            unpremultiply(&mut data);
        }
        Ok(data)
    }

    /// Draws a viewport scene (screen space, as `SceneBuilder::build` returns it) on
    /// `background`, as straight RGBA8. The accessibility and colour view effects start here.
    pub fn render_viewport(&mut self, scene: &Scene, width: u32, height: u32, background: Rgba) -> Result<Vec<u8>, String> {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let base = vello::peniko::Color::from_rgba8(q(background.r), q(background.g), q(background.b), q(background.a));
        self.render_scene(scene, width, height, base)
    }

    /// Draws a viewport scene (CSS pixels) magnified by `scale` into a `width` by `height` image,
    /// as straight RGBA8. The editor canvas draws its frames through this.
    pub fn render_viewport_scaled(&mut self, scene: &Scene, scale: f64, width: u32, height: u32, background: Rgba) -> Result<Vec<u8>, String> {
        let mut scaled = Scene::new();
        scaled.append(scene, Some(Affine::scale(scale)));
        self.render_viewport(&scaled, width, height, background)
    }

    /// Draws only the reading or focus order badges on a transparent image, as straight RGBA8.
    /// They are drawn apart from the artwork so a colour simulation does not recolour them.
    pub fn render_order_badges(
        &mut self,
        markers: &[lamina_a11y::OrderMarker],
        vp: &Viewport,
        kind: lamina_a11y::OrderKind,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        let mut scene = Scene::new();
        crate::draw_order_overlay(&mut scene, markers, vp, kind);
        self.render_scene(&scene, width, height, vello::peniko::Color::TRANSPARENT)
    }
}

/// Lays straight-alpha `top` over straight-alpha `base` in place. Both are RGBA8 of one size.
pub fn composite_over(base: &mut [u8], top: &[u8]) {
    for (b, t) in base.as_chunks_mut::<4>().0.iter_mut().zip(top.as_chunks::<4>().0) {
        let ta = u32::from(t[3]);
        if ta == 0 {
            continue;
        }
        let ba = u32::from(b[3]);
        // Result alpha, scaled to 0..=255 * 255 to keep integer maths exact enough.
        let out_a = ta * 255 + ba * (255 - ta);
        if out_a == 0 {
            continue;
        }
        for i in 0..3 {
            let num = u32::from(t[i]) * ta * 255 + u32::from(b[i]) * ba * (255 - ta);
            b[i] = ((num + out_a / 2) / out_a).min(255) as u8;
        }
        b[3] = ((out_a + 127) / 255).min(255) as u8;
    }
}

/// Whether Vello's output texture holds premultiplied colour (checked by the test below).
const PREMULTIPLIED_OUTPUT: bool = true;

#[allow(clippy::chunks_exact_to_as_chunks)]
fn unpremultiply(rgba: &mut [u8]) {
    for p in rgba.chunks_exact_mut(4) {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_scene::lamina_geom::{Anchor, SubPath};
    use lamina_scene::{Fill, FillRule, Node, NodeKind};

    fn graph() -> SceneGraph {
        let mut g = SceneGraph::new();
        let a = g.insert(g.root(), 0, Node::artboard("A", Size::new(40.0, 20.0))).unwrap();
        let pts = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)];
        let sp = SubPath::new(pts.iter().map(|(x, y)| Anchor::corner(kurbo::Point::new(*x, *y))).collect(), true);
        let mut n = Node::vector_path("r", vec![sp]);
        if let NodeKind::VectorPath { fill, .. } = &mut n.kind {
            *fill = Some(Fill { color: Rgba::new(1.0, 0.0, 0.0, 0.5), rule: FillRule::NonZero });
        }
        g.insert(a, 0, n).unwrap();
        g
    }

    #[test]
    fn unpremultiply_restores_straight_colour() {
        let mut px = [128, 0, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0];
        unpremultiply(&mut px);
        assert_eq!(px, [255, 0, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }

    /// Needs an adapter; skips on machines without one.
    #[test]
    fn region_renders_at_the_exact_size_with_transparent_background_and_straight_alpha() {
        let Some(mut gpu) = OffscreenRenderer::try_new() else {
            eprintln!("SKIPPED: no wgpu adapter available on this machine");
            return;
        };
        let g = graph();
        let px = gpu.render_region(&mut SceneBuilder::new(), &g, Rect::new(0.0, 0.0, 40.0, 20.0), 80, 40).unwrap();
        assert_eq!(px.len(), 80 * 40 * 4);
        let at = |x: usize, y: usize| &px[(y * 80 + x) * 4..(y * 80 + x) * 4 + 4];
        let inside = at(10, 20);
        assert!(inside[0] >= 250 && inside[1] <= 5 && inside[2] <= 5, "straight red expected, got {inside:?}");
        assert!((i32::from(inside[3]) - 128).abs() <= 3, "half alpha expected, got {inside:?}");
        assert_eq!(at(70, 20)[3], 0, "outside the shape is transparent");
        // A region that starts at the shape's far edge shows only transparency on the left half.
        let shifted = gpu.render_region(&mut SceneBuilder::new(), &g, Rect::new(10.0, 0.0, 50.0, 20.0), 40, 20).unwrap();
        assert!(shifted[(10 * 40 + 2) * 4 + 3] > 100 && shifted[(10 * 40 + 30) * 4 + 3] == 0);
    }

    #[test]
    fn composite_over_blends_straight_alpha() {
        let mut base = [0u8, 0, 255, 255, 10, 20, 30, 255];
        // Opaque red over blue, then nothing over the second pixel.
        composite_over(&mut base, &[255, 0, 0, 255, 0, 0, 0, 0]);
        assert_eq!(base, [255, 0, 0, 255, 10, 20, 30, 255]);
        // Half-transparent white over black gives mid grey, still opaque.
        let mut b = [0u8, 0, 0, 255];
        composite_over(&mut b, &[255, 255, 255, 128]);
        assert!((i32::from(b[0]) - 128).abs() <= 1 && b[3] == 255, "{b:?}");
    }
}
