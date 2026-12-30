//! Adjustment Layer parameters (Req 27).
//!
//! An Adjustment node holds one [`AdjustmentKind`]. The pixel maths lives in `lamina-raster`
//! (`adjust`); this module only owns the serialisable parameters, their identity values and
//! validation, so commands can reject bad input without depending on the raster engine.

use serde::{Deserialize, Serialize};

/// Largest accepted 3D LUT edge length (a 65 point cube is 3.3 MB of floats).
pub const MAX_LUT_SIZE: u32 = 65;

/// Control point of a curve, input and output in `0.0..=1.0`.
pub type CurvePoint = (f32, f32);

/// The two end points of an untouched curve.
pub fn identity_curve() -> Vec<CurvePoint> {
    vec![(0.0, 0.0), (1.0, 1.0)]
}

/// Hue sector used by Selective Colour and Black and White.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorRange {
    Reds,
    Yellows,
    Greens,
    Cyans,
    Blues,
    Magentas,
}

impl ColorRange {
    pub const ALL: [ColorRange; 6] = [
        ColorRange::Reds,
        ColorRange::Yellows,
        ColorRange::Greens,
        ColorRange::Cyans,
        ColorRange::Blues,
        ColorRange::Magentas,
    ];

    /// Centre hue of the sector, in degrees.
    pub fn hue(self) -> f32 {
        match self {
            ColorRange::Reds => 0.0,
            ColorRange::Yellows => 60.0,
            ColorRange::Greens => 120.0,
            ColorRange::Cyans => 180.0,
            ColorRange::Blues => 240.0,
            ColorRange::Magentas => 300.0,
        }
    }
}

/// Relative CMYK-style shift for one hue sector. Each amount is in `-1.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelectiveRange {
    pub range: ColorRange,
    pub cyan: f32,
    pub magenta: f32,
    pub yellow: f32,
    pub black: f32,
}

/// Colour stop of a Gradient Map. `pos` and the straight RGBA `color` are in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    pub pos: f32,
    pub color: [f32; 4],
}

/// A 3D colour lookup table as read from a `.cube` file. `data` holds `size^3` RGB triples
/// with the red index varying fastest, the `.cube` order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lut3d {
    pub title: Option<String>,
    pub size: u32,
    pub domain_min: [f32; 3],
    pub domain_max: [f32; 3],
    pub data: Vec<f32>,
}

impl Lut3d {
    /// A LUT that maps every colour to itself.
    pub fn identity(size: u32) -> Self {
        let n = size.max(2) as usize;
        let mut data = Vec::with_capacity(n * n * n * 3);
        let d = (n - 1) as f32;
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    data.extend_from_slice(&[r as f32 / d, g as f32 / d, b as f32 / d]);
                }
            }
        }
        Self { title: None, size: n as u32, domain_min: [0.0; 3], domain_max: [1.0; 3], data }
    }

    /// Checks size, domain and data length.
    pub fn validate(&self) -> Result<(), String> {
        if self.size < 2 || self.size > MAX_LUT_SIZE {
            return Err(format!("LUT size {} is outside 2..={MAX_LUT_SIZE}", self.size));
        }
        let n = self.size as usize;
        if self.data.len() != n * n * n * 3 {
            return Err(format!("LUT has {} values, expected {}", self.data.len(), n * n * n * 3));
        }
        if self.data.iter().any(|v| !v.is_finite()) {
            return Err("LUT contains a non-finite value".into());
        }
        for i in 0..3 {
            let (lo, hi) = (self.domain_min[i], self.domain_max[i]);
            if !lo.is_finite() || !hi.is_finite() || hi <= lo {
                return Err("LUT domain is empty or not finite".into());
            }
        }
        Ok(())
    }
}

