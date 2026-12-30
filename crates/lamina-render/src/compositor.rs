//! Layer compositor (Req 23).
//!
//! The CPU reference in this module is a set of pure functions following the W3C Compositing
//! and Blending Level 1 formulas. It runs headless and is the reference the GPU path is tested
//! against. The GPU path ([`gpu_blend`], used by the scene builder) pushes Vello layers.
//!
//! # GPU coverage
//!
//! Vello's `peniko::Mix` implements 16 of the W3C modes natively, so 14 of the 15 Lamina modes
//! map exactly on the GPU. **Linear Burn** is not in `Mix`; on the GPU it is approximated with
//! `Multiply` ([`GpuFidelity::Approximate`]). The CPU reference is exact for all 15 modes and
//! must be used for exports and golden tests.
//!
//! # Compositing model
//!
//! Colours are straight (non-premultiplied) `[r, g, b, a]` in `0.0..=1.0`. Layer opacity and
//! fill opacity are separate inputs; for content without effects the source alpha is scaled by
//! their product. A group with Normal blend, full opacity, full fill opacity and no mask is
//! flattened into its parent (pass-through). Any other group is drawn to an offscreen buffer
//! first and composited as one unit.

use lamina_scene::BlendMode;
use peniko::{Compose, Mix};

/// Straight-alpha RGBA pixel.
pub type Px = [f32; 4];

/// Fully transparent pixel.
pub const TRANSPARENT: Px = [0.0; 4];

/// The 15 modes required by Req 23.1, in UI order.
pub const SUPPORTED_MODES: [BlendMode; 15] = [
    BlendMode::Normal,
    BlendMode::Multiply,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::SoftLight,
    BlendMode::HardLight,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::LinearBurn,
    BlendMode::Difference,
    BlendMode::Exclusion,
    BlendMode::Hue,
    BlendMode::Saturation,
    BlendMode::Color,
    BlendMode::Luminosity,
];

// ---------------------------------------------------------------------------------------------
// Blend functions
// ---------------------------------------------------------------------------------------------

fn separable(mode: BlendMode, cb: f32, cs: f32) -> f32 {
    match mode {
        BlendMode::Multiply => cb * cs,
        BlendMode::Screen => cb + cs - cb * cs,
        BlendMode::Overlay => separable(BlendMode::HardLight, cs, cb),
        BlendMode::Darken => cb.min(cs),
        BlendMode::Lighten => cb.max(cs),
        BlendMode::ColorDodge => {
            if cb == 0.0 {
                0.0
            } else if cs >= 1.0 {
                1.0
            } else {
                (cb / (1.0 - cs)).min(1.0)
            }
        }
        BlendMode::ColorBurn => {
            if cb >= 1.0 {
                1.0
            } else if cs <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - cb) / cs).min(1.0)
            }
        }
        BlendMode::HardLight => {
            if cs <= 0.5 {
                cb * 2.0 * cs
            } else {
                let s2 = 2.0 * cs - 1.0;
                cb + s2 - cb * s2
            }
        }
        BlendMode::SoftLight => {
            if cs <= 0.5 {
                cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
            } else {
                let d = if cb <= 0.25 { ((16.0 * cb - 12.0) * cb + 4.0) * cb } else { cb.sqrt() };
                cb + (2.0 * cs - 1.0) * (d - cb)
            }
        }
        BlendMode::Difference => (cb - cs).abs(),
        BlendMode::Exclusion => cb + cs - 2.0 * cb * cs,
        BlendMode::LinearBurn => (cb + cs - 1.0).max(0.0),
        // Normal and the non-separable modes never reach here.
        _ => cs,
    }
}

type Rgb = [f32; 3];

fn lum(c: Rgb) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn clip_color(c: Rgb) -> Rgb {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut out = c;
    if n < 0.0 {
        for v in &mut out {
            *v = l + (*v - l) * l / (l - n);
        }
    }
    if x > 1.0 {
        for v in &mut out {
            *v = l + (*v - l) * (1.0 - l) / (x - l);
        }
    }
    out
}

fn set_lum(c: Rgb, l: f32) -> Rgb {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn sat(c: Rgb) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: Rgb, s: f32) -> Rgb {
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let [imin, imid, imax] = idx;
    let mut out = [0.0; 3];
    if c[imax] > c[imin] {
        out[imid] = (c[imid] - c[imin]) * s / (c[imax] - c[imin]);
        out[imax] = s;
    }
    out
}

