//! Colour-vision-deficiency simulation (Req 52).
//!
//! Protanopia, deuteranopia and tritanopia use the 3x3 matrices of Machado, Oliveira and
//! Fernandes (2009) at severity 1.0, applied to linear RGB. Achromatopsia maps every colour to
//! its relative luminance. All functions are pure and only touch the colour they are given, so
//! the Document is never involved.

use lamina_color::space::{linear_to_srgb, srgb_to_linear};
use lamina_color::Rgb;
use serde::{Deserialize, Serialize};

/// A simulated condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CvdMode {
    Protanopia,
    Deuteranopia,
    Tritanopia,
    Achromatopsia,
}

impl CvdMode {
    pub const ALL: [CvdMode; 4] = [CvdMode::Protanopia, CvdMode::Deuteranopia, CvdMode::Tritanopia, CvdMode::Achromatopsia];

    /// Row-major 3x3 matrix applied to linear RGB.
    pub fn matrix(self) -> [[f64; 3]; 3] {
        match self {
            CvdMode::Protanopia => [
                [0.152286, 1.052583, -0.204868],
                [0.114503, 0.786281, 0.099216],
                [-0.003882, -0.048116, 1.051998],
            ],
            CvdMode::Deuteranopia => [
                [0.367322, 0.860646, -0.227968],
                [0.280085, 0.672501, 0.047413],
                [-0.011820, 0.042940, 0.968881],
            ],
            CvdMode::Tritanopia => [
                [1.255528, -0.076749, -0.178779],
                [-0.078411, 0.930809, 0.147602],
                [0.004733, 0.691367, 0.303900],
            ],
            // Luminance (Rec. 709 weights) in every channel.
            CvdMode::Achromatopsia => [[0.2126, 0.7152, 0.0722]; 3],
        }
    }
}

/// Simulates `mode` on linear RGB. The result is clamped to `0.0..=1.0`.
pub fn simulate_linear(mode: CvdMode, c: [f64; 3]) -> [f64; 3] {
    let m = mode.matrix();
    let mut out = [0.0; 3];
    for (o, row) in out.iter_mut().zip(m.iter()) {
        *o = (row[0] * c[0] + row[1] * c[1] + row[2] * c[2]).clamp(0.0, 1.0);
    }
    out
}

/// Simulates `mode` on a gamma-encoded sRGB colour.
pub fn simulate(mode: CvdMode, c: Rgb) -> Rgb {
    let c = c.clamped();
    let lin = [srgb_to_linear(c.r), srgb_to_linear(c.g), srgb_to_linear(c.b)];
    let s = simulate_linear(mode, lin);
    Rgb::new(linear_to_srgb(s[0]), linear_to_srgb(s[1]), linear_to_srgb(s[2]))
}

/// Simulates `mode` on one 8-bit sRGB pixel. Alpha is not touched.
pub fn simulate_rgba8(mode: CvdMode, px: [u8; 4]) -> [u8; 4] {
    let to_f = |v: u8| f64::from(v) / 255.0;
    let out = simulate(mode, Rgb::new(to_f(px[0]), to_f(px[1]), to_f(px[2])));
    let to_u = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [to_u(out.r), to_u(out.g), to_u(out.b), px[3]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grays_are_preserved_by_all_modes() {
        // Every Machado row sums to about 1, so neutral colours stay neutral.
        for mode in CvdMode::ALL {
            for v in [0.0, 0.25, 0.5, 0.8, 1.0] {
                let out = simulate(mode, Rgb::new(v, v, v));
                assert!((out.r - v).abs() < 0.01 && (out.g - v).abs() < 0.01 && (out.b - v).abs() < 0.01, "{mode:?} {v} -> {out:?}");
            }
        }
    }

    #[test]
    fn achromatopsia_is_luminance() {
        let out = simulate(CvdMode::Achromatopsia, Rgb::new(1.0, 0.0, 0.0));
        assert!((out.r - out.g).abs() < 1e-12 && (out.g - out.b).abs() < 1e-12);
        assert!((srgb_to_linear(out.r) - 0.2126).abs() < 1e-9);
    }

    #[test]
    fn protanopia_darkens_red_and_matches_published_matrix() {
        let m = CvdMode::Protanopia.matrix();
        assert_eq!(m[0][0], 0.152286);
        let red = simulate_linear(CvdMode::Protanopia, [1.0, 0.0, 0.0]);
        assert!((red[0] - 0.152286).abs() < 1e-12);
        assert!((red[1] - 0.114503).abs() < 1e-12);
    }

    #[test]
    fn rgba8_keeps_alpha() {
        let out = simulate_rgba8(CvdMode::Deuteranopia, [200, 30, 30, 77]);
        assert_eq!(out[3], 77);
    }
}