/// The adjustment a node applies to everything below it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AdjustmentKind {
    BrightnessContrast { brightness: f32, contrast: f32 },
    /// Master RGB curve followed by one curve per channel. Points are sorted by x.
    Curves { rgb: Vec<CurvePoint>, red: Vec<CurvePoint>, green: Vec<CurvePoint>, blue: Vec<CurvePoint> },
    /// `black`/`white` are input levels, `out_black`/`out_white` output levels, `gamma` is the
    /// midtone exponent (1 is neutral).
    Levels { black: f32, white: f32, gamma: f32, out_black: f32, out_white: f32 },
    /// `hue` in degrees (`-180..=180`), `saturation` and `lightness` in `-1.0..=1.0`.
    HueSaturation { hue: f32, saturation: f32, lightness: f32 },
    SelectiveColor { ranges: Vec<SelectiveRange> },
    /// `exposure` in stops, `offset` added after scaling, `gamma` the midtone exponent.
    Exposure { exposure: f32, offset: f32, gamma: f32 },
    /// Weights per [`ColorRange::ALL`] sector, `0.0..=2.0`.
    BlackAndWhite { weights: [f32; 6] },
    ColorLookup { lut: Lut3d },
    GradientMap { stops: Vec<GradientStop> },
    Invert,
}

fn is_identity_curve(pts: &[CurvePoint]) -> bool {
    pts.iter().all(|&(x, y)| x == y)
}

fn check_curve(name: &str, pts: &[CurvePoint]) -> Result<(), String> {
    if pts.len() < 2 || pts.len() > 64 {
        return Err(format!("{name} curve needs 2 to 64 points"));
    }
    for w in pts.windows(2) {
        if w[1].0 <= w[0].0 {
            return Err(format!("{name} curve points must have strictly increasing x"));
        }
    }
    for &(x, y) in pts {
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return Err(format!("{name} curve point ({x}, {y}) is outside 0..=1"));
        }
    }
    Ok(())
}

fn check_range(name: &str, v: f32, lo: f32, hi: f32) -> Result<(), String> {
    if v.is_finite() && v >= lo && v <= hi {
        Ok(())
    } else {
        Err(format!("{name} must be within {lo}..={hi}"))
    }
}

impl AdjustmentKind {
    /// Brightness/contrast, Levels, HSL, Exposure, Selective and Curves at their neutral
    /// values.
    pub fn default_for(name: &str) -> Option<Self> {
        Some(match name {
            "brightness_contrast" => Self::BrightnessContrast { brightness: 0.0, contrast: 0.0 },
            "curves" => Self::Curves {
                rgb: identity_curve(),
                red: identity_curve(),
                green: identity_curve(),
                blue: identity_curve(),
            },
            "levels" => Self::Levels { black: 0.0, white: 1.0, gamma: 1.0, out_black: 0.0, out_white: 1.0 },
            "hue_saturation" => Self::HueSaturation { hue: 0.0, saturation: 0.0, lightness: 0.0 },
            "selective_color" => Self::SelectiveColor { ranges: Vec::new() },
            "exposure" => Self::Exposure { exposure: 0.0, offset: 0.0, gamma: 1.0 },
            "black_and_white" => Self::BlackAndWhite { weights: [0.4, 0.6, 0.4, 0.6, 0.2, 0.8] },
            "color_lookup" => Self::ColorLookup { lut: Lut3d::identity(17) },
            "gradient_map" => Self::GradientMap {
                stops: vec![
                    GradientStop { pos: 0.0, color: [0.0, 0.0, 0.0, 1.0] },
                    GradientStop { pos: 1.0, color: [1.0, 1.0, 1.0, 1.0] },
                ],
            },
            "invert" => Self::Invert,
            _ => return None,
        })
    }

