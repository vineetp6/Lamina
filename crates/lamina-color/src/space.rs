//! Colour spaces: sRGB, Display P3, generic CMYK, CIELAB (D50), OKLab and OKLCH.

use serde::{Deserialize, Serialize};

/// Non-linear (gamma encoded) sRGB, components nominally in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb { r: 0.0, g: 0.0, b: 0.0 };
    pub const WHITE: Rgb = Rgb { r: 1.0, g: 1.0, b: 1.0 };

    pub const fn new(r: f64, g: f64, b: f64) -> Self {
        Self { r, g, b }
    }

    /// Components clamped to `0.0..=1.0`.
    pub fn clamped(self) -> Self {
        Self::new(self.r.clamp(0.0, 1.0), self.g.clamp(0.0, 1.0), self.b.clamp(0.0, 1.0))
    }

    /// Whether every component is inside `0.0..=1.0` (within a small tolerance).
    pub fn in_gamut(self) -> bool {
        const E: f64 = 1e-9;
        [self.r, self.g, self.b].iter().all(|c| (-E..=1.0 + E).contains(c))
    }
}

/// Display P3, gamma encoded.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct P3 {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

/// Device CMYK, components in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cmyk {
    pub c: f64,
    pub m: f64,
    pub y: f64,
    pub k: f64,
}

/// CIELAB relative to the D50 white point.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lab {
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Oklab {
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

/// OKLab in polar form. `h` is in degrees, `0.0..360.0`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Oklch {
    pub l: f64,
    pub c: f64,
    pub h: f64,
}

pub(crate) type Mat = [[f64; 3]; 3];

pub(crate) const SRGB_TO_XYZ: Mat =
    [[0.4124564, 0.3575761, 0.1804375], [0.2126729, 0.7151522, 0.0721750], [0.0193339, 0.1191920, 0.9503041]];
pub(crate) const XYZ_TO_SRGB: Mat =
    [[3.2404542, -1.5371385, -0.4985314], [-0.9692660, 1.8760108, 0.0415560], [0.0556434, -0.2040259, 1.0572252]];
pub(crate) const D65_TO_D50: Mat =
    [[1.0478112, 0.0228866, -0.0501270], [0.0295424, 0.9904844, -0.0170491], [-0.0092345, 0.0150436, 0.7521316]];
pub(crate) const D50_TO_D65: Mat =
    [[0.9555766, -0.0230393, 0.0631636], [-0.0282895, 1.0099416, 0.0210077], [0.0122982, -0.0204830, 1.3299098]];
pub(crate) const XYZ_TO_P3: Mat =
    [[2.4934969, -0.9313836, -0.4027108], [-0.8294890, 1.7626641, 0.0236247], [0.0358458, -0.0761724, 0.9568845]];
pub(crate) const P3_TO_XYZ: Mat =
    [[0.4865709, 0.2656677, 0.1982173], [0.2289746, 0.6917385, 0.0792869], [0.0000000, 0.0451134, 1.0439444]];
pub(crate) const D50_WHITE: [f64; 3] = [0.96422, 1.0, 0.82521];

pub(crate) fn mul(m: &Mat, v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// sRGB (and Display P3) transfer function, decoding.
pub fn srgb_to_linear(c: f64) -> f64 {
    let a = c.abs();
    let v = if a <= 0.04045 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) };
    v.copysign(c)
}

/// sRGB (and Display P3) transfer function, encoding.
pub fn linear_to_srgb(c: f64) -> f64 {
    let a = c.abs();
    let v = if a <= 0.003_130_8 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    v.copysign(c)
}

fn rgb_linear(c: Rgb) -> [f64; 3] {
    [srgb_to_linear(c.r), srgb_to_linear(c.g), srgb_to_linear(c.b)]
}

fn from_linear(v: [f64; 3]) -> Rgb {
    Rgb::new(linear_to_srgb(v[0]), linear_to_srgb(v[1]), linear_to_srgb(v[2]))
}

