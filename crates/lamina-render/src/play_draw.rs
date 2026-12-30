//! Drawing for Play Mode (Req 48): fit and fill scaling, device bezels and the stack of frames
//! that make up one played moment.
//!
//! The caller prepares the graph (scroll offsets, sticky and fixed layers, transition overrides
//! are plain transforms in it) and says which frames to draw, where and how opaque.
//! [`SceneBuilder::build_play`] relocates each frame into the screen area of [`PlayLayout`] and
//! draws it through the normal node visitor, so a played frame looks like the canvas does.
//! Bezels are drawn from paths. They carry no device names or trademarked shapes.

use kurbo::{Affine, Point, Rect, RoundedRect, Size, Vec2};
use lamina_scene::{BlendMode, NodeId, NodeKind, Rgba, SceneGraph};
use peniko::Fill;
use vello::Scene;

use crate::compositor::gpu_blend_mode;
use crate::scene_builder::{solid, BuildStats, RenderOptions, SceneBuilder};

/// How a frame is scaled into the screen area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScaleMode {
    /// The whole frame is visible. Spare space shows the backdrop.
    #[default]
    Fit,
    /// The frame covers the whole screen area. Overflow is cropped.
    Fill,
}

/// The device frame drawn around the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Bezel {
    /// No device. The screen is the whole window.
    #[default]
    None,
    Phone,
    Tablet,
    Desktop,
}

/// Space kept around a device inside the window, in pixels.
const MARGIN: f64 = 24.0;
const WINDOW_BACKDROP: Rgba = Rgba::new(0.09, 0.09, 0.10, 1.0);
const BODY: Rgba = Rgba::new(0.05, 0.05, 0.06, 1.0);
const RIM: Rgba = Rgba::new(0.30, 0.31, 0.34, 1.0);
const SCREEN_OFF: Rgba = Rgba::new(0.0, 0.0, 0.0, 1.0);
const STAND: Rgba = Rgba::new(0.62, 0.63, 0.66, 1.0);

/// Where a frame appears in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayLayout {
    pub window: Size,
    pub bezel: Bezel,
    /// Outer rectangle of the device, `None` without a bezel.
    pub device: Option<Rect>,
    /// Area that shows the frame. Everything drawn for the frame is clipped to it.
    pub screen: Rect,
    /// Corner radius of the screen.
    pub screen_radius: f64,
    /// Whether the device is turned to landscape.
    pub landscape: bool,
    /// Pixels per frame unit.
    pub scale: f64,
    /// Window position of the frame's top-left corner.
    pub origin: Point,
    /// Size of the frame in its own units.
    pub frame: Size,
}

fn positive(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        1.0
    }
}

/// Largest `(w, h)` with the aspect of `aspect` (w / h) that fits into `avail`.
fn fit_aspect(avail: Size, aspect: f64) -> Size {
    let (aw, ah) = (avail.width.max(1.0), avail.height.max(1.0));
    if aw / ah > aspect {
        Size::new(ah * aspect, ah)
    } else {
        Size::new(aw, aw / aspect)
    }
}

/// Lays `frame` out in `window`: the device (if any), its screen, and the scale and offset
/// of the frame inside the screen.
pub fn play_layout(window: Size, frame: Size, bezel: Bezel, mode: ScaleMode) -> PlayLayout {
    let window = Size::new(positive(window.width), positive(window.height));
    let frame = Size::new(positive(frame.width), positive(frame.height));
    let landscape = frame.width > frame.height;
    let full = Rect::from_origin_size(Point::ORIGIN, window);
    let avail = Size::new((window.width - 2.0 * MARGIN).max(1.0), (window.height - 2.0 * MARGIN).max(1.0));
    let centred = |s: Size| Rect::from_center_size(full.center(), s);

    let (device, screen, radius) = match bezel {
        Bezel::None => (None, full, 0.0),
        Bezel::Phone | Bezel::Tablet => {
            let portrait_aspect = if bezel == Bezel::Phone { 9.0 / 19.5 } else { 3.0 / 4.0 };
            let aspect = if landscape { 1.0 / portrait_aspect } else { portrait_aspect };
            let dev = centred(fit_aspect(avail, aspect));
            let short = dev.width().min(dev.height());
            let (thick, corner) = if bezel == Bezel::Phone { (0.035, 0.13) } else { (0.05, 0.06) };
            let t = short * thick;
            let r = (short * corner - t).max(0.0);
            (Some(dev), dev.inflate(-t, -t), r)
        }
        Bezel::Desktop => {
            // Monitor body 16:10 with a stand below it that adds 18% of the body height.
            let total = fit_aspect(avail, 16.0 / (10.0 * 1.18));
            let body = Rect::new(0.0, 0.0, total.width, total.height / 1.18);
            let at = centred(total).origin();
            let body = body + Vec2::new(at.x, at.y);
            let t = body.width() * 0.02;
            let chin = body.width() * 0.05;
            (Some(body), Rect::new(body.x0 + t, body.y0 + t, body.x1 - t, body.y1 - chin), 2.0)
        }
    };

    let sw = screen.width().max(1.0);
    let sh = screen.height().max(1.0);
    let (kx, ky) = (sw / frame.width, sh / frame.height);
    let scale = match mode {
        ScaleMode::Fit => kx.min(ky),
        ScaleMode::Fill => kx.max(ky),
    };
    let origin = Point::new(screen.center().x - frame.width * scale / 2.0, screen.center().y - frame.height * scale / 2.0);
    PlayLayout { window, bezel, device, screen, screen_radius: radius, landscape, scale, origin, frame }
}

