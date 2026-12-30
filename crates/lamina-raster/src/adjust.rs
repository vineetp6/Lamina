//! CPU reference for Adjustment Layers (Req 27).
//!
//! Pixels are straight-alpha `[r, g, b, a]` in `0.0..=1.0`. Every adjustment changes colour
//! only; alpha is left alone. Identity parameters return the input untouched, and an optional
//! per-pixel mask (`0.0` hidden, `1.0` fully visible) restricts the effect: where the mask is
//! zero the output equals the input exactly, and in between the result is a linear mix.
//!
//! Colour maths runs on the values it is given, except Exposure, which treats them as sRGB
//! encoded and scales in linear light. The GPU path (see `lamina-render`) must match this.

use std::fmt;

use lamina_scene::{AdjustmentKind, ColorRange, GradientStop, Lut3d};

use crate::cube::sample_lut;

/// Straight-alpha RGBA pixel.
pub type Px = [f32; 4];

/// Entries in a compiled curve table.
const CURVE_LUT_SIZE: usize = 1024;

/// Why an adjustment could not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdjustError {
    /// Parameters failed validation.
    InvalidParams(String),
    /// The mask length differs from the pixel count.
    MaskSize { pixels: usize, mask: usize },
}

impl fmt::Display for AdjustError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AdjustError::InvalidParams(m) => write!(f, "invalid adjustment: {m}"),
            AdjustError::MaskSize { pixels, mask } => {
                write!(f, "mask has {mask} values for {pixels} pixels")
            }
        }
    }
}

impl std::error::Error for AdjustError {}

// ---------------------------------------------------------------------------------------------
// Curves
// ---------------------------------------------------------------------------------------------

/// Samples a monotone cubic (Fritsch-Carlson) spline through `pts` into a table over `0..=1`.
/// The curve never overshoots its control points, so it stays monotone when they are.
pub fn curve_lut(pts: &[(f32, f32)]) -> Vec<f32> {
    let n = pts.len();
    let mut lut = Vec::with_capacity(CURVE_LUT_SIZE);
    if n == 0 {
        return (0..CURVE_LUT_SIZE).map(|i| i as f32 / (CURVE_LUT_SIZE - 1) as f32).collect();
    }
    if n == 1 {
        return vec![pts[0].1; CURVE_LUT_SIZE];
    }
    let x: Vec<f64> = pts.iter().map(|p| f64::from(p.0)).collect();
    let y: Vec<f64> = pts.iter().map(|p| f64::from(p.1)).collect();
    let d: Vec<f64> = (0..n - 1).map(|i| (y[i + 1] - y[i]) / (x[i + 1] - x[i])).collect();
    let mut m = vec![0.0f64; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        m[i] = if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) / 2.0 };
    }
    for i in 0..n - 1 {
        if d[i] == 0.0 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / d[i];
            let b = m[i + 1] / d[i];
            let s = a * a + b * b;
            if s > 9.0 {
                let t = 3.0 / s.sqrt();
                m[i] = t * a * d[i];
                m[i + 1] = t * b * d[i];
            }
        }
    }
    let mut seg = 0usize;
    for k in 0..CURVE_LUT_SIZE {
        let xv = k as f64 / (CURVE_LUT_SIZE - 1) as f64;
        let v = if xv <= x[0] {
            y[0]
        } else if xv >= x[n - 1] {
            y[n - 1]
        } else {
            while seg + 2 < n && xv > x[seg + 1] {
                seg += 1;
            }
            let h = x[seg + 1] - x[seg];
            let t = (xv - x[seg]) / h;
            let (t2, t3) = (t * t, t * t * t);
            (2.0 * t3 - 3.0 * t2 + 1.0) * y[seg]
                + (t3 - 2.0 * t2 + t) * h * m[seg]
                + (-2.0 * t3 + 3.0 * t2) * y[seg + 1]
                + (t3 - t2) * h * m[seg + 1]
        };
        lut.push(v.clamp(0.0, 1.0) as f32);
    }
    lut
}

fn lut_eval(lut: &[f32], v: f32) -> f32 {
    let t = v.clamp(0.0, 1.0) * (lut.len() - 1) as f32;
    let i = (t.floor() as usize).min(lut.len() - 2);
    let f = t - i as f32;
    lut[i] * (1.0 - f) + lut[i + 1] * f
}

