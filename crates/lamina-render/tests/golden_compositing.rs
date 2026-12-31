//! Golden-image tests of the GPU compositing path against the CPU reference (Req 23.5, 27.2,
//! 29.2).
//!
//! Each case renders with Vello on a headless wgpu device and compares the pixels with the CPU
//! reference compositor in `lamina_render::composite_layers`. A pixel differs when any channel
//! is off by more than [`CHANNEL_TOLERANCE`] (32/255). A case passes when at most
//! [`MAX_DIFF_FRACTION`] (2%) of the pixels differ.
//!
//! * Blend modes: every mode except Linear Burn, which the GPU only approximates with Multiply.
//! * Raster tiles with an Adjustment stack: the GPU path bakes the stack per tile on the CPU
//!   and uploads it; the reference applies the same stack to the same pixels.
//! * Layer Styles and Smart Filters: the styled or filtered pixels are produced by the CPU
//!   reference and drawn through Vello, so the test covers upload and compositing.
//!
//! Tests that need a GPU skip with a message when no adapter (hardware or fallback) exists.

use std::future::Future;
use std::pin::pin;
use std::sync::{mpsc, Arc, Mutex};
use std::task::{Context, Poll, Waker};

use lamina_raster::spec::Rgba as Px8;
use lamina_raster::TileKey;
use lamina_render::{
    adjust_tile, apply_node_filters, apply_node_styles, composite_layers, Buffer, Content, Layer, RasterTileSource,
    RenderOptions, SceneBuilder, StyledImage, TilePixels, Viewport, SUPPORTED_MODES,
};
use lamina_scene::kurbo::{Affine, Point, Size};
use lamina_scene::lamina_geom::{Anchor, SubPath};
use lamina_scene::{
    AdjustmentKind, BlendMode, BlobRef, ContentRef, Fill, FillRule, FilterSpec, Node, NodeId, NodeKind, Rgba,
    SceneGraph, SmartFilter, StyleSpec, TileMeta,
};
use peniko::{Blob, ImageAlphaType, ImageBrush, ImageData, ImageFormat};
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};

/// Maximum per-channel difference (out of 255) before a pixel counts as different.
const CHANNEL_TOLERANCE: u8 = 32;
/// Maximum fraction of differing pixels.
const MAX_DIFF_FRACTION: f64 = 0.02;

const W: u32 = 64;
const H: u32 = 48;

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

// ---------------------------------------------------------------------------
// Images and comparison
// ---------------------------------------------------------------------------

/// Straight RGBA8 image of the test canvas size.
struct Image {
    data: Vec<u8>,
}

fn diff_fraction(a: &Image, b: &Image) -> f64 {
    assert_eq!(a.data.len(), b.data.len(), "image sizes differ");
    let differing = a
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.data.as_chunks::<4>().0.iter())
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > CHANNEL_TOLERANCE))
        .count();
    differing as f64 / f64::from(W * H)
}