impl PlayLayout {
    /// Frame units to window pixels.
    pub fn frame_transform(&self) -> Affine {
        Affine::translate(self.origin.to_vec2()) * Affine::scale(self.scale)
    }

    /// The point of the frame under a window position, or `None` when the position is outside
    /// the screen or outside the frame (letterbox bars).
    pub fn to_frame(&self, p: Point) -> Option<Point> {
        if !self.screen.contains(p) {
            return None;
        }
        let q = Point::new((p.x - self.origin.x) / self.scale, (p.y - self.origin.y) / self.scale);
        (q.x >= 0.0 && q.y >= 0.0 && q.x <= self.frame.width && q.y <= self.frame.height).then_some(q)
    }
}

/// One frame of the played moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayLayer {
    pub frame: NodeId,
    /// Offset of the frame in its own units (a slide transition, an overlay position).
    pub dx: f64,
    pub dy: f64,
    /// 0 to 1.
    pub alpha: f64,
    /// Whether the frame paints its own background. A Smart Animate outgoing frame does not, so
    /// the incoming background stays.
    pub background: bool,
    /// Alpha of a black scrim drawn under this layer (the backdrop of an overlay).
    pub scrim: f32,
}

impl PlayLayer {
    /// A fully opaque frame at rest.
    pub fn shown(frame: NodeId) -> Self {
        Self { frame, dx: 0.0, dy: 0.0, alpha: 1.0, background: true, scrim: 0.0 }
    }
}

/// Bezel body under the screen.
fn draw_bezel_body(scene: &mut Scene, l: &PlayLayout) {
    let Some(dev) = l.device else { return };
    let body = solid(BODY);
    let rim = solid(RIM);
    match l.bezel {
        Bezel::None => {}
        Bezel::Phone | Bezel::Tablet => {
            let short = dev.width().min(dev.height());
            let corner = short * if l.bezel == Bezel::Phone { 0.13 } else { 0.06 };
            let shape = RoundedRect::from_rect(dev, corner);
            scene.fill(Fill::NonZero, Affine::IDENTITY, &body, None, &shape);
            scene.stroke(&kurbo::Stroke::new(1.5), Affine::IDENTITY, &rim, None, &shape);
        }
        Bezel::Desktop => {
            let shape = RoundedRect::from_rect(dev, dev.width() * 0.012);
            scene.fill(Fill::NonZero, Affine::IDENTITY, &body, None, &shape);
            scene.stroke(&kurbo::Stroke::new(1.5), Affine::IDENTITY, &rim, None, &shape);
            // Neck and base under the body.
            let stand = solid(STAND);
            let cx = dev.center().x;
            let neck_h = dev.height() * 0.10;
            let neck = Rect::new(cx - dev.width() * 0.05, dev.y1, cx + dev.width() * 0.05, dev.y1 + neck_h);
            scene.fill(Fill::NonZero, Affine::IDENTITY, &stand, None, &neck);
            let base_h = dev.height() * 0.08;
            let base = RoundedRect::new(cx - dev.width() * 0.16, dev.y1 + neck_h, cx + dev.width() * 0.16, dev.y1 + neck_h + base_h, base_h / 2.0);
            scene.fill(Fill::NonZero, Affine::IDENTITY, &stand, None, &base);
        }
    }
}

/// Camera cut-out and similar details above the screen.
fn draw_bezel_details(scene: &mut Scene, l: &PlayLayout) {
    let Some(dev) = l.device else { return };
    let dark = solid(SCREEN_OFF);
    let s = l.screen;
    match l.bezel {
        Bezel::Phone => {
            // A pill at the screen edge nearest the device's top.
            let (long, thin) = (s.width().min(s.height()) * 0.28, s.width().min(s.height()) * 0.065);
            let pill = if l.landscape {
                Rect::from_center_size(Point::new(s.x0 + thin * 1.1, s.center().y), Size::new(thin, long))
            } else {
                Rect::from_center_size(Point::new(s.center().x, s.y0 + thin * 1.1), Size::new(long, thin))
            };
            scene.fill(Fill::NonZero, Affine::IDENTITY, &dark, None, &RoundedRect::from_rect(pill, thin / 2.0));
        }
        Bezel::Tablet => {
            let r = dev.width().min(dev.height()) * 0.008;
            let c = if l.landscape {
                Point::new((dev.x0 + s.x0) / 2.0, dev.center().y)
            } else {
                Point::new(dev.center().x, (dev.y0 + s.y0) / 2.0)
            };
            scene.fill(Fill::NonZero, Affine::IDENTITY, &solid(RIM), None, &kurbo::Circle::new(c, r));
        }
        Bezel::Desktop | Bezel::None => {}
    }
}