// ---------------------------------------------------------------------------------------------
// Colour helpers
// ---------------------------------------------------------------------------------------------

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// Hue in degrees (`0..360`), HSL saturation and lightness.
fn rgb_to_hsl(c: [f32; 3]) -> (f32, f32, f32) {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-9);
    (hue_of(c, max, d), s.clamp(0.0, 1.0), l)
}

fn hue_of(c: [f32; 3], max: f32, d: f32) -> f32 {
    let h = if max == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if max == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    h * 60.0
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r + m, g + m, b + m]
}

fn clamp3(c: [f32; 3]) -> [f32; 3] {
    [c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0)]
}

/// Relative shift of a channel value by `a` in `-1..=1`: positive moves toward 0, negative
/// toward 1.
fn rel(v: f32, a: f32) -> f32 {
    if a >= 0.0 {
        v * (1.0 - a)
    } else {
        v + (1.0 - v) * -a
    }
}

// ---------------------------------------------------------------------------------------------
// Per-pixel colour functions
// ---------------------------------------------------------------------------------------------

fn selective(ranges: &[lamina_scene::SelectiveRange], c: [f32; 3]) -> [f32; 3] {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let d = max - min;
    if d <= 0.0 {
        return c;
    }
    let hue = hue_of(c, max, d);
    let mut out = c;
    for r in ranges {
        let mut dist = (hue - r.range.hue()).abs();
        if dist > 180.0 {
            dist = 360.0 - dist;
        }
        let w = (1.0 - dist / 60.0).max(0.0) * d;
        if w <= 0.0 {
            continue;
        }
        out[0] = rel(rel(out[0], r.cyan * w), r.black * w);
        out[1] = rel(rel(out[1], r.magenta * w), r.black * w);
        out[2] = rel(rel(out[2], r.yellow * w), r.black * w);
    }
    clamp3(out)
}

fn black_and_white(weights: &[f32; 6], c: [f32; 3]) -> [f32; 3] {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let d = max - min;
    let w = if d <= 0.0 {
        0.0
    } else {
        let h = hue_of(c, max, d) / 60.0;
        let i = (h.floor() as usize) % 6;
        let f = h - h.floor();
        weights[i] * (1.0 - f) + weights[(i + 1) % 6] * f
    };
    let g = (min + d * w).clamp(0.0, 1.0);
    [g, g, g]
}

fn gradient_map(stops: &[GradientStop], c: [f32; 3]) -> [f32; 3] {
    let t = luma(c).clamp(0.0, 1.0);
    let first = &stops[0];
    let last = &stops[stops.len() - 1];
    if t <= first.pos {
        return [first.color[0], first.color[1], first.color[2]];
    }
    for w in stops.windows(2) {
        if t <= w[1].pos {
            let span = w[1].pos - w[0].pos;
            let f = if span <= 0.0 { 1.0 } else { (t - w[0].pos) / span };
            let mix = |i: usize| w[0].color[i] * (1.0 - f) + w[1].color[i] * f;
            return [mix(0), mix(1), mix(2)];
        }
    }
    [last.color[0], last.color[1], last.color[2]]
}