fn assert_matches(case: &str, gpu: &Image, cpu: &Image) {
    let frac = diff_fraction(gpu, cpu);
    assert!(
        frac <= MAX_DIFF_FRACTION,
        "{case}: {:.2}% of pixels differ (limit {:.0}%)",
        frac * 100.0,
        MAX_DIFF_FRACTION * 100.0
    );
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn buffer_to_image(b: &Buffer) -> Image {
    Image { data: b.px.iter().flat_map(|p| [to_u8(p[0]), to_u8(p[1]), to_u8(p[2]), to_u8(p[3])]).collect() }
}

fn white() -> Buffer {
    Buffer::filled(W as usize, H as usize, [1.0; 4])
}

fn paint_rect(b: &mut Buffer, x0: usize, y0: usize, x1: usize, y1: usize, c: [f32; 4]) {
    for y in y0..y1 {
        for x in x0..x1 {
            b.px[y * b.width + x] = c;
        }
    }
}

/// Straight RGBA8 pixels (`w * h * 4`) placed at `(ox, oy)` on a transparent canvas.
fn place(px: &[u8], w: usize, h: usize, ox: usize, oy: usize) -> Buffer {
    let mut b = Buffer::transparent(W as usize, H as usize);
    for y in 0..h {
        for x in 0..w {
            let (cx, cy) = (x + ox, y + oy);
            if cx < W as usize && cy < H as usize {
                let s = &px[(y * w + x) * 4..][..4];
                b.px[cy * b.width + cx] = [
                    f32::from(s[0]) / 255.0,
                    f32::from(s[1]) / 255.0,
                    f32::from(s[2]) / 255.0,
                    f32::from(s[3]) / 255.0,
                ];
            }
        }
    }
    b
}

/// CPU reference: `layers` composited over opaque white.
fn cpu_over_white(layers: Vec<Layer>) -> Image {
    let mut all = vec![Layer::new(Content::Pixels(white()))];
    all.extend(layers);
    buffer_to_image(&composite_layers(&all, W as usize, H as usize))
}

// ---------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------

fn rgba(c: [f32; 3]) -> Rgba {
    Rgba::new(c[0], c[1], c[2], 1.0)
}

fn rect_path(x0: f64, y0: f64, x1: f64, y1: f64) -> SubPath {
    let pts = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    SubPath::new(pts.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect(), true)
}

fn new_doc() -> (SceneGraph, NodeId) {
    let mut g = SceneGraph::new();
    let a = g.insert(g.root(), 0, Node::artboard("A", Size::new(f64::from(W), f64::from(H)))).unwrap();
    (g, a)
}

fn add_node(g: &mut SceneGraph, parent: NodeId, node: Node) -> NodeId {
    let at = g.get(parent).unwrap().children.len();
    g.insert(parent, at, node).unwrap()
}

fn add_rect(g: &mut SceneGraph, parent: NodeId, r: (f64, f64, f64, f64), color: [f32; 3]) -> NodeId {
    let kind = NodeKind::VectorPath {
        subpaths: vec![rect_path(r.0, r.1, r.2, r.3)],
        fill: Some(Fill { color: rgba(color), rule: FillRule::NonZero }),
        stroke: None,
    };
    add_node(g, parent, Node::new("rect", kind))
}

fn render_opts() -> RenderOptions {
    RenderOptions { pixel_grid: false, background: Rgba::new(1.0, 1.0, 1.0, 1.0), artboard_fill: Rgba::new(1.0, 1.0, 1.0, 1.0), show_production: false }
}

fn viewport() -> Viewport {
    Viewport::new(Size::new(f64::from(W), f64::from(H)))
}

// ---------------------------------------------------------------------------
// GPU
// ---------------------------------------------------------------------------

/// A headless wgpu device with a Vello renderer.
struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    vello: Renderer,
}

impl Gpu {
    /// Hardware adapter, or the fallback adapter. `None` when neither can be created.
    fn try_new() -> Option<Self> {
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
            let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("golden compositing device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            })) else {
                continue;
            };
            let Ok(vello) = Renderer::new(
                &device,
                RendererOptions { antialiasing_support: AaSupport::area_only(), ..Default::default() },
            ) else {
                continue;
            };
            return Some(Self { device, queue, vello });
        }
        None
    }

    /// Renders `scene` over white to an offscreen texture and reads it back.
    fn render(&mut self, scene: &Scene) -> Image {
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("golden compositing target"),
            size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let params =
            RenderParams { base_color: peniko::Color::WHITE, width: W, height: H, antialiasing_method: AaConfig::Area };
        self.vello.render_to_texture(&self.device, &self.queue, scene, &view, &params).expect("vello renders");

        let padded = (W * 4).next_multiple_of(256);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("golden compositing readback"),
            size: u64::from(padded * H),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc =
            self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("golden copy") });
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(H) },
            },
            wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let (tx, rx) = mpsc::channel();
        buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll");
        rx.recv().expect("map callback").expect("buffer maps");
        let mut data = Vec::with_capacity((W * H * 4) as usize);
        {
            let view = buf.slice(..).get_mapped_range().expect("mapped range");
            for row in 0..H as usize {
                let start = row * padded as usize;
                data.extend_from_slice(&view[start..start + (W * 4) as usize]);
            }
        }
        buf.unmap();
        Image { data }
    }

    /// Builds and renders the scene graph through the real [`SceneBuilder`].
    fn render_graph(&mut self, builder: &mut SceneBuilder, g: &SceneGraph) -> Image {
        let scene = builder.build(g, &viewport(), &render_opts(), None).0;
        self.render(&scene)
    }

    /// Draws straight RGBA8 pixels at `(ox, oy)` through Vello, as the compositor uploads them.
    fn render_pixels(&mut self, px: &[u8], w: u32, h: u32, ox: f64, oy: f64) -> Image {
        let brush = ImageBrush::new(ImageData {
            data: Blob::from(px.to_vec()),
            format: ImageFormat::Rgba8,
            alpha_type: ImageAlphaType::Alpha,
            width: w,
            height: h,
        });
        let mut scene = Scene::new();
        scene.draw_image(&brush, Affine::translate((ox, oy)));
        self.render(&scene)
    }
}