/// The blend function `B(cb, cs)` of the W3C spec for one mode, on straight RGB.
pub fn blend_rgb(mode: BlendMode, cb: Rgb, cs: Rgb) -> Rgb {
    match mode {
        BlendMode::Normal => cs,
        BlendMode::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        BlendMode::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        BlendMode::Color => set_lum(cs, lum(cb)),
        BlendMode::Luminosity => set_lum(cb, lum(cs)),
        m => [separable(m, cb[0], cs[0]), separable(m, cb[1], cs[1]), separable(m, cb[2], cs[2])],
    }
}

/// Composites `src` over `backdrop` with `mode` (straight alpha in and out). The source alpha
/// must already include layer opacity, fill opacity and mask coverage.
pub fn composite_pixel(mode: BlendMode, backdrop: Px, src: Px) -> Px {
    let (ab, asrc) = (backdrop[3], src[3]);
    let ar = asrc + ab * (1.0 - asrc);
    if ar <= 0.0 {
        return TRANSPARENT;
    }
    let cb = [backdrop[0], backdrop[1], backdrop[2]];
    let cs = [src[0], src[1], src[2]];
    let b = blend_rgb(mode, cb, cs);
    let mut out = [0.0, 0.0, 0.0, ar];
    for i in 0..3 {
        // Cs' = (1 - ab) * Cs + ab * B(Cb, Cs); premultiplied result, then un-premultiplied.
        let cs_mix = (1.0 - ab) * cs[i] + ab * b[i];
        let co = asrc * cs_mix + (1.0 - asrc) * ab * cb[i];
        out[i] = (co / ar).clamp(0.0, 1.0);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Buffers and the layer tree
// ---------------------------------------------------------------------------------------------

/// A straight-alpha RGBA f32 image.
#[derive(Clone, Debug, PartialEq)]
pub struct Buffer {
    pub width: usize,
    pub height: usize,
    pub px: Vec<Px>,
}

impl Buffer {
    pub fn transparent(width: usize, height: usize) -> Self {
        Self { width, height, px: vec![TRANSPARENT; width * height] }
    }

    pub fn filled(width: usize, height: usize, c: Px) -> Self {
        Self { width, height, px: vec![c; width * height] }
    }
}

/// What a layer draws.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Pixels(Buffer),
    Group(Vec<Layer>),
}

/// One layer or group with its compositing properties.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub content: Content,
    pub opacity: f32,
    pub fill_opacity: f32,
    pub blend: BlendMode,
    /// Per-pixel coverage `0.0..=1.0` (row-major). Missing entries count as 0.
    pub mask: Option<Vec<f32>>,
}

impl Layer {
    pub fn new(content: Content) -> Self {
        Self { content, opacity: 1.0, fill_opacity: 1.0, blend: BlendMode::Normal, mask: None }
    }

    /// True when the layer composites exactly like a plain source-over of its content.
    pub fn is_default(&self) -> bool {
        self.blend == BlendMode::Normal && self.opacity == 1.0 && self.fill_opacity == 1.0 && self.mask.is_none()
    }
}

fn unit(v: f32) -> f32 {
    if v.is_nan() {
        1.0
    } else {
        v.clamp(0.0, 1.0)
    }
}

/// Source alpha scale of a layer: opacity times fill opacity, each clamped to `0..=1`.
pub fn layer_alpha(opacity: f32, fill_opacity: f32) -> f32 {
    unit(opacity) * unit(fill_opacity)
}

fn blend_buffer(dst: &mut Buffer, src: &Buffer, l: &Layer) {
    let k = layer_alpha(l.opacity, l.fill_opacity);
    let n = dst.px.len().min(src.px.len());
    for i in 0..n {
        let mut s = src.px[i];
        let cov = l.mask.as_ref().map_or(1.0, |m| unit(m.get(i).copied().unwrap_or(0.0)));
        s[3] *= k * cov;
        dst.px[i] = composite_pixel(l.blend, dst.px[i], s);
    }
}

fn draw_into(dst: &mut Buffer, layers: &[Layer]) {
    for l in layers {
        match &l.content {
            Content::Group(children) if l.is_default() => draw_into(dst, children),
            Content::Group(children) => {
                let mut off = Buffer::transparent(dst.width, dst.height);
                draw_into(&mut off, children);
                blend_buffer(dst, &off, l);
            }
            Content::Pixels(buf) => blend_buffer(dst, buf, l),
        }
    }
}

