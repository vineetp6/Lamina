//! CPU reference for Layer Styles (Req 28): Drop Shadow, Inner Shadow, Outer Glow, Inner Glow,
//! Colour Overlay, Gradient Overlay, Stroke and Bevel and Emboss on an RGBA layer, and the CSS
//! equivalents of their parameters (Req 28.4).
//!
//! The layer is straight-alpha RGBA8 (`image::RgbaImage`). Its alpha channel is the shape the
//! styles follow. Shadows, glows and an outside stroke are drawn beneath or around it, so
//! [`apply_styles`] returns a canvas larger by [`style_padding`] on every side, with the source
//! at offset `(padding, padding)`.
//!
//! Draw order is fixed, as in Photoshop: Drop Shadow and Outer Glow below the layer; then Inner
//! Shadow, Inner Glow, Colour Overlay, Gradient Overlay, Bevel and Emboss and Stroke above it.
//! Within one kind, the list order applies. Blur radii are CSS-style: the Gaussian standard
//! deviation is half the radius, so `blur: 8.0` matches `box-shadow: ... 8px`. Shadow offsets
//! are rounded to whole pixels.

use image::RgbaImage;

use crate::filters::blur_interleaved;

/// Straight (non-premultiplied) RGBA colour, each channel `0.0..=1.0`.
pub type Color = [f32; 4];

/// Largest radius, spread or width used by the CPU reference, in pixels.
pub const MAX_STYLE_EXTENT: f32 = 64.0;

/// Where a [`StyleEffect::Stroke`] sits relative to the layer edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrokePosition {
    #[default]
    Outside,
    Inside,
    Center,
}

/// One Layer Style.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StyleEffect {
    DropShadow { dx: f32, dy: f32, blur: f32, color: Color },
    InnerShadow { dx: f32, dy: f32, blur: f32, color: Color },
    OuterGlow { blur: f32, spread: f32, color: Color },
    InnerGlow { blur: f32, color: Color },
    ColorOverlay { color: Color },
    /// Linear gradient across the layer bounds. `angle_deg` is measured from the x axis, with y
    /// pointing down, so 0 runs left to right and 90 runs top to bottom.
    GradientOverlay { from: Color, to: Color, angle_deg: f32 },
    Stroke { width: f32, color: Color, position: StrokePosition },
    /// Normal-based lighting. `angle_deg` is the direction toward the light (same convention as
    /// the gradient), `size` the softness in pixels and `depth` the strength.
    Bevel { depth: f32, size: f32, angle_deg: f32, highlight: Color, shadow: Color },
}

fn ext(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, MAX_STYLE_EXTENT)
    } else {
        0.0
    }
}

fn off(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-MAX_STYLE_EXTENT, MAX_STYLE_EXTENT)
    } else {
        0.0
    }
}

fn sigma(blur: f32) -> f32 {
    ext(blur) / 2.0
}

/// Pixels the canvas grows by on every side for effects that draw outside the layer.
pub fn style_padding(styles: &[StyleEffect]) -> u32 {
    let mut p = 0.0f32;
    for s in styles {
        let need = match *s {
            StyleEffect::DropShadow { dx, dy, blur, .. } => off(dx).abs().max(off(dy).abs()) + sigma(blur) * 3.0,
            StyleEffect::OuterGlow { blur, spread, .. } => ext(spread) + sigma(blur) * 3.0,
            StyleEffect::Stroke { width, position, .. } => match position {
                StrokePosition::Outside => ext(width),
                StrokePosition::Center => ext(width) / 2.0,
                StrokePosition::Inside => 0.0,
            },
            _ => 0.0,
        };
        p = p.max(need);
    }
    p.ceil() as u32
}

