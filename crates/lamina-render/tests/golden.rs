//! Golden-image and rendering comparison tests (Req 1.5, 1.7, 14.7).
//!
//! The Vello output of a scene is compared with the `resvg` rendering of the SVG exported
//! from the same scene. A pixel counts as different when any channel differs by more than
//! [`CHANNEL_TOLERANCE`]. The comparison passes when at most [`MAX_DIFF_FRACTION`] (2%) of
//! the pixels differ.
//!
//! Tests that need a GPU skip with a message when no adapter (hardware or fallback) is
//! available, because CI runners may lack one.

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::task::{Context, Poll, Waker};

use lamina_render::{RenderOptions, SceneBuilder, Viewport};
use lamina_scene::kurbo::{Affine, Point, Size};
use lamina_scene::lamina_geom::{Anchor, SubPath};
use lamina_scene::{
    Cap, Fill, FillRule, Join, Node, NodeId, NodeKind, Rgba, SceneGraph, Stroke,
};
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};

/// Maximum per-channel difference (out of 255) before a pixel counts as different.
const CHANNEL_TOLERANCE: u8 = 32;
/// Maximum fraction of differing pixels (Req 14.7: within 2%).
const MAX_DIFF_FRACTION: f64 = 0.02;

const W: u32 = 128;
const H: u32 = 96;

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
// Image comparison
// ---------------------------------------------------------------------------

/// Straight RGBA8 image.
struct Image {
    w: u32,
    h: u32,
    data: Vec<u8>,
}

/// Fraction of pixels where any channel differs by more than `CHANNEL_TOLERANCE`.
fn diff_fraction(a: &Image, b: &Image) -> f64 {
    assert_eq!((a.w, a.h), (b.w, b.h), "image sizes differ");
    let total = (a.w * a.h) as usize;
    let differing = a
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.data.as_chunks::<4>().0.iter())
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > CHANNEL_TOLERANCE))
        .count();
    differing as f64 / total as f64
}

fn non_background_fraction(img: &Image) -> f64 {
    let n = img
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[..3] != [255, 255, 255])
        .count();
    n as f64 / (img.w * img.h) as f64
}

// ---------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------

fn rgba(r: f32, g: f32, b: f32) -> Rgba {
    Rgba::new(r, g, b, 1.0)
}

fn poly(pts: &[(f64, f64)], closed: bool) -> SubPath {
    SubPath::new(pts.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect(), closed)
}

fn smooth(pts: &[(f64, f64)], closed: bool) -> SubPath {
    let mut sp = SubPath::new(
        pts.iter().map(|&(x, y)| Anchor::smooth(Point::new(x, y))).collect(),
        closed,
    );
    lamina_scene::lamina_geom::SplineSolver::solve_all(&mut sp);
    sp
}

fn add_path(
    g: &mut SceneGraph,
    parent: NodeId,
    subpaths: Vec<SubPath>,
    fill: Option<Fill>,
    stroke: Option<Stroke>,
    transform: Affine,
) -> NodeId {
    let mut n = Node::new("p", NodeKind::VectorPath { subpaths, fill, stroke });
    n.transform = transform;
    let at = g.get(parent).unwrap().children.len();
    g.insert(parent, at, n).unwrap()
}

fn solid(r: f32, g: f32, b: f32) -> Option<Fill> {
    Some(Fill { color: rgba(r, g, b), rule: FillRule::NonZero })
}

fn new_doc() -> (SceneGraph, NodeId) {
    let mut g = SceneGraph::new();
    let a = g
        .insert(g.root(), 0, Node::artboard("A", Size::new(W as f64, H as f64)))
        .unwrap();
    (g, a)
}

fn scene_rects() -> (SceneGraph, NodeId) {
    let (mut g, a) = new_doc();
    let rect = |x: f64, y: f64, w: f64, h: f64| {
        poly(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h)], true)
    };
    add_path(&mut g, a, vec![rect(10.0, 10.0, 60.0, 40.0)], solid(0.9, 0.1, 0.1), None, Affine::IDENTITY);
    add_path(&mut g, a, vec![rect(40.0, 30.0, 70.0, 50.0)], solid(0.1, 0.3, 0.9), None, Affine::IDENTITY);
    (g, a)
}