/// sRGB to Display P3. Out-of-gamut sRGB inputs give out-of-range P3 values; nothing is clipped.
pub fn srgb_to_p3(c: Rgb) -> P3 {
    let v = mul(&XYZ_TO_P3, mul(&SRGB_TO_XYZ, rgb_linear(c)));
    P3 { r: linear_to_srgb(v[0]), g: linear_to_srgb(v[1]), b: linear_to_srgb(v[2]) }
}

/// Display P3 to sRGB. P3 colours outside the sRGB gamut give components outside `0..=1`.
pub fn p3_to_srgb(c: P3) -> Rgb {
    let lin = [srgb_to_linear(c.r), srgb_to_linear(c.g), srgb_to_linear(c.b)];
    from_linear(mul(&XYZ_TO_SRGB, mul(&P3_TO_XYZ, lin)))
}

/// Generic built-in CMYK to sRGB (no ICC profile needed).
pub fn cmyk_to_rgb(c: Cmyk) -> Rgb {
    let k = 1.0 - c.k.clamp(0.0, 1.0);
    Rgb::new(
        (1.0 - c.c.clamp(0.0, 1.0)) * k,
        (1.0 - c.m.clamp(0.0, 1.0)) * k,
        (1.0 - c.y.clamp(0.0, 1.0)) * k,
    )
}

/// Generic built-in sRGB to CMYK with full black generation.
pub fn rgb_to_cmyk(c: Rgb) -> Cmyk {
    let c = c.clamped();
    let k = 1.0 - c.r.max(c.g).max(c.b);
    if k >= 1.0 {
        return Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 };
    }
    let d = 1.0 - k;
    Cmyk { c: (1.0 - c.r - k) / d, m: (1.0 - c.g - k) / d, y: (1.0 - c.b - k) / d, k }
}

const EPS: f64 = 216.0 / 24389.0;
const KAPPA: f64 = 24389.0 / 27.0;

fn lab_f(t: f64) -> f64 {
    if t > EPS {
        t.cbrt()
    } else {
        (KAPPA * t + 16.0) / 116.0
    }
}

fn lab_f_inv(f: f64) -> f64 {
    let f3 = f * f * f;
    if f3 > EPS {
        f3
    } else {
        (116.0 * f - 16.0) / KAPPA
    }
}

pub fn rgb_to_lab(c: Rgb) -> Lab {
    let xyz = mul(&D65_TO_D50, mul(&SRGB_TO_XYZ, rgb_linear(c)));
    let f: Vec<f64> = (0..3).map(|i| lab_f(xyz[i] / D50_WHITE[i])).collect();
    Lab { l: 116.0 * f[1] - 16.0, a: 500.0 * (f[0] - f[1]), b: 200.0 * (f[1] - f[2]) }
}

/// Lab (D50) to sRGB. The result may be outside `0..=1` for out-of-gamut Lab values.
pub fn lab_to_rgb(c: Lab) -> Rgb {
    let fy = (c.l + 16.0) / 116.0;
    let fx = fy + c.a / 500.0;
    let fz = fy - c.b / 200.0;
    let xyz = [lab_f_inv(fx) * D50_WHITE[0], lab_f_inv(fy) * D50_WHITE[1], lab_f_inv(fz) * D50_WHITE[2]];
    from_linear(mul(&XYZ_TO_SRGB, mul(&D50_TO_D65, xyz)))
}

/// CIE76 colour difference.
pub fn delta_e76(a: Lab, b: Lab) -> f64 {
    ((a.l - b.l).powi(2) + (a.a - b.a).powi(2) + (a.b - b.b).powi(2)).sqrt()
}

pub fn rgb_to_oklab(c: Rgb) -> Oklab {
    let [r, g, b] = rgb_linear(c);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    Oklab {
        l: 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        a: 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        b: 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    }
}

