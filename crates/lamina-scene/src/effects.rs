//! Persisted parameters of Layer Styles (Req 28) and Smart Filters (Req 29).
//!
//! These are plain data. The pixel work lives in `lamina_raster::styles` and
//! `lamina_raster::filters`, and `lamina_raster::spec` converts between the two.

use serde::{Deserialize, Serialize};

/// Largest radius, distance or extent a style or filter accepts, in pixels.
pub const MAX_EFFECT_EXTENT: f32 = 250.0;

/// Straight RGBA colour, each channel `0.0..=1.0`.
pub type StyleColor = [f32; 4];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StrokeSide {
    #[default]
    Outside,
    Inside,
    Center,
}

/// One Layer Style on a node. Colours are straight RGBA; blur and spread are in pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StyleSpec {
    DropShadow { dx: f32, dy: f32, blur: f32, color: StyleColor },
    InnerShadow { dx: f32, dy: f32, blur: f32, color: StyleColor },
    OuterGlow { blur: f32, spread: f32, color: StyleColor },
    InnerGlow { blur: f32, color: StyleColor },
    ColorOverlay { color: StyleColor },
    GradientOverlay { from: StyleColor, to: StyleColor, angle_deg: f32 },
    Stroke { width: f32, color: StyleColor, side: StrokeSide },
    Bevel { depth: f32, size: f32, angle_deg: f32, highlight: StyleColor, shadow: StyleColor },
}

fn colors(s: &StyleSpec) -> Vec<&StyleColor> {
    match s {
        StyleSpec::DropShadow { color, .. }
        | StyleSpec::InnerShadow { color, .. }
        | StyleSpec::OuterGlow { color, .. }
        | StyleSpec::InnerGlow { color, .. }
        | StyleSpec::ColorOverlay { color }
        | StyleSpec::Stroke { color, .. } => vec![color],
        StyleSpec::GradientOverlay { from, to, .. } => vec![from, to],
        StyleSpec::Bevel { highlight, shadow, .. } => vec![highlight, shadow],
    }
}

fn numbers(s: &StyleSpec) -> Vec<f32> {
    match *s {
        StyleSpec::DropShadow { dx, dy, blur, .. } | StyleSpec::InnerShadow { dx, dy, blur, .. } => vec![dx, dy, blur],
        StyleSpec::OuterGlow { blur, spread, .. } => vec![blur, spread],
        StyleSpec::InnerGlow { blur, .. } => vec![blur],
        StyleSpec::ColorOverlay { .. } => vec![],
        StyleSpec::GradientOverlay { angle_deg, .. } => vec![angle_deg],
        StyleSpec::Stroke { width, .. } => vec![width],
        StyleSpec::Bevel { depth, size, angle_deg, .. } => vec![depth, size, angle_deg],
    }
}

impl StyleSpec {
    /// Rejects non-finite numbers, colour channels outside `0..=1` and negative sizes.
    pub fn validate(&self) -> Result<(), String> {
        if numbers(self).iter().any(|v| !v.is_finite() || v.abs() > MAX_EFFECT_EXTENT) {
            return Err("style parameters must be finite and at most 250 in size".into());
        }
        let negative = match *self {
            StyleSpec::DropShadow { blur, .. } | StyleSpec::InnerShadow { blur, .. } | StyleSpec::InnerGlow { blur, .. } => {
                blur < 0.0
            }
            StyleSpec::OuterGlow { blur, spread, .. } => blur < 0.0 || spread < 0.0,
            StyleSpec::Stroke { width, .. } => width < 0.0,
            StyleSpec::Bevel { size, .. } => size < 0.0,
            _ => false,
        };
        if negative {
            return Err("blur, spread, width and size must not be negative".into());
        }
        if colors(self).iter().any(|c| c.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))) {
            return Err("style colours must have channels in 0..=1".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RadialKind {
    #[default]
    Spin,
    Zoom,
}

/// Which half of a frequency separation a filter produces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrequencyPart {
    #[default]
    Low,
    High,
}

/// Parameters of a Smart Filter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FilterSpec {
    Gaussian { radius: f32 },
    Motion { angle_deg: f32, distance: f32 },
    Radial { kind: RadialKind, amount: f32, cx: f32, cy: f32 },
    UnsharpMask { amount: f32, radius: f32, threshold: f32 },
    SmartSharpen { amount: f32, radius: f32, reduce_noise: f32 },
    HighPass { radius: f32 },
    FilmGrain { amount: f32, size: f32, seed: u64 },
    FrequencySeparation { radius: f32, part: FrequencyPart },
}