/// Composites `layers` (bottom to top) onto a transparent `width` x `height` canvas.
pub fn composite_layers(layers: &[Layer], width: usize, height: usize) -> Buffer {
    let mut out = Buffer::transparent(width, height);
    draw_into(&mut out, layers);
    out
}

// ---------------------------------------------------------------------------------------------
// GPU mapping
// ---------------------------------------------------------------------------------------------

/// How closely the GPU path reproduces the CPU reference for a mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuFidelity {
    Exact,
    /// Vello has no equivalent; the nearest mode is used.
    Approximate,
}

/// Vello mix for a blend mode, and whether it matches the reference formula.
pub fn gpu_blend(mode: BlendMode) -> (Mix, GpuFidelity) {
    let mix = match mode {
        BlendMode::Normal => Mix::Normal,
        BlendMode::Multiply => Mix::Multiply,
        BlendMode::Screen => Mix::Screen,
        BlendMode::Overlay => Mix::Overlay,
        BlendMode::Darken => Mix::Darken,
        BlendMode::Lighten => Mix::Lighten,
        BlendMode::ColorDodge => Mix::ColorDodge,
        BlendMode::ColorBurn => Mix::ColorBurn,
        BlendMode::HardLight => Mix::HardLight,
        BlendMode::SoftLight => Mix::SoftLight,
        BlendMode::Difference => Mix::Difference,
        BlendMode::Exclusion => Mix::Exclusion,
        BlendMode::Hue => Mix::Hue,
        BlendMode::Saturation => Mix::Saturation,
        BlendMode::Color => Mix::Color,
        BlendMode::Luminosity => Mix::Luminosity,
        BlendMode::LinearBurn => return (Mix::Multiply, GpuFidelity::Approximate),
    };
    (mix, GpuFidelity::Exact)
}

/// The Vello blend (mix plus source-over) for a mode.
pub fn gpu_blend_mode(mode: BlendMode) -> peniko::BlendMode {
    peniko::BlendMode::new(gpu_blend(mode).0, Compose::SrcOver)
}