/// Margin the working canvas needs so inner effects see a transparent world beyond the layer.
fn inner_margin(styles: &[StyleEffect]) -> u32 {
    let mut p = 0.0f32;
    for s in styles {
        let need = match *s {
            StyleEffect::InnerShadow { dx, dy, blur, .. } => off(dx).abs().max(off(dy).abs()) + sigma(blur) * 3.0,
            StyleEffect::InnerGlow { blur, .. } => sigma(blur) * 3.0,
            StyleEffect::Bevel { size, .. } => sigma(size) * 3.0 + 1.0,
            StyleEffect::Stroke { width, position, .. } if position != StrokePosition::Outside => ext(width),
            _ => 0.0,
        };
        p = p.max(need);
    }
    p.ceil() as u32
}

// ---------------------------------------------------------------------------------------------
// Plane helpers
// ---------------------------------------------------------------------------------------------

struct Plane {
    w: usize,
    h: usize,
    d: Vec<f32>,
}

impl Plane {
    fn zeros(w: usize, h: usize) -> Self {
        Self { w, h, d: vec![0.0; w * h] }
    }

    fn get(&self, x: i64, y: i64) -> f32 {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
            0.0
        } else {
            self.d[y as usize * self.w + x as usize]
        }
    }

    fn blur(&self, sigma: f32) -> Self {
        Self { w: self.w, h: self.h, d: blur_interleaved(&self.d, self.w, self.h, 1, sigma) }
    }

    /// Moves content by whole pixels. Pixels shifted in are 0.
    fn shifted(&self, dx: f32, dy: f32) -> Self {
        let (dx, dy) = (off(dx).round() as i64, off(dy).round() as i64);
        let mut out = Self::zeros(self.w, self.h);
        for y in 0..self.h {
            for x in 0..self.w {
                out.d[y * self.w + x] = self.get(x as i64 - dx, y as i64 - dy);
            }
        }
        out
    }

    fn map(&self, f: impl Fn(f32) -> f32) -> Self {
        Self { w: self.w, h: self.h, d: self.d.iter().map(|v| f(*v)).collect() }
    }

    /// Grows (`max`) or shrinks (`min`) the shape by a disk of `radius`. Outside the canvas
    /// counts as 0.
    fn morph(&self, radius: f32, grow: bool) -> Self {
        let r = ext(radius);
        if r < 0.5 {
            return Self { w: self.w, h: self.h, d: self.d.clone() };
        }
        let ri = r.floor() as i64;
        let mut offsets = Vec::new();
        for oy in -ri..=ri {
            for ox in -ri..=ri {
                if ((ox * ox + oy * oy) as f32) <= r * r {
                    offsets.push((ox, oy));
                }
            }
        }
        let mut out = Self::zeros(self.w, self.h);
        for y in 0..self.h as i64 {
            for x in 0..self.w as i64 {
                let mut v = if grow { 0.0f32 } else { 1.0f32 };
                for (ox, oy) in &offsets {
                    let s = self.get(x + ox, y + oy);
                    v = if grow { v.max(s) } else { v.min(s) };
                }
                out.d[y as usize * self.w + x as usize] = v;
            }
        }
        out
    }
}

/// Premultiplied canvas with source-over.
struct Canvas {
    w: usize,
    px: Vec<[f32; 4]>,
}

impl Canvas {
    fn over(&mut self, i: usize, color: Color, coverage: f32) {
        let a = (color[3] * coverage).clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let d = &mut self.px[i];
        let k = 1.0 - a;
        *d = [color[0] * a + d[0] * k, color[1] * a + d[1] * k, color[2] * a + d[2] * k, a + d[3] * k];
    }

    fn paint(&mut self, mask: &Plane, color: Color) {
        for (i, &m) in mask.d.iter().enumerate().take(self.px.len()) {
            self.over(i, color, m);
        }
    }
}

fn lerp(a: Color, b: Color, t: f32) -> Color {
    [0, 1, 2, 3].map(|k| a[k] + (b[k] - a[k]) * t)
}

// ---------------------------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------------------------