fn scene_strokes() -> (SceneGraph, NodeId) {
    let (mut g, a) = new_doc();
    let mut st = Stroke::new(rgba(0.0, 0.0, 0.0), 6.0);
    st.join = Join::Round;
    st.cap = Cap::Round;
    add_path(
        &mut g,
        a,
        vec![poly(&[(15.0, 20.0), (60.0, 75.0), (110.0, 20.0)], false)],
        None,
        Some(st),
        Affine::IDENTITY,
    );
    let mut st2 = Stroke::new(rgba(0.0, 0.5, 0.2), 4.0);
    st2.join = Join::Bevel;
    add_path(
        &mut g,
        a,
        vec![poly(&[(20.0, 85.0), (60.0, 55.0), (100.0, 85.0)], true)],
        solid(0.95, 0.85, 0.2),
        Some(st2),
        Affine::IDENTITY,
    );
    (g, a)
}

fn scene_curves_and_groups() -> (SceneGraph, NodeId) {
    let (mut g, a) = new_doc();
    let grp = {
        let mut n = Node::group("g");
        n.transform = Affine::translate((64.0, 48.0)) * Affine::rotate(0.4);
        let at = g.get(a).unwrap().children.len();
        g.insert(a, at, n).unwrap()
    };
    add_path(
        &mut g,
        grp,
        vec![smooth(&[(-40.0, 0.0), (0.0, -30.0), (40.0, 0.0), (0.0, 30.0)], true)],
        solid(0.5, 0.2, 0.7),
        Some(Stroke::new(rgba(0.1, 0.1, 0.1), 3.0)),
        Affine::IDENTITY,
    );
    add_path(
        &mut g,
        grp,
        vec![poly(&[(-10.0, -10.0), (10.0, -10.0), (10.0, 10.0), (-10.0, 10.0)], true)],
        solid(1.0, 1.0, 0.0),
        None,
        Affine::scale(1.5),
    );
    (g, a)
}

fn scene_even_odd() -> (SceneGraph, NodeId) {
    let (mut g, a) = new_doc();
    let outer = poly(&[(10.0, 10.0), (118.0, 10.0), (118.0, 86.0), (10.0, 86.0)], true);
    let inner = poly(&[(40.0, 30.0), (88.0, 30.0), (88.0, 66.0), (40.0, 66.0)], true);
    add_path(
        &mut g,
        a,
        vec![outer, inner],
        Some(Fill { color: rgba(0.0, 0.4, 0.8), rule: FillRule::EvenOdd }),
        None,
        Affine::IDENTITY,
    );
    (g, a)
}

fn scene_hidden() -> (SceneGraph, NodeId) {
    let (mut g, a) = scene_rects();
    let hidden = add_path(
        &mut g,
        a,
        vec![poly(&[(0.0, 0.0), (128.0, 0.0), (128.0, 96.0), (0.0, 96.0)], true)],
        solid(0.0, 0.0, 0.0),
        None,
        Affine::IDENTITY,
    );
    g.get_mut(hidden).unwrap().visible = false;
    (g, a)
}

fn all_scenes() -> Vec<(&'static str, (SceneGraph, NodeId))> {
    vec![
        ("rects", scene_rects()),
        ("strokes", scene_strokes()),
        ("curves_and_groups", scene_curves_and_groups()),
        ("even_odd", scene_even_odd()),
        ("hidden_node", scene_hidden()),
    ]
}

// ---------------------------------------------------------------------------
// Renderers
// ---------------------------------------------------------------------------

fn white_opts() -> RenderOptions {
    RenderOptions {
        pixel_grid: false,
        background: Rgba::new(1.0, 1.0, 1.0, 1.0),
        artboard_fill: Rgba::new(1.0, 1.0, 1.0, 1.0),
        show_production: false,
    }
}

/// Rasterizes the exported SVG of `artboard` with `resvg` over white.
fn render_resvg(g: &SceneGraph, artboard: NodeId) -> Image {
    let svg = lamina_svg::export_artboard(g, artboard, &lamina_svg::SvgOptions::default())
        .expect("export succeeds");
    let tree = resvg::usvg::Tree::from_str(
        &svg,
        &resvg::usvg::Options::default(),
        &resvg::usvg::Resolvers::default(),
    )
        .expect("exported SVG parses");
    let mut pixmap = resvg::tiny_skia::Pixmap::new(W, H).unwrap();
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    Image { w: W, h: H, data: pixmap.data().to_vec() }
}

/// A headless wgpu device with a Vello renderer.
struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    vello: Renderer,
    lost: Arc<AtomicBool>,
}