impl FilterSpec {
    /// Short name stored in `SmartFilter::name`.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Gaussian { .. } => "Gaussian Blur",
            Self::Motion { .. } => "Motion Blur",
            Self::Radial { .. } => "Radial Blur",
            Self::UnsharpMask { .. } => "Unsharp Mask",
            Self::SmartSharpen { .. } => "Smart Sharpen",
            Self::HighPass { .. } => "High Pass",
            Self::FilmGrain { .. } => "Film Grain",
            Self::FrequencySeparation { .. } => "Frequency Separation",
        }
    }

    /// Rejects non-finite or negative parameters.
    pub fn validate(&self) -> Result<(), String> {
        let v: Vec<f32> = match *self {
            Self::Gaussian { radius } | Self::HighPass { radius } | Self::FrequencySeparation { radius, .. } => vec![radius],
            Self::Motion { angle_deg, distance } => vec![angle_deg, distance.max(0.0)],
            Self::Radial { amount, cx, cy, .. } => vec![amount, cx, cy],
            Self::UnsharpMask { amount, radius, threshold } => vec![amount, radius, threshold],
            Self::SmartSharpen { amount, radius, reduce_noise } => vec![amount, radius, reduce_noise],
            Self::FilmGrain { amount, size, .. } => vec![amount, size],
        };
        if v.iter().any(|x| !x.is_finite()) {
            return Err("filter parameters must be finite".into());
        }
        let negative = match *self {
            Self::Gaussian { radius } | Self::HighPass { radius } | Self::FrequencySeparation { radius, .. } => radius < 0.0,
            Self::Motion { distance, .. } => distance < 0.0,
            Self::Radial { amount, .. } => amount < 0.0,
            Self::UnsharpMask { amount, radius, threshold } => amount < 0.0 || radius < 0.0 || threshold < 0.0,
            Self::SmartSharpen { amount, radius, reduce_noise } => amount < 0.0 || radius < 0.0 || reduce_noise < 0.0,
            Self::FilmGrain { amount, size, .. } => amount < 0.0 || size < 0.0,
        };
        if negative {
            return Err("filter amounts, radii and distances must not be negative".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_and_filters_survive_msgpack_and_old_nodes_still_decode() {
        use crate::{Node, NodeKind, SmartFilter};
        let mut n = Node::new("n", NodeKind::Group);
        n.appearance.styles = vec![StyleSpec::Stroke { width: 2.0, color: [0.0, 0.0, 0.0, 1.0], side: StrokeSide::Center }];
        let back: Node = rmp_serde::from_slice(&rmp_serde::to_vec(&n).unwrap()).unwrap();
        assert_eq!(back, n);
        let f = SmartFilter { name: "x".into(), enabled: true, spec: Some(FilterSpec::FilmGrain { amount: 0.1, size: 1.0, seed: 9 }) };
        let back: SmartFilter = rmp_serde::from_slice(&rmp_serde::to_vec(&f).unwrap()).unwrap();
        assert_eq!(back, f);
        // A filter written before `spec` existed has two fields.
        let old = rmp_serde::to_vec(&("blur", true)).unwrap();
        let back: SmartFilter = rmp_serde::from_slice(&old).unwrap();
        assert_eq!(back.spec, None);
    }

    #[test]
    fn validation_rejects_bad_values() {
        let ok = StyleSpec::DropShadow { dx: 2.0, dy: 2.0, blur: 4.0, color: [0.0, 0.0, 0.0, 0.5] };
        assert!(ok.validate().is_ok());
        assert!(StyleSpec::DropShadow { dx: f32::NAN, dy: 0.0, blur: 1.0, color: [0.0; 4] }.validate().is_err());
        assert!(StyleSpec::Stroke { width: -1.0, color: [0.0; 4], side: StrokeSide::Inside }.validate().is_err());
        assert!(StyleSpec::ColorOverlay { color: [2.0, 0.0, 0.0, 1.0] }.validate().is_err());
        assert!(FilterSpec::Gaussian { radius: -1.0 }.validate().is_err());
        assert!(FilterSpec::FilmGrain { amount: 0.2, size: 1.0, seed: 7 }.validate().is_ok());
    }
}