macro_rules! gpu_or_skip {
    () => {
        match Gpu::try_new() {
            Some(gpu) => gpu,
            None => {
                eprintln!("SKIPPED: no wgpu adapter available on this machine");
                return;
            }
        }
    };
}

// ---------------------------------------------------------------------------
// Blend modes
// ---------------------------------------------------------------------------

const LEFT: [f32; 3] = [0.8, 0.3, 0.2];
const RIGHT: [f32; 3] = [0.2, 0.5, 0.9];
const TOP: [f32; 3] = [0.3, 0.7, 0.4];
const TOP_RECT: (usize, usize, usize, usize) = (16, 8, 48, 40);
const TOP_OPACITY: f32 = 0.75;

fn blend_graph(mode: BlendMode) -> SceneGraph {
    let (mut g, a) = new_doc();
    add_rect(&mut g, a, (0.0, 0.0, 32.0, 48.0), LEFT);
    add_rect(&mut g, a, (32.0, 0.0, 64.0, 48.0), RIGHT);
    let top = add_rect(&mut g, a, (16.0, 8.0, 48.0, 40.0), TOP);
    let n = g.get_mut(top).unwrap();
    n.blend = mode;
    n.opacity = TOP_OPACITY;
    g
}

fn blend_reference(mode: BlendMode) -> Image {
    let mut backdrop = Buffer::transparent(W as usize, H as usize);
    paint_rect(&mut backdrop, 0, 0, 32, 48, [LEFT[0], LEFT[1], LEFT[2], 1.0]);
    paint_rect(&mut backdrop, 32, 0, 64, 48, [RIGHT[0], RIGHT[1], RIGHT[2], 1.0]);
    let mut top = Buffer::transparent(W as usize, H as usize);
    let (x0, y0, x1, y1) = TOP_RECT;
    paint_rect(&mut top, x0, y0, x1, y1, [TOP[0], TOP[1], TOP[2], 1.0]);
    let mut top_layer = Layer::new(Content::Pixels(top));
    top_layer.blend = mode;
    top_layer.opacity = TOP_OPACITY;
    cpu_over_white(vec![Layer::new(Content::Pixels(backdrop)), top_layer])
}

/// The reference differs between modes, so the comparison below cannot pass vacuously. Needs
/// no GPU.
#[test]
fn comparator_separates_blend_modes() {
    let multiply = blend_reference(BlendMode::Multiply);
    assert_eq!(diff_fraction(&multiply, &multiply), 0.0);
    assert!(diff_fraction(&multiply, &blend_reference(BlendMode::Difference)) > MAX_DIFF_FRACTION);
}

/// Vello matches the CPU compositor for every blend mode except Linear Burn (Req 23.5).
#[test]
fn gpu_blend_modes_match_cpu_reference() {
    let mut gpu = gpu_or_skip!();
    let mut builder = SceneBuilder::new();
    for mode in SUPPORTED_MODES.into_iter().filter(|m| *m != BlendMode::LinearBurn) {
        let actual = gpu.render_graph(&mut builder, &blend_graph(mode));
        assert_matches(&format!("blend mode {mode:?}"), &actual, &blend_reference(mode));
    }
}

// ---------------------------------------------------------------------------
// Raster tiles with an Adjustment stack
// ---------------------------------------------------------------------------

fn gradient_tile() -> TilePixels {
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        for x in 0..W {
            let alpha = if x >= W - 16 && y >= H - 12 { 128 } else { 255 };
            rgba.extend_from_slice(&[(x * 4) as u8, (y * 5) as u8, (255 - x * 3) as u8, alpha]);
        }
    }
    TilePixels { width: W, height: H, rgba }
}

struct OneTile(Arc<Mutex<u32>>);

impl RasterTileSource for OneTile {
    fn tile(&mut self, _image: &BlobRef, key: TileKey) -> Option<TilePixels> {
        *self.0.lock().unwrap() += 1;
        (key.level == 0 && key.x == 0 && key.y == 0).then(gradient_tile)
    }
}