impl Gpu {
    /// Creates a device on a hardware adapter, or the fallback adapter if none exists.
    /// Returns `None` when no adapter can be created at all.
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
                label: Some("golden test device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            })) else {
                continue;
            };
            let lost = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&lost);
            device.set_device_lost_callback(move |_, _| flag.store(true, Ordering::SeqCst));
            let Ok(vello) = Renderer::new(
                &device,
                RendererOptions { antialiasing_support: AaSupport::area_only(), ..Default::default() },
            ) else {
                continue;
            };
            return Some(Self { device, queue, vello, lost });
        }
        None
    }

    /// Renders `scene` to an offscreen texture and reads it back.
    fn render(&mut self, scene: &Scene) -> Image {
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("golden target"),
            size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let params = RenderParams {
            base_color: peniko::Color::WHITE,
            width: W,
            height: H,
            antialiasing_method: AaConfig::Area,
        };
        self.vello
            .render_to_texture(&self.device, &self.queue, scene, &view, &params)
            .expect("vello renders");

        let padded = (W * 4).next_multiple_of(256);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("golden readback"),
            size: (padded * H) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("golden copy") });
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(H),
                },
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
        Image { w: W, h: H, data }
    }
}

fn build_scene(g: &SceneGraph) -> Scene {
    let vp = Viewport::new(Size::new(W as f64, H as f64));
    SceneBuilder::new().build(g, &vp, &white_opts(), None).0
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
// Tests
// ---------------------------------------------------------------------------

/// The comparator accepts identical images and rejects clearly different ones, so the
/// golden comparison below cannot pass vacuously. Needs no GPU.
#[test]
fn comparator_detects_differences() {
    let (g, a) = scene_rects();
    let r = render_resvg(&g, a);
    assert_eq!(diff_fraction(&r, &r), 0.0);
    // The reference rendering must contain content, not just the white background.
    assert!(non_background_fraction(&r) > 0.2);

    let (g2, a2) = scene_even_odd();
    let other = render_resvg(&g2, a2);
    assert!(diff_fraction(&r, &other) > MAX_DIFF_FRACTION);
}

/// Hidden Nodes are absent from the SVG reference as well (Req 3.11, 14.1).
#[test]
fn resvg_reference_skips_hidden_nodes() {
    let (g, a) = scene_hidden();
    let (g_vis, a_vis) = scene_rects();
    assert!(diff_fraction(&render_resvg(&g, a), &render_resvg(&g_vis, a_vis)) < 0.001);
}

/// Vello output matches `resvg` rendering of the exported SVG within 2% (Req 1.5, 14.7).
#[test]
fn vello_matches_resvg_on_exported_svg() {
    let mut gpu = gpu_or_skip!();
    for (name, (g, a)) in all_scenes() {
        let reference = render_resvg(&g, a);
        let actual = gpu.render(&build_scene(&g));
        let frac = diff_fraction(&actual, &reference);
        assert!(
            frac <= MAX_DIFF_FRACTION,
            "scene `{name}`: {:.2}% of pixels differ (limit {:.0}%)",
            frac * 100.0,
            MAX_DIFF_FRACTION * 100.0
        );
    }
}

/// Rendering the same scene twice gives the same image (stable golden output).
#[test]
fn vello_output_is_deterministic() {
    let mut gpu = gpu_or_skip!();
    let (g, _) = scene_curves_and_groups();
    let a = gpu.render(&build_scene(&g));
    let b = gpu.render(&build_scene(&g));
    assert_eq!(diff_fraction(&a, &b), 0.0);
}

/// Simulates GPU device loss: the device is destroyed, the lost callback fires, a fresh
/// device is created, and rendering on it matches the reference again (Req 1.7).
#[test]
fn rendering_recovers_after_simulated_device_loss() {
    let mut gpu = gpu_or_skip!();
    let (g, a) = scene_strokes();
    let scene = build_scene(&g);
    let reference = render_resvg(&g, a);
    assert!(diff_fraction(&gpu.render(&scene), &reference) <= MAX_DIFF_FRACTION);

    assert!(!gpu.lost.load(Ordering::SeqCst));
    gpu.device.destroy();
    let _ = gpu.device.poll(wgpu::PollType::Poll);
    assert!(gpu.lost.load(Ordering::SeqCst), "device-lost callback must fire");
    drop(gpu);

    // Recovery: recreate the device and all device-bound resources, then render again.
    let mut recovered = gpu_or_skip!();
    let after = recovered.render(&scene);
    assert!(diff_fraction(&after, &reference) <= MAX_DIFF_FRACTION);
}