/// Builds the colour function for `kind`. Parameters must already be validated.
fn compile(kind: &AdjustmentKind) -> Box<dyn Fn([f32; 3]) -> [f32; 3] + '_> {
    match kind {
        AdjustmentKind::BrightnessContrast { brightness, contrast } => {
            let k = ((contrast + 1.0) * std::f32::consts::FRAC_PI_4).tan();
            let b = *brightness;
            Box::new(move |c| clamp3(c.map(|v| (v - 0.5) * k + 0.5 + b)))
        }
        AdjustmentKind::Curves { rgb, red, green, blue } => {
            let (m, r, g, b) = (curve_lut(rgb), curve_lut(red), curve_lut(green), curve_lut(blue));
            Box::new(move |c| {
                [
                    lut_eval(&r, lut_eval(&m, c[0])),
                    lut_eval(&g, lut_eval(&m, c[1])),
                    lut_eval(&b, lut_eval(&m, c[2])),
                ]
            })
        }
        AdjustmentKind::Levels { black, white, gamma, out_black, out_white } => {
            let (bk, span, inv_g, ob, os) = (*black, white - black, 1.0 / gamma, *out_black, out_white - out_black);
            Box::new(move |c| clamp3(c.map(|v| ob + ((v - bk) / span).clamp(0.0, 1.0).powf(inv_g) * os)))
        }
        AdjustmentKind::HueSaturation { hue, saturation, lightness } => {
            let (dh, ds, dl) = (*hue, *saturation, *lightness);
            Box::new(move |c| {
                let (h, s, l) = rgb_to_hsl(c);
                let s = if ds >= 0.0 { s + (1.0 - s) * ds } else { s * (1.0 + ds) };
                let l = if dl >= 0.0 { l + (1.0 - l) * dl } else { l * (1.0 + dl) };
                clamp3(hsl_to_rgb(h + dh, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0)))
            })
        }
        AdjustmentKind::SelectiveColor { ranges } => Box::new(move |c| selective(ranges, c)),
        AdjustmentKind::Exposure { exposure, offset, gamma } => {
            let (scale, off, inv_g) = (exposure.exp2(), *offset, 1.0 / gamma);
            Box::new(move |c| {
                clamp3(c.map(|v| {
                    let lin = (srgb_to_linear(v.clamp(0.0, 1.0)) * scale + off).clamp(0.0, 1.0);
                    linear_to_srgb(lin).powf(inv_g)
                }))
            })
        }
        AdjustmentKind::BlackAndWhite { weights } => Box::new(move |c| black_and_white(weights, c)),
        AdjustmentKind::ColorLookup { lut } => Box::new(move |c| sample_lut(lut, c)),
        AdjustmentKind::GradientMap { stops } => Box::new(move |c| gradient_map(stops, c)),
        AdjustmentKind::Invert => Box::new(|c| c.map(|v| 1.0 - v)),
    }
}

/// Applies `kind` to `pixels` in place, optionally restricted by `mask` (one value per pixel,
/// `0.0..=1.0`). Fails without touching the pixels when the parameters are invalid or the mask
/// has the wrong length.
pub fn apply_adjustment(kind: &AdjustmentKind, pixels: &mut [Px], mask: Option<&[f32]>) -> Result<(), AdjustError> {
    kind.validate().map_err(AdjustError::InvalidParams)?;
    if let Some(m) = mask {
        if m.len() != pixels.len() {
            return Err(AdjustError::MaskSize { pixels: pixels.len(), mask: m.len() });
        }
    }
    if kind.is_identity() {
        return Ok(());
    }
    let f = compile(kind);
    for (i, px) in pixels.iter_mut().enumerate() {
        let m = mask.map_or(1.0, |m| m[i]);
        if m.is_nan() || m <= 0.0 {
            continue;
        }
        let out = f([px[0], px[1], px[2]]);
        if m >= 1.0 {
            px[..3].copy_from_slice(&out);
        } else {
            for k in 0..3 {
                px[k] += (out[k] - px[k]) * m;
            }
        }
    }
    Ok(())
}

/// Convenience for the Color Lookup adjustment: applies a parsed LUT directly.
pub fn apply_lut(lut: &Lut3d, pixels: &mut [Px], mask: Option<&[f32]>) -> Result<(), AdjustError> {
    apply_adjustment(&AdjustmentKind::ColorLookup { lut: lut.clone() }, pixels, mask)
}