    /// Whether applying this adjustment leaves every pixel unchanged (Property 30).
    pub fn is_identity(&self) -> bool {
        match self {
            Self::BrightnessContrast { brightness, contrast } => *brightness == 0.0 && *contrast == 0.0,
            Self::Curves { rgb, red, green, blue } => {
                [rgb, red, green, blue].iter().all(|c| is_identity_curve(c))
            }
            Self::Levels { black, white, gamma, out_black, out_white } => {
                *black == 0.0 && *white == 1.0 && *gamma == 1.0 && *out_black == 0.0 && *out_white == 1.0
            }
            Self::HueSaturation { hue, saturation, lightness } => {
                *hue == 0.0 && *saturation == 0.0 && *lightness == 0.0
            }
            Self::SelectiveColor { ranges } => {
                ranges.iter().all(|r| r.cyan == 0.0 && r.magenta == 0.0 && r.yellow == 0.0 && r.black == 0.0)
            }
            Self::Exposure { exposure, offset, gamma } => *exposure == 0.0 && *offset == 0.0 && *gamma == 1.0,
            Self::BlackAndWhite { .. } | Self::ColorLookup { .. } | Self::GradientMap { .. } | Self::Invert => false,
        }
    }

    /// Rejects non-finite or out-of-range parameters.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::BrightnessContrast { brightness, contrast } => {
                check_range("brightness", *brightness, -1.0, 1.0)?;
                check_range("contrast", *contrast, -1.0, 1.0)
            }
            Self::Curves { rgb, red, green, blue } => {
                check_curve("RGB", rgb)?;
                check_curve("red", red)?;
                check_curve("green", green)?;
                check_curve("blue", blue)
            }
            Self::Levels { black, white, gamma, out_black, out_white } => {
                check_range("black", *black, 0.0, 1.0)?;
                check_range("white", *white, 0.0, 1.0)?;
                if white <= black {
                    return Err("white level must be above the black level".into());
                }
                check_range("gamma", *gamma, 0.01, 10.0)?;
                check_range("output black", *out_black, 0.0, 1.0)?;
                check_range("output white", *out_white, 0.0, 1.0)
            }
            Self::HueSaturation { hue, saturation, lightness } => {
                check_range("hue", *hue, -180.0, 180.0)?;
                check_range("saturation", *saturation, -1.0, 1.0)?;
                check_range("lightness", *lightness, -1.0, 1.0)
            }
            Self::SelectiveColor { ranges } => {
                for r in ranges {
                    check_range("cyan", r.cyan, -1.0, 1.0)?;
                    check_range("magenta", r.magenta, -1.0, 1.0)?;
                    check_range("yellow", r.yellow, -1.0, 1.0)?;
                    check_range("black", r.black, -1.0, 1.0)?;
                }
                Ok(())
            }
            Self::Exposure { exposure, offset, gamma } => {
                check_range("exposure", *exposure, -10.0, 10.0)?;
                check_range("offset", *offset, -0.5, 0.5)?;
                check_range("gamma", *gamma, 0.01, 10.0)
            }
            Self::BlackAndWhite { weights } => {
                for w in weights {
                    check_range("weight", *w, 0.0, 2.0)?;
                }
                Ok(())
            }
            Self::ColorLookup { lut } => lut.validate(),
            Self::GradientMap { stops } => {
                if stops.len() < 2 || stops.len() > 64 {
                    return Err("a gradient map needs 2 to 64 stops".into());
                }
                for w in stops.windows(2) {
                    if w[1].pos < w[0].pos {
                        return Err("gradient stops must be sorted by position".into());
                    }
                }
                for s in stops {
                    check_range("stop position", s.pos, 0.0, 1.0)?;
                    for c in s.color {
                        check_range("stop colour", c, 0.0, 1.0)?;
                    }
                }
                Ok(())
            }
            Self::Invert => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_validate() {
        for n in [
            "brightness_contrast", "curves", "levels", "hue_saturation", "selective_color", "exposure",
            "black_and_white", "color_lookup", "gradient_map", "invert",
        ] {
            AdjustmentKind::default_for(n).unwrap().validate().unwrap();
        }
    }

    #[test]
    fn bad_params_rejected() {
        assert!(AdjustmentKind::Exposure { exposure: f32::NAN, offset: 0.0, gamma: 1.0 }.validate().is_err());
        let mut k = AdjustmentKind::default_for("curves").unwrap();
        if let AdjustmentKind::Curves { rgb, .. } = &mut k {
            *rgb = vec![(0.5, 0.0), (0.2, 1.0)];
        }
        assert!(k.validate().is_err());
    }
}