/// Draws `styles` on `src`. The result is `style_padding` larger on every side (see the module
/// docs), with the source at offset `(padding, padding)`. The source is not modified.
pub fn apply_styles(src: &RgbaImage, styles: &[StyleEffect]) -> RgbaImage {
    let pad = style_padding(styles) as usize;
    let margin = inner_margin(styles) as usize;
    let work = pad + margin;
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let (w, h) = (sw + 2 * work, sh + 2 * work);
    if sw == 0 || sh == 0 {
        return RgbaImage::new((sw + 2 * pad) as u32, (sh + 2 * pad) as u32);
    }

    // Layer content (premultiplied) and its alpha plane.
    let mut layer = Canvas { w, px: vec![[0.0; 4]; w * h] };
    let mut alpha = Plane::zeros(w, h);
    for (x, y, p) in src.enumerate_pixels() {
        let i = (y as usize + work) * w + x as usize + work;
        let a = f32::from(p[3]) / 255.0;
        layer.px[i] = [f32::from(p[0]) / 255.0 * a, f32::from(p[1]) / 255.0 * a, f32::from(p[2]) / 255.0 * a, a];
        alpha.d[i] = a;
    }

    let mut canvas = Canvas { w, px: vec![[0.0; 4]; w * h] };

    // Beneath the layer.
    for s in styles {
        match *s {
            StyleEffect::DropShadow { dx, dy, blur, color } => {
                let m = alpha.shifted(dx, dy).blur(sigma(blur));
                canvas.paint(&m, color);
            }
            StyleEffect::OuterGlow { blur, spread, color } => {
                let m = alpha.morph(spread, true).blur(sigma(blur));
                canvas.paint(&m, color);
            }
            _ => {}
        }
    }
    // The layer itself.
    for (i, l) in layer.px.iter().enumerate() {
        let d = &mut canvas.px[i];
        let k = 1.0 - l[3];
        *d = [l[0] + d[0] * k, l[1] + d[1] * k, l[2] + d[2] * k, l[3] + d[3] * k];
    }

    let bbox = alpha_bounds(&alpha);
    let inside = |m: Plane| -> Plane {
        Plane { w: m.w, h: m.h, d: m.d.iter().zip(&alpha.d).map(|(v, a)| (v * a).clamp(0.0, 1.0)).collect() }
    };
    let one_minus = |p: &Plane| p.map(|v| 1.0 - v);

    // Above the layer, in the fixed order.
    for kind in 0..6 {
        for s in styles {
            match (kind, *s) {
                (0, StyleEffect::InnerShadow { dx, dy, blur, color }) => {
                    let m = inside(one_minus(&alpha.shifted(dx, dy)).blur(sigma(blur)));
                    canvas.paint(&m, color);
                }
                (1, StyleEffect::InnerGlow { blur, color }) => {
                    let m = inside(one_minus(&alpha).blur(sigma(blur)));
                    canvas.paint(&m, color);
                }
                (2, StyleEffect::ColorOverlay { color }) => canvas.paint(&alpha, color),
                (3, StyleEffect::GradientOverlay { from, to, angle_deg }) => {
                    let (s_, c_) = angle_deg.to_radians().sin_cos();
                    let (bx0, by0, bx1, by1) = bbox;
                    let (cx, cy) = ((bx0 + bx1) / 2.0, (by0 + by1) / 2.0);
                    let len = ((bx1 - bx0) * c_.abs() + (by1 - by0) * s_.abs()).max(1.0);
                    for y in 0..h {
                        for x in 0..w {
                            let i = y * w + x;
                            let t = (((x as f32 + 0.5 - cx) * c_ + (y as f32 + 0.5 - cy) * s_) / len + 0.5).clamp(0.0, 1.0);
                            canvas.over(i, lerp(from, to, t), alpha.d[i]);
                        }
                    }
                }
                (4, StyleEffect::Bevel { depth, size, angle_deg, highlight, shadow }) => {
                    let sg = sigma(size).max(0.5);
                    let height = alpha.blur(sg);
                    let (ls, lc) = angle_deg.to_radians().sin_cos();
                    let k = ext(depth.abs().min(MAX_STYLE_EXTENT)) * depth.signum() * sg * 2.0;
                    for y in 0..h as i64 {
                        for x in 0..w as i64 {
                            let i = y as usize * w + x as usize;
                            if alpha.d[i] <= 0.0 {
                                continue;
                            }
                            let gx = (height.get(x + 1, y) - height.get(x - 1, y)) / 2.0;
                            let gy = (height.get(x, y + 1) - height.get(x, y - 1)) / 2.0;
                            let lit = -(gx * lc + gy * ls) * k;
                            if lit > 0.0 {
                                canvas.over(i, highlight, lit.min(1.0) * alpha.d[i]);
                            } else if lit < 0.0 {
                                canvas.over(i, shadow, (-lit).min(1.0) * alpha.d[i]);
                            }
                        }
                    }
                }
                (5, StyleEffect::Stroke { width, color, position }) => {
                    let wd = ext(width);
                    let sub = |a: &Plane, b: &Plane| Plane {
                        w: a.w,
                        h: a.h,
                        d: a.d.iter().zip(&b.d).map(|(x, y)| (x - y).clamp(0.0, 1.0)).collect(),
                    };
                    let m = match position {
                        StrokePosition::Outside => sub(&alpha.morph(wd, true), &alpha),
                        StrokePosition::Inside => sub(&alpha, &alpha.morph(wd, false)),
                        StrokePosition::Center => sub(&alpha.morph(wd / 2.0, true), &alpha.morph(wd / 2.0, false)),
                    };
                    canvas.paint(&m, color);
                }
                _ => {}
            }
        }
    }

    // Crop the margin and convert to straight RGBA8.
    let (ow, oh) = (sw + 2 * pad, sh + 2 * pad);
    let mut out = RgbaImage::new(ow as u32, oh as u32);
    for (x, y, p) in out.enumerate_pixels_mut() {
        let c = canvas.px[(y as usize + margin) * canvas.w + x as usize + margin];
        let a = c[3].clamp(0.0, 1.0);
        let k = if a > 0.0 { 1.0 / a } else { 0.0 };
        let q = |v: f32| (v * k).clamp(0.0, 1.0).mul_add(255.0, 0.5) as u8;
        p.0 = [q(c[0]), q(c[1]), q(c[2]), a.mul_add(255.0, 0.5) as u8];
    }
    out
}