/// Sector helper re-exported for UIs that label the six hue ranges.
pub fn range_label(r: ColorRange) -> &'static str {
    match r {
        ColorRange::Reds => "Reds",
        ColorRange::Yellows => "Yellows",
        ColorRange::Greens => "Greens",
        ColorRange::Cyans => "Cyans",
        ColorRange::Blues => "Blues",
        ColorRange::Magentas => "Magentas",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Px> {
        let mut v = Vec::new();
        for r in 0..5 {
            for g in 0..5 {
                for b in 0..5 {
                    v.push([r as f32 / 4.0, g as f32 / 4.0, b as f32 / 4.0, 0.75]);
                }
            }
        }
        v
    }

    fn all_kinds() -> Vec<AdjustmentKind> {
        ["brightness_contrast", "curves", "levels", "hue_saturation", "selective_color", "exposure",
            "black_and_white", "color_lookup", "gradient_map", "invert"]
            .iter()
            .map(|n| AdjustmentKind::default_for(n).unwrap())
            .collect()
    }

    #[test]
    fn identity_parameters_leave_pixels_unchanged() {
        for k in all_kinds().iter().filter(|k| k.is_identity()) {
            let src = sample();
            let mut px = src.clone();
            apply_adjustment(k, &mut px, None).unwrap();
            assert_eq!(px, src, "{k:?}");
        }
    }

    #[test]
    fn identity_lut_and_curve_are_numerically_identity() {
        let src = sample();
        let mut px = src.clone();
        apply_adjustment(&AdjustmentKind::default_for("color_lookup").unwrap(), &mut px, None).unwrap();
        for (a, b) in px.iter().zip(&src) {
            for k in 0..3 {
                assert!((a[k] - b[k]).abs() < 1e-5);
            }
        }
        let lut = curve_lut(&[(0.0, 0.0), (1.0, 1.0)]);
        assert!((lut_eval(&lut, 0.37) - 0.37).abs() < 1e-5);
    }

    #[test]
    fn zero_mask_keeps_input_and_partial_mask_mixes() {
        let src = sample();
        for k in all_kinds() {
            let mut px = src.clone();
            let zero = vec![0.0; px.len()];
            apply_adjustment(&k, &mut px, Some(&zero)).unwrap();
            assert_eq!(px, src);
        }
        let mut full = src.clone();
        let mut half = src.clone();
        apply_adjustment(&AdjustmentKind::Invert, &mut full, None).unwrap();
        apply_adjustment(&AdjustmentKind::Invert, &mut half, Some(&vec![0.5; src.len()])).unwrap();
        for i in 0..src.len() {
            assert!((half[i][0] - (src[i][0] + full[i][0]) / 2.0).abs() < 1e-6);
            assert_eq!(half[i][3], src[i][3]);
        }
    }

    #[test]
    fn adjustments_change_pixels_and_stay_in_range() {
        let src = sample();
        let kinds = [
            AdjustmentKind::Exposure { exposure: 1.0, offset: 0.0, gamma: 1.0 },
            AdjustmentKind::Levels { black: 0.1, white: 0.9, gamma: 1.4, out_black: 0.0, out_white: 1.0 },
            AdjustmentKind::HueSaturation { hue: 40.0, saturation: 0.3, lightness: 0.1 },
            AdjustmentKind::BlackAndWhite { weights: [0.4, 0.6, 0.4, 0.6, 0.2, 0.8] },
            AdjustmentKind::SelectiveColor {
                ranges: vec![lamina_scene::SelectiveRange {
                    range: ColorRange::Reds,
                    cyan: 0.5,
                    magenta: 0.0,
                    yellow: 0.0,
                    black: 0.0,
                }],
            },
            AdjustmentKind::default_for("gradient_map").unwrap(),
            AdjustmentKind::Curves {
                rgb: vec![(0.0, 0.0), (0.5, 0.7), (1.0, 1.0)],
                red: lamina_scene::identity_curve(),
                green: lamina_scene::identity_curve(),
                blue: lamina_scene::identity_curve(),
            },
        ];
        for k in kinds {
            let mut px = src.clone();
            apply_adjustment(&k, &mut px, None).unwrap();
            assert_ne!(px, src, "{k:?}");
            assert!(px.iter().all(|p| p[..3].iter().all(|v| (0.0..=1.0).contains(v)) && p[3] == 0.75));
        }
    }

    #[test]
    fn curve_spline_is_monotone() {
        let lut = curve_lut(&[(0.0, 0.0), (0.3, 0.6), (0.6, 0.65), (1.0, 1.0)]);
        assert!(lut.windows(2).all(|w| w[1] >= w[0] - 1e-6));
    }

    #[test]
    fn invalid_input_is_rejected() {
        let mut px = sample();
        let bad = AdjustmentKind::Exposure { exposure: f32::NAN, offset: 0.0, gamma: 1.0 };
        assert!(apply_adjustment(&bad, &mut px, None).is_err());
        assert!(apply_adjustment(&AdjustmentKind::Invert, &mut px, Some(&[1.0])).is_err());
    }
}