/// OKLab to sRGB without any clipping.
pub fn oklab_to_rgb(c: Oklab) -> Rgb {
    let l = (c.l + 0.3963377774 * c.a + 0.2158037573 * c.b).powi(3);
    let m = (c.l - 0.1055613458 * c.a - 0.0638541728 * c.b).powi(3);
    let s = (c.l - 0.0894841775 * c.a - 1.2914855480 * c.b).powi(3);
    from_linear([
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ])
}

pub fn rgb_to_oklch(c: Rgb) -> Oklch {
    let o = rgb_to_oklab(c);
    let ch = o.a.hypot(o.b);
    // Hue is meaningless for neutrals; report 0 so equal greys map identically.
    let h = if ch < 1e-9 { 0.0 } else { o.b.atan2(o.a).to_degrees().rem_euclid(360.0) };
    Oklch { l: o.l, c: ch, h }
}

fn oklch_to_oklab(c: Oklch) -> Oklab {
    let h = c.h.to_radians();
    Oklab { l: c.l, a: c.c * h.cos(), b: c.c * h.sin() }
}

/// OKLCH to sRGB. If the colour is outside the sRGB gamut, chroma is reduced (lightness and hue
/// are kept) until it fits.
pub fn oklch_to_rgb_in_gamut(c: Oklch) -> Rgb {
    let l = c.l.clamp(0.0, 1.0);
    let at = |ch: f64| oklab_to_rgb(oklch_to_oklab(Oklch { l, c: ch, h: c.h }));
    let full = at(c.c.max(0.0));
    if full.in_gamut() {
        return full.clamped();
    }
    let (mut lo, mut hi) = (0.0, c.c);
    for _ in 0..30 {
        let mid = 0.5 * (lo + hi);
        if at(mid).in_gamut() {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    at(lo).clamped()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Rgb, b: Rgb, tol: f64) -> bool {
        (a.r - b.r).abs() < tol && (a.g - b.g).abs() < tol && (a.b - b.b).abs() < tol
    }

    #[test]
    fn white_and_black_in_lab() {
        let w = rgb_to_lab(Rgb::WHITE);
        assert!((w.l - 100.0).abs() < 0.05 && w.a.abs() < 0.1 && w.b.abs() < 0.1, "{w:?}");
        assert!(rgb_to_lab(Rgb::BLACK).l.abs() < 1e-6);
    }

    #[test]
    fn srgb_red_in_lab_d50() {
        let l = rgb_to_lab(Rgb::new(1.0, 0.0, 0.0));
        assert!((l.l - 54.29).abs() < 0.3 && (l.a - 80.8).abs() < 0.6 && (l.b - 69.9).abs() < 0.6, "{l:?}");
    }

    #[test]
    fn lab_oklab_p3_round_trips() {
        let c = Rgb::new(0.2, 0.55, 0.9);
        assert!(close(lab_to_rgb(rgb_to_lab(c)), c, 1e-4));
        assert!(close(oklab_to_rgb(rgb_to_oklab(c)), c, 1e-6));
        assert!(close(p3_to_srgb(srgb_to_p3(c)), c, 1e-4));
        assert!(srgb_to_p3(Rgb::WHITE).r > 0.9999);
    }

    #[test]
    fn p3_green_is_outside_srgb() {
        assert!(!p3_to_srgb(P3 { r: 0.0, g: 1.0, b: 0.0 }).in_gamut());
    }

    #[test]
    fn cmyk_round_trip_and_extremes() {
        let c = Rgb::new(0.25, 0.5, 0.75);
        assert!(close(cmyk_to_rgb(rgb_to_cmyk(c)), c, 1e-9));
        assert_eq!(rgb_to_cmyk(Rgb::BLACK).k, 1.0);
    }

    #[test]
    fn gamut_mapping_keeps_lightness_and_hue() {
        let c = Oklch { l: 0.6, c: 0.5, h: 140.0 };
        let rgb = oklch_to_rgb_in_gamut(c);
        assert!(rgb.in_gamut());
        let back = rgb_to_oklch(rgb);
        assert!((back.l - 0.6).abs() < 0.01 && (back.h - 140.0).abs() < 1.0, "{back:?}");
    }
}