impl SceneBuilder {
    /// Builds one Play Mode image: window backdrop, device, then each layer bottom to top,
    /// clipped to the screen. The graph must have its auto-layout resolved already (Play Mode
    /// bakes it), because each layer is drawn from the graph as it is.
    pub fn build_play(&mut self, graph: &SceneGraph, layers: &[PlayLayer], layout: &PlayLayout, opts: &RenderOptions) -> (Scene, BuildStats) {
        let mut scene = Scene::new();
        let mut stats = BuildStats::default();
        self.begin_pass();
        let window = Rect::from_origin_size(Point::ORIGIN, layout.window);
        scene.fill(Fill::NonZero, Affine::IDENTITY, &solid(WINDOW_BACKDROP), None, &window);
        draw_bezel_body(&mut scene, layout);

        let screen = RoundedRect::from_rect(layout.screen, layout.screen_radius);
        scene.fill(Fill::NonZero, Affine::IDENTITY, &solid(if layout.device.is_some() { SCREEN_OFF } else { opts.background }), None, &screen);
        scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &screen);
        let to_window = layout.frame_transform();
        for layer in layers {
            self.draw_play_layer(&mut scene, graph, layer, layout, to_window, opts, &mut stats);
        }
        scene.pop_layer();
        draw_bezel_details(&mut scene, layout);
        self.end_pass();
        (scene, stats)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_play_layer(&mut self, scene: &mut Scene, graph: &SceneGraph, layer: &PlayLayer, layout: &PlayLayout, to_window: Affine, opts: &RenderOptions, stats: &mut BuildStats) {
        let Some(node) = graph.get(layer.frame) else { return };
        let size = match &node.kind {
            NodeKind::Artboard { size } | NodeKind::Frame { size, .. } => *size,
            _ => return,
        };
        let world = graph.world_transform(layer.frame);
        let det = world.determinant();
        if !det.is_finite() || det.abs() < 1e-12 || !layer.dx.is_finite() || !layer.dy.is_finite() {
            return;
        }
        if layer.scrim > 0.0 {
            let shade = solid(Rgba::new(0.0, 0.0, 0.0, layer.scrim.clamp(0.0, 1.0)));
            scene.fill(Fill::NonZero, Affine::IDENTITY, &shade, None, &layout.screen);
        }
        // Frame position in the window: its own origin goes to (dx, dy) in frame units.
        let base = to_window * Affine::translate((layer.dx, layer.dy)) * world.inverse();
        let view = world.transform_rect_bbox(Rect::from_origin_size(Point::ORIGIN, size)).inflate(2.0, 2.0);
        let parent_world = node.parent.map_or(Affine::IDENTITY, |p| graph.world_transform(p));
        let alpha = layer.alpha.clamp(0.0, 1.0) as f32;
        if alpha <= 0.0 {
            return;
        }
        let layered = alpha < 1.0;
        if layered {
            scene.push_layer(Fill::NonZero, gpu_blend_mode(BlendMode::Normal), alpha, Affine::IDENTITY, &layout.screen);
        }
        let mut o = *opts;
        if !layer.background {
            o.artboard_fill = Rgba::new(0.0, 0.0, 0.0, 0.0);
        }
        self.visit(graph, layer.frame, parent_world, base, view, &o, scene, stats);
        if layered {
            scene.pop_layer();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: Size = Size::new(800.0, 600.0);

    #[test]
    fn fit_shows_the_whole_frame_and_fill_covers_the_screen() {
        let frame = Size::new(400.0, 400.0);
        let fit = play_layout(WIN, frame, Bezel::None, ScaleMode::Fit);
        assert_eq!(fit.scale, 1.5);
        assert_eq!(fit.origin, Point::new(100.0, 0.0));
        let fill = play_layout(WIN, frame, Bezel::None, ScaleMode::Fill);
        assert_eq!(fill.scale, 2.0);
        // The frame is wider than the screen in y and is centred.
        assert_eq!(fill.origin, Point::new(0.0, -100.0));
        assert_eq!(fit.screen, Rect::new(0.0, 0.0, 800.0, 600.0));
    }

    #[test]
    fn letterbox_and_outside_points_map_to_nothing() {
        let l = play_layout(WIN, Size::new(400.0, 400.0), Bezel::None, ScaleMode::Fit);
        assert_eq!(l.to_frame(Point::new(10.0, 300.0)), None, "left bar");
        assert_eq!(l.to_frame(Point::new(400.0, 300.0)), Some(Point::new(200.0, 200.0)));
        let b = play_layout(WIN, Size::new(390.0, 844.0), Bezel::Phone, ScaleMode::Fit);
        assert_eq!(b.to_frame(Point::new(2.0, 2.0)), None, "outside the device");
    }

    #[test]
    fn bezels_keep_the_screen_inside_the_device_and_inside_the_window() {
        for bezel in [Bezel::Phone, Bezel::Tablet, Bezel::Desktop] {
            for frame in [Size::new(390.0, 844.0), Size::new(1280.0, 720.0)] {
                let l = play_layout(WIN, frame, bezel, ScaleMode::Fit);
                let dev = l.device.expect("a bezel has a device");
                assert!(dev.contains_rect(l.screen), "{bezel:?} {frame:?}: {dev:?} vs {:?}", l.screen);
                assert!(Rect::from_origin_size(Point::ORIGIN, WIN).contains_rect(dev));
                // Fit keeps the frame inside the screen.
                let content = Rect::from_origin_size(l.origin, Size::new(frame.width * l.scale, frame.height * l.scale));
                assert!(l.screen.inflate(0.01, 0.01).contains_rect(content));
            }
        }
        // A portrait frame gives a portrait phone; a landscape frame turns it.
        let p = play_layout(WIN, Size::new(390.0, 844.0), Bezel::Phone, ScaleMode::Fit);
        assert!(!p.landscape && p.device.unwrap().height() > p.device.unwrap().width());
        let l = play_layout(WIN, Size::new(844.0, 390.0), Bezel::Phone, ScaleMode::Fit);
        assert!(l.landscape && l.device.unwrap().width() > l.device.unwrap().height());
    }

    #[test]
    fn degenerate_sizes_do_not_produce_non_finite_layouts() {
        let l = play_layout(Size::new(0.0, f64::NAN), Size::new(0.0, -3.0), Bezel::Phone, ScaleMode::Fill);
        assert!(l.scale.is_finite() && l.origin.x.is_finite() && l.origin.y.is_finite());
    }

    fn two_frames() -> (SceneGraph, NodeId, NodeId) {
        let mut g = SceneGraph::new();
        let mk = |g: &mut SceneGraph, x: f64, rgb: f32| {
            let mut n = lamina_scene::Node::artboard("a", Size::new(100.0, 200.0));
            n.transform = Affine::translate((x, 0.0));
            let id = g.insert(g.root(), g.get(g.root()).unwrap().children.len(), n).unwrap();
            let sp = lamina_scene::lamina_geom::SubPath::new(
                [(10.0, 10.0), (50.0, 10.0), (50.0, 50.0), (10.0, 50.0)]
                    .iter()
                    .map(|(a, b)| lamina_scene::lamina_geom::Anchor::corner(Point::new(*a, *b)))
                    .collect(),
                true,
            );
            let mut p = lamina_scene::Node::vector_path("p", vec![sp]);
            if let NodeKind::VectorPath { fill, .. } = &mut p.kind {
                *fill = Some(lamina_scene::Fill { color: Rgba::new(rgb, 0.0, 0.0, 1.0), rule: lamina_scene::FillRule::NonZero });
            }
            g.insert(id, 0, p).unwrap();
            id
        };
        let a = mk(&mut g, 0.0, 1.0);
        let b = mk(&mut g, 5000.0, 0.5);
        (g, a, b)
    }

    #[test]
    fn frames_far_apart_on_the_canvas_are_drawn_where_the_layout_puts_them() {
        let (g, a, b) = two_frames();
        let layout = play_layout(Size::new(200.0, 400.0), Size::new(100.0, 200.0), Bezel::None, ScaleMode::Fit);
        let mut sb = SceneBuilder::new();
        let opts = RenderOptions::default();
        let (_, one) = sb.build_play(&g, &[PlayLayer::shown(b)], &layout, &opts);
        assert_eq!(one.drawn, 1, "a frame 5000 units away is not culled");
        let both = [PlayLayer::shown(a), PlayLayer { alpha: 0.5, dx: 100.0, ..PlayLayer::shown(b) }];
        let (_, two) = sb.build_play(&g, &both, &layout, &opts);
        assert_eq!(two.drawn, 2);
        let none = [PlayLayer { alpha: 0.0, ..PlayLayer::shown(a) }, PlayLayer::shown(NodeId(9999))];
        assert_eq!(sb.build_play(&g, &none, &layout, &opts).1.drawn, 0);
    }
}
