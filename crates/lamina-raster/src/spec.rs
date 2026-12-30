//! Bridges persisted scene parameters ([`StyleSpec`], [`FilterSpec`]) to the CPU reference in
//! [`crate::styles`] and [`crate::filters`] (Req 28, 29).

pub use image::{Rgba, RgbaImage};
use lamina_scene::{FilterSpec, FrequencyPart, RadialKind, SmartFilter, StrokeSide, StyleSpec};

use crate::filters::{self, RadialMode};
use crate::styles::{self, StrokePosition, StyleEffect, StyleCss};

/// The raster style for a persisted one.
pub fn style_effect(s: &StyleSpec) -> StyleEffect {
    match *s {
        StyleSpec::DropShadow { dx, dy, blur, color } => StyleEffect::DropShadow { dx, dy, blur, color },
        StyleSpec::InnerShadow { dx, dy, blur, color } => StyleEffect::InnerShadow { dx, dy, blur, color },
        StyleSpec::OuterGlow { blur, spread, color } => StyleEffect::OuterGlow { blur, spread, color },
        StyleSpec::InnerGlow { blur, color } => StyleEffect::InnerGlow { blur, color },
        StyleSpec::ColorOverlay { color } => StyleEffect::ColorOverlay { color },
        StyleSpec::GradientOverlay { from, to, angle_deg } => StyleEffect::GradientOverlay { from, to, angle_deg },
        StyleSpec::Stroke { width, color, side } => StyleEffect::Stroke {
            width,
            color,
            position: match side {
                StrokeSide::Outside => StrokePosition::Outside,
                StrokeSide::Inside => StrokePosition::Inside,
                StrokeSide::Center => StrokePosition::Center,
            },
        },
        StyleSpec::Bevel { depth, size, angle_deg, highlight, shadow } => {
            StyleEffect::Bevel { depth, size, angle_deg, highlight, shadow }
        }
    }
}

/// Renders `layer` with `specs`. Returns the styled canvas, which is larger than `layer` by
/// the returned padding on every side, so the source sits at `(padding, padding)`.
pub fn render_styles(layer: &RgbaImage, specs: &[StyleSpec]) -> (RgbaImage, u32) {
    let fx: Vec<StyleEffect> = specs.iter().map(style_effect).collect();
    (styles::apply_styles(layer, &fx), styles::style_padding(&fx))
}

/// CSS `box-shadow` and `background-image` for the shadow and overlay parameters (Req 28.4).
pub fn styles_css(specs: &[StyleSpec]) -> StyleCss {
    let fx: Vec<StyleEffect> = specs.iter().map(style_effect).collect();
    styles::style_css(&fx)
}

/// Runs one filter on `src` and returns a new image. `src` is never modified (Req 29.4).
pub fn apply_filter(src: &RgbaImage, spec: &FilterSpec) -> RgbaImage {
    match *spec {
        FilterSpec::Gaussian { radius } => filters::gaussian_blur(src, radius),
        FilterSpec::Motion { angle_deg, distance } => filters::motion_blur(src, angle_deg, distance),
        FilterSpec::Radial { kind, amount, cx, cy } => {
            let mode = match kind {
                RadialKind::Spin => RadialMode::Spin,
                RadialKind::Zoom => RadialMode::Zoom,
            };
            filters::radial_blur(src, mode, amount, (cx, cy))
        }
        FilterSpec::UnsharpMask { amount, radius, threshold } => filters::unsharp_mask(src, amount, radius, threshold),
        FilterSpec::SmartSharpen { amount, radius, reduce_noise } => filters::smart_sharpen(src, amount, radius, reduce_noise),
        FilterSpec::HighPass { radius } => filters::high_pass(src, radius),
        FilterSpec::FilmGrain { amount, size, seed } => filters::film_grain(src, amount, size, seed),
        FilterSpec::FrequencySeparation { radius, part } => {
            let (low, high) = filters::frequency_separation(src, radius);
            match part {
                FrequencyPart::Low => low,
                FrequencyPart::High => high,
            }
        }
    }
}

/// Applies the enabled filters of a Smart Container in order. Filters without parameters are
/// skipped.
pub fn apply_filters(src: &RgbaImage, stack: &[SmartFilter]) -> RgbaImage {
    let mut out = src.clone();
    for f in stack.iter().filter(|f| f.enabled) {
        if let Some(spec) = &f.spec {
            out = apply_filter(&out, spec);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img() -> RgbaImage {
        RgbaImage::from_fn(12, 12, |x, y| Rgba([(x * 20) as u8, (y * 20) as u8, ((x + y) * 9) as u8, 255]))
    }

    #[test]
    fn filters_leave_the_source_untouched_and_stack_skips_disabled() {
        let src = img();
        let copy = src.clone();
        let stack = vec![
            SmartFilter { name: "a".into(), enabled: true, spec: Some(FilterSpec::Gaussian { radius: 2.0 }) },
            SmartFilter { name: "b".into(), enabled: false, spec: Some(FilterSpec::HighPass { radius: 2.0 }) },
        ];
        let out = apply_filters(&src, &stack);
        assert_eq!(src, copy);
        assert_ne!(out, src);
        assert_eq!(out, apply_filter(&src, &FilterSpec::Gaussian { radius: 2.0 }));
    }

    #[test]
    fn frequency_parts_recombine_within_one_level() {
        let src = img();
        let low = apply_filter(&src, &FilterSpec::FrequencySeparation { radius: 3.0, part: FrequencyPart::Low });
        let high = apply_filter(&src, &FilterSpec::FrequencySeparation { radius: 3.0, part: FrequencyPart::High });
        let back = filters::recombine_frequency(&low, &high);
        for (a, b) in src.pixels().zip(back.pixels()) {
            for k in 0..3 {
                assert!(a[k].abs_diff(b[k]) <= 1);
            }
        }
    }

    #[test]
    fn styles_pad_and_export_css() {
        let src = img();
        let specs = [StyleSpec::DropShadow { dx: 2.0, dy: 2.0, blur: 4.0, color: [0.0, 0.0, 0.0, 0.5] }];
        let (out, pad) = render_styles(&src, &specs);
        assert_eq!(out.width(), src.width() + 2 * pad);
        assert!(styles_css(&specs).declarations().starts_with("box-shadow:"));
    }
}