fn adjustment_stack() -> Vec<AdjustmentKind> {
    vec![
        AdjustmentKind::BrightnessContrast { brightness: 0.2, contrast: 0.3 },
        AdjustmentKind::HueSaturation { hue: 40.0, saturation: -0.2, lightness: 0.0 },
    ]
}

/// Raster tiles under an Adjustment stack match the CPU reference (Req 27.2).
#[test]
fn gpu_raster_tiles_with_adjustment_stack_match_cpu_reference() {
    let mut gpu = gpu_or_skip!();
    let (mut g, a) = new_doc();
    let layer = NodeKind::RasterLayer {
        image: BlobRef("golden".into()),
        tiles: TileMeta { width: W, height: H, tile_size: 256 },
        alpha_lock: false,
    };
    add_node(&mut g, a, Node::new("raster", layer));
    let stack = adjustment_stack();
    for kind in &stack {
        add_node(&mut g, a, Node::new("adjustment", NodeKind::Adjustment { kind: kind.clone() }));
    }
    let requests = Arc::new(Mutex::new(0));
    let mut builder = SceneBuilder::new();
    builder.set_raster_source(Box::new(OneTile(Arc::clone(&requests))), 1 << 24);
    let actual = gpu.render_graph(&mut builder, &g);
    assert!(*requests.lock().unwrap() > 0, "the raster source was never asked for a tile");

    let mut px = gradient_tile();
    for kind in &stack {
        adjust_tile(kind, &mut px, None).unwrap();
    }
    let reference = cpu_over_white(vec![Layer::new(Content::Pixels(place(&px.rgba, W as usize, H as usize, 0, 0)))]);
    assert_matches("raster tile with adjustment stack", &actual, &reference);

    // The adjusted result must differ from the unadjusted tile, so the stack is exercised.
    let plain = cpu_over_white(vec![Layer::new(Content::Pixels(place(
        &gradient_tile().rgba,
        W as usize,
        H as usize,
        0,
        0,
    )))]);
    assert!(diff_fraction(&reference, &plain) > MAX_DIFF_FRACTION);
}

// ---------------------------------------------------------------------------
// Layer Styles and Smart Filters
// ---------------------------------------------------------------------------

fn content_square() -> StyledImage {
    let mut img = StyledImage::from_pixel(24, 24, Px8([0, 0, 0, 0]));
    for y in 4..20 {
        for x in 4..20 {
            img.put_pixel(x, y, Px8([200, 40, 40, 255]));
        }
    }
    img
}

/// A layer style (drop shadow) uploaded through Vello matches the CPU reference (Req 29.2).
#[test]
fn gpu_layer_style_matches_cpu_reference() {
    let mut gpu = gpu_or_skip!();
    let mut node = Node::new("styled", NodeKind::Group);
    node.appearance.styles = vec![StyleSpec::DropShadow { dx: 3.0, dy: 3.0, blur: 2.0, color: [0.0, 0.0, 0.0, 1.0] }];
    let (styled, pad) = apply_node_styles(&node, &content_square());
    assert!(pad > 0);
    let (w, h) = (styled.width(), styled.height());
    let (ox, oy) = (20usize, 12usize);

    let actual = gpu.render_pixels(styled.as_raw(), w, h, ox as f64, oy as f64);
    let reference =
        cpu_over_white(vec![Layer::new(Content::Pixels(place(styled.as_raw(), w as usize, h as usize, ox, oy)))]);
    assert_matches("layer style", &actual, &reference);
}

/// A Smart Filter result uploaded through Vello matches the CPU reference (Req 29.2).
#[test]
fn gpu_smart_filter_matches_cpu_reference() {
    let mut gpu = gpu_or_skip!();
    let filters = vec![SmartFilter { name: "blur".into(), enabled: true, spec: Some(FilterSpec::Gaussian { radius: 2.0 }) }];
    let node = Node::new("sc", NodeKind::SmartContainer { content: ContentRef::Empty, filters, warp: None });
    let content = content_square();
    let filtered = apply_node_filters(&node, &content);
    assert_ne!(filtered.as_raw(), content.as_raw(), "the filter must change the pixels");
    let (w, h) = (filtered.width(), filtered.height());
    let (ox, oy) = (24usize, 12usize);

    let actual = gpu.render_pixels(filtered.as_raw(), w, h, ox as f64, oy as f64);
    let reference =
        cpu_over_white(vec![Layer::new(Content::Pixels(place(filtered.as_raw(), w as usize, h as usize, ox, oy)))]);
    assert_matches("smart filter", &actual, &reference);
}