/// True when a node with these properties needs an offscreen layer on the GPU.
pub fn needs_layer(opacity: f32, fill_opacity: f32, blend: BlendMode) -> bool {
    blend != BlendMode::Normal || layer_alpha(opacity, fill_opacity) < 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [BlendMode; 16] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
    ];

    fn close(a: Px, b: Px) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn normal_returns_the_source() {
        let src = [0.2, 0.5, 0.9, 1.0];
        assert!(close(composite_pixel(BlendMode::Normal, [0.7, 0.1, 0.3, 1.0], src), src));
        let tr = [0.2, 0.5, 0.9, 0.4];
        assert!(close(composite_pixel(BlendMode::Normal, TRANSPARENT, tr), tr));
    }

    #[test]
    fn every_mode_over_transparent_backdrop_returns_the_source() {
        let src = [0.3, 0.6, 0.1, 0.8];
        for m in ALL.iter().chain(&SUPPORTED_MODES) {
            assert!(close(composite_pixel(*m, TRANSPARENT, src), src), "{m:?}");
        }
    }

    #[test]
    fn multiply_with_white_backdrop_returns_the_source() {
        let src = [0.25, 0.5, 0.75, 1.0];
        assert!(close(composite_pixel(BlendMode::Multiply, [1.0; 4], src), src));
    }

    #[test]
    fn known_formulas() {
        let b = [0.5, 0.5, 0.5, 1.0];
        let s = [0.5, 0.25, 1.0, 1.0];
        assert!(close(composite_pixel(BlendMode::Multiply, b, s), [0.25, 0.125, 0.5, 1.0]));
        assert!(close(composite_pixel(BlendMode::Screen, b, s), [0.75, 0.625, 1.0, 1.0]));
        assert!(close(composite_pixel(BlendMode::Difference, b, s), [0.0, 0.25, 0.5, 1.0]));
        assert!(close(composite_pixel(BlendMode::LinearBurn, b, s), [0.0, 0.0, 0.5, 1.0]));
        assert!(close(composite_pixel(BlendMode::Exclusion, b, s), [0.5, 0.5, 0.5, 1.0]));
    }

    #[test]
    fn non_separable_modes_keep_the_defining_channel() {
        let b = [0.8, 0.2, 0.4, 1.0];
        let s = [0.1, 0.9, 0.5, 1.0];
        let lum_of = |p: Px| lum([p[0], p[1], p[2]]);
        let c = composite_pixel(BlendMode::Color, b, s);
        assert!((lum_of(c) - lum_of(b)).abs() < 1e-4);
        let l = composite_pixel(BlendMode::Luminosity, b, s);
        assert!((lum_of(l) - lum_of(s)).abs() < 1e-4);
        for m in [BlendMode::Hue, BlendMode::Saturation] {
            let p = composite_pixel(m, b, s);
            assert!((lum_of(p) - lum_of(b)).abs() < 1e-4, "{m:?}");
        }
    }

    #[test]
    fn all_modes_stay_in_range() {
        let vals = [0.0, 0.25, 0.5, 1.0];
        for m in SUPPORTED_MODES {
            for &r in &vals {
                for &g in &vals {
                    let out = composite_pixel(m, [r, g, 0.5, 1.0], [g, 1.0, r, 0.7]);
                    assert!(out.iter().all(|v| (0.0..=1.0).contains(v)), "{m:?} {out:?}");
                }
            }
        }
    }

    #[test]
    fn opacity_and_fill_opacity_are_separate_inputs_that_multiply() {
        let px = Buffer::filled(1, 1, [1.0, 0.0, 0.0, 1.0]);
        let mut a = Layer::new(Content::Pixels(px.clone()));
        a.opacity = 0.5;
        let mut b = Layer::new(Content::Pixels(px.clone()));
        b.fill_opacity = 0.5;
        let mut c = Layer::new(Content::Pixels(px));
        c.opacity = 0.5;
        c.fill_opacity = 0.5;
        assert!((composite_layers(&[a], 1, 1).px[0][3] - 0.5).abs() < 1e-6);
        assert!((composite_layers(&[b], 1, 1).px[0][3] - 0.5).abs() < 1e-6);
        assert!((composite_layers(&[c], 1, 1).px[0][3] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn default_group_flattens_to_its_children() {
        let red = Layer::new(Content::Pixels(Buffer::filled(2, 1, [1.0, 0.0, 0.0, 0.5])));
        let mut blue = Layer::new(Content::Pixels(Buffer::filled(2, 1, [0.0, 0.0, 1.0, 0.5])));
        blue.blend = BlendMode::Multiply;
        let flat = composite_layers(&[red.clone(), blue.clone()], 2, 1);
        let grouped = composite_layers(&[Layer::new(Content::Group(vec![red, blue]))], 2, 1);
        assert_eq!(flat, grouped);
    }

    #[test]
    fn non_default_group_renders_offscreen_and_isolates_children() {
        // A Multiply child inside a half-opaque group must not see the page backdrop.
        let page = Layer::new(Content::Pixels(Buffer::filled(1, 1, [1.0, 1.0, 0.0, 1.0])));
        let mut child = Layer::new(Content::Pixels(Buffer::filled(1, 1, [0.0, 1.0, 1.0, 1.0])));
        child.blend = BlendMode::Multiply;
        let mut group = Layer::new(Content::Group(vec![child]));
        group.opacity = 0.5;
        let out = composite_layers(&[page, group], 1, 1).px[0];
        // Isolated: the child is plain cyan at 50% over yellow = (0.5, 1.0, 0.5).
        assert!(close(out, [0.5, 1.0, 0.5, 1.0]), "{out:?}");
    }

    #[test]
    fn mask_scales_coverage() {
        let mut l = Layer::new(Content::Pixels(Buffer::filled(2, 1, [1.0, 1.0, 1.0, 1.0])));
        l.mask = Some(vec![1.0, 0.0]);
        let out = composite_layers(&[l], 2, 1);
        assert_eq!(out.px[0][3], 1.0);
        assert_eq!(out.px[1][3], 0.0);
    }

    #[test]
    fn gpu_mapping_is_exact_except_linear_burn() {
        for m in SUPPORTED_MODES {
            let (_, f) = gpu_blend(m);
            assert_eq!(f == GpuFidelity::Approximate, m == BlendMode::LinearBurn, "{m:?}");
        }
        assert!(!needs_layer(1.0, 1.0, BlendMode::Normal));
        assert!(needs_layer(1.0, 0.5, BlendMode::Normal));
        assert!(needs_layer(1.0, 1.0, BlendMode::Screen));
    }
}