/// Bounding box (x0, y0, x1, y1) of pixels with alpha, or the whole plane when empty.
fn alpha_bounds(a: &Plane) -> (f32, f32, f32, f32) {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
    for y in 0..a.h {
        for x in 0..a.w {
            if a.d[y * a.w + x] > 0.0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x0 == usize::MAX {
        (0.0, 0.0, a.w as f32, a.h as f32)
    } else {
        (x0 as f32, y0 as f32, x1 as f32, y1 as f32)
    }
}

// ---------------------------------------------------------------------------------------------
// CSS
// ---------------------------------------------------------------------------------------------

/// CSS equivalents of a style stack: `box-shadow` entries (first is on top, as in CSS) and
/// `background-image` entries for overlays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StyleCss {
    pub box_shadow: Vec<String>,
    pub background_image: Vec<String>,
}

impl StyleCss {
    /// CSS declarations, one per line, omitting empty properties.
    pub fn declarations(&self) -> String {
        let mut lines = Vec::new();
        if !self.box_shadow.is_empty() {
            lines.push(format!("box-shadow: {};", self.box_shadow.join(", ")));
        }
        if !self.background_image.is_empty() {
            lines.push(format!("background-image: {};", self.background_image.join(", ")));
        }
        lines.join("\n")
    }
}

fn num(v: f32) -> String {
    let v = if v.is_finite() { v } else { 0.0 };
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".into()
    } else {
        s.to_owned()
    }
}

fn px(v: f32) -> String {
    let n = num(v);
    if n == "0" {
        n
    } else {
        format!("{n}px")
    }
}

/// `rgba(r, g, b, a)` for a straight colour.
pub fn css_color(c: Color) -> String {
    let q = |v: f32| (if v.is_finite() { v } else { 0.0 }).clamp(0.0, 1.0).mul_add(255.0, 0.5) as u8;
    format!("rgba({}, {}, {}, {})", q(c[0]), q(c[1]), q(c[2]), num(c[3].clamp(0.0, 1.0)))
}

/// CSS for the shadow and overlay parameters of `styles` (Req 28.4). Drop Shadow, Outer Glow
/// and an outside Stroke become outer `box-shadow` entries; Inner Shadow, Inner Glow, an inside
/// Stroke and Bevel become `inset` entries; overlays become `linear-gradient` backgrounds, the
/// last overlay on top.
pub fn style_css(styles: &[StyleEffect]) -> StyleCss {
    let mut css = StyleCss::default();
    for s in styles {
        match *s {
            StyleEffect::DropShadow { dx, dy, blur, color } => {
                css.box_shadow.push(format!("{} {} {} {}", px(dx), px(dy), px(ext(blur)), css_color(color)));
            }
            StyleEffect::InnerShadow { dx, dy, blur, color } => {
                css.box_shadow.push(format!("inset {} {} {} {}", px(dx), px(dy), px(ext(blur)), css_color(color)));
            }
            StyleEffect::OuterGlow { blur, spread, color } => {
                css.box_shadow.push(format!("0 0 {} {} {}", px(ext(blur)), px(ext(spread)), css_color(color)));
            }
            StyleEffect::InnerGlow { blur, color } => {
                css.box_shadow.push(format!("inset 0 0 {} {}", px(ext(blur)), css_color(color)));
            }
            StyleEffect::ColorOverlay { color } => {
                let c = css_color(color);
                css.background_image.insert(0, format!("linear-gradient({c}, {c})"));
            }
            StyleEffect::GradientOverlay { from, to, angle_deg } => {
                // CSS angles start at "up" and turn clockwise; ours start at "right".
                let a = (angle_deg + 90.0).rem_euclid(360.0);
                css.background_image.insert(0, format!("linear-gradient({}deg, {}, {})", num(a), css_color(from), css_color(to)));
            }
            StyleEffect::Stroke { width, color, position } => {
                let w = ext(width);
                let c = css_color(color);
                match position {
                    StrokePosition::Outside => css.box_shadow.push(format!("0 0 0 {} {c}", px(w))),
                    StrokePosition::Inside => css.box_shadow.push(format!("inset 0 0 0 {} {c}", px(w))),
                    StrokePosition::Center => {
                        css.box_shadow.push(format!("0 0 0 {} {c}", px(w / 2.0)));
                        css.box_shadow.push(format!("inset 0 0 0 {} {c}", px(w / 2.0)));
                    }
                }
            }
            StyleEffect::Bevel { depth, size, angle_deg, highlight, shadow } => {
                let d = ext(size) / 2.0 * depth.clamp(0.0, 10.0).max(0.0);
                let (s, c) = angle_deg.to_radians().sin_cos();
                // The highlight sits on the edge facing the light, so its inset offset points away from it.
                let (hx, hy) = (-c * d, -s * d);
                css.box_shadow.push(format!("inset {} {} {} {}", px(hx), px(hy), px(ext(size)), css_color(highlight)));
                css.box_shadow.push(format!("inset {} {} {} {}", px(-hx), px(-hy), px(ext(size)), css_color(shadow)));
            }
        }
    }
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Color = [1.0, 0.0, 0.0, 1.0];
    const BLACK: Color = [0.0, 0.0, 0.0, 1.0];

    fn square() -> RgbaImage {
        let mut img = RgbaImage::new(16, 16);
        for y in 4..12 {
            for x in 4..12 {
                img.put_pixel(x, y, image::Rgba([0, 0, 255, 255]));
            }
        }
        img
    }

    fn px_at(img: &RgbaImage, pad: u32, x: u32, y: u32) -> [u8; 4] {
        img.get_pixel(x + pad, y + pad).0
    }

    #[test]
    fn no_styles_returns_the_source_and_the_source_is_not_modified() {
        let src = square();
        let keep = src.clone();
        assert_eq!(apply_styles(&src, &[]), keep);
        let _ = apply_styles(&src, &[StyleEffect::ColorOverlay { color: RED }]);
        assert_eq!(src, keep);
    }

    #[test]
    fn drop_shadow_falls_offset_and_grows_the_canvas() {
        let s = [StyleEffect::DropShadow { dx: 3.0, dy: 3.0, blur: 0.0, color: BLACK }];
        let pad = style_padding(&s);
        assert_eq!(pad, 3);
        let out = apply_styles(&square(), &s);
        assert_eq!(out.dimensions(), (22, 22));
        assert_eq!(px_at(&out, pad, 13, 13), [0, 0, 0, 255], "shadow below-right of the square");
        assert_eq!(px_at(&out, pad, 5, 5), [0, 0, 255, 255], "layer stays on top");
        assert_eq!(px_at(&out, pad, 2, 2)[3], 0, "nothing above-left");
    }

    #[test]
    fn blurred_shadow_is_soft() {
        let s = [StyleEffect::DropShadow { dx: 0.0, dy: 0.0, blur: 6.0, color: BLACK }];
        let pad = style_padding(&s);
        let out = apply_styles(&square(), &s);
        let a = px_at(&out, pad, 12, 8)[3];
        assert!(a > 0 && a < 255, "edge alpha {a}");
        assert!(px_at(&out, pad, 13, 8)[3] < a);
    }

    #[test]
    fn overlay_recolours_only_inside_the_shape() {
        let out = apply_styles(&square(), &[StyleEffect::ColorOverlay { color: RED }]);
        assert_eq!(px_at(&out, 0, 6, 6), [255, 0, 0, 255]);
        assert_eq!(px_at(&out, 0, 1, 1)[3], 0);
        let half = apply_styles(&square(), &[StyleEffect::ColorOverlay { color: [1.0, 0.0, 0.0, 0.5] }]);
        let p = px_at(&half, 0, 6, 6);
        assert!(p[0] > 100 && p[2] > 100 && p[3] == 255, "{p:?}");
    }

    #[test]
    fn gradient_overlay_runs_from_start_to_end_colour() {
        let g = StyleEffect::GradientOverlay { from: RED, to: [0.0, 1.0, 0.0, 1.0], angle_deg: 0.0 };
        let out = apply_styles(&square(), &[g]);
        let (l, r) = (px_at(&out, 0, 4, 8), px_at(&out, 0, 11, 8));
        assert!(l[0] > 200 && l[1] < 60, "{l:?}");
        assert!(r[1] > 200 && r[0] < 60, "{r:?}");
    }

    #[test]
    fn stroke_positions() {
        let outside = [StyleEffect::Stroke { width: 2.0, color: RED, position: StrokePosition::Outside }];
        let pad = style_padding(&outside);
        let o = apply_styles(&square(), &outside);
        assert_eq!(px_at(&o, pad, 3, 8), [255, 0, 0, 255]);
        assert_eq!(px_at(&o, pad, 5, 8), [0, 0, 255, 255]);
        let inside = apply_styles(&square(), &[StyleEffect::Stroke { width: 2.0, color: RED, position: StrokePosition::Inside }]);
        assert_eq!(px_at(&inside, 0, 4, 8), [255, 0, 0, 255]);
        assert_eq!(px_at(&inside, 0, 3, 8)[3], 0);
        assert_eq!(px_at(&inside, 0, 7, 8), [0, 0, 255, 255]);
    }

    #[test]
    fn glow_and_inner_effects_tint_near_the_edge() {
        let glow = [StyleEffect::OuterGlow { blur: 4.0, spread: 2.0, color: RED }];
        let pad = style_padding(&glow);
        let g = apply_styles(&square(), &glow);
        assert!(px_at(&g, pad, 3, 8)[3] > 120 && px_at(&g, pad, 3, 8)[0] > 200);
        let ig = apply_styles(&square(), &[StyleEffect::InnerGlow { blur: 6.0, color: RED }]);
        let (edge, centre) = (px_at(&ig, 0, 4, 8), px_at(&ig, 0, 7, 8));
        assert!(edge[0] > centre[0], "{edge:?} {centre:?}");
        let is = apply_styles(&square(), &[StyleEffect::InnerShadow { dx: 2.0, dy: 0.0, blur: 0.0, color: BLACK }]);
        assert_eq!(px_at(&is, 0, 4, 8), [0, 0, 0, 255], "shadow on the left inner edge");
        assert_eq!(px_at(&is, 0, 8, 8), [0, 0, 255, 255]);
    }

    #[test]
    fn bevel_lights_the_edge_facing_the_light() {
        let b = StyleEffect::Bevel { depth: 1.0, size: 4.0, angle_deg: 180.0, highlight: [1.0; 4], shadow: BLACK };
        let out = apply_styles(&square(), &[b]);
        let (left, right, mid) = (px_at(&out, 0, 4, 8), px_at(&out, 0, 11, 8), px_at(&out, 0, 8, 8));
        assert!(left[0] > 100, "left edge faces the light: {left:?}");
        assert!(right[2] < 200 && right[0] < 100, "right edge is in shadow: {right:?}");
        assert!(mid[2] > 180 && mid[0] < 60, "{mid:?}");
    }

    #[test]
    fn css_matches_parameters() {
        let css = style_css(&[
            StyleEffect::DropShadow { dx: 4.0, dy: 6.0, blur: 8.0, color: [0.0, 0.0, 0.0, 0.5] },
            StyleEffect::InnerShadow { dx: 1.0, dy: 2.0, blur: 3.0, color: BLACK },
            StyleEffect::OuterGlow { blur: 5.0, spread: 2.0, color: RED },
            StyleEffect::ColorOverlay { color: RED },
            StyleEffect::GradientOverlay { from: RED, to: BLACK, angle_deg: 0.0 },
        ]);
        assert_eq!(css.box_shadow[0], "4px 6px 8px rgba(0, 0, 0, 0.5)");
        assert_eq!(css.box_shadow[1], "inset 1px 2px 3px rgba(0, 0, 0, 1)");
        assert_eq!(css.box_shadow[2], "0 0 5px 2px rgba(255, 0, 0, 1)");
        assert_eq!(css.background_image[0], "linear-gradient(90deg, rgba(255, 0, 0, 1), rgba(0, 0, 0, 1))");
        assert_eq!(css.background_image[1], "linear-gradient(rgba(255, 0, 0, 1), rgba(255, 0, 0, 1))");
        let text = css.declarations();
        assert!(text.starts_with("box-shadow: 4px 6px 8px") && text.contains("\nbackground-image: "));
        assert_eq!(style_css(&[]).declarations(), "");
    }

    #[test]
    fn non_finite_parameters_are_harmless() {
        let s = [StyleEffect::DropShadow { dx: f32::NAN, dy: f32::INFINITY, blur: f32::NAN, color: BLACK }];
        let _ = apply_styles(&square(), &s);
        assert!(style_padding(&s) <= MAX_STYLE_EXTENT as u32 * 2);
        assert!(!style_css(&s).declarations().contains("NaN"));
    }
}
