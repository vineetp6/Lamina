//! WCAG 2.x contrast.

use crate::space::{oklch_to_rgb_in_gamut, rgb_to_oklch, srgb_to_linear, Oklch, Rgb};

/// WCAG relative luminance on linearised sRGB.
pub fn relative_luminance(c: Rgb) -> f64 {
    let c = c.clamped();
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

/// WCAG contrast ratio, symmetric, in `1.0..=21.0`.
pub fn contrast_ratio(fg: Rgb, bg: Rgb) -> f64 {
    let (a, b) = (relative_luminance(fg), relative_luminance(bg));
    let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

/// Moves `L` from `from_l` toward `end_l` as little as possible so the colour at (`c`, `h`)
/// meets `target` against `bg`. Returns `None` if even `end_l` does not meet it.
pub(crate) fn search_toward(from_l: f64, end_l: f64, c: f64, h: f64, bg: Rgb, target: f64, steps: u32) -> Option<Rgb> {
    let at = |l: f64| oklch_to_rgb_in_gamut(Oklch { l, c, h });
    let end = at(end_l);
    if contrast_ratio(end, bg) < target {
        return None;
    }
    let (mut lo, mut hi, mut best) = (from_l, end_l, end);
    for _ in 0..steps {
        let mid = 0.5 * (lo + hi);
        let cand = at(mid);
        if contrast_ratio(cand, bg) >= target {
            hi = mid;
            best = cand;
        } else {
            lo = mid;
        }
    }
    Some(best)
}

/// Suggests a colour with the hue of `fg` whose contrast against `bg` is at least `target`,
/// found by a binary search over OKLCH lightness at fixed hue and chroma. If the target is not
/// reachable, chroma is reduced step by step. Returns `None` if it is unreachable even for a
/// neutral. If `fg` already meets the target it is returned unchanged.
pub fn suggest_lightness(fg: Rgb, bg: Rgb, target: f64) -> Option<Rgb> {
    if contrast_ratio(fg, bg) >= target {
        return Some(fg);
    }
    let lch = rgb_to_oklch(fg);
    let mut best: Option<(f64, Rgb)> = None;
    for k in 0..=8 {
        let c = lch.c * (1.0 - f64::from(k) / 8.0);
        for end in [0.0, 1.0] {
            if let Some(rgb) = search_toward(lch.l, end, c, lch.h, bg, target, 24) {
                let moved = (rgb_to_oklch(rgb).l - lch.l).abs();
                if best.is_none_or(|(d, _)| moved < d) {
                    best = Some((moved, rgb));
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    best.map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_on_white_is_21() {
        assert!((contrast_ratio(Rgb::BLACK, Rgb::WHITE) - 21.0).abs() < 1e-9);
        assert!((contrast_ratio(Rgb::WHITE, Rgb::WHITE) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn suggestion_meets_target_and_keeps_hue() {
        let fg = Rgb::new(0.6, 0.7, 0.95);
        let s = suggest_lightness(fg, Rgb::WHITE, 4.5).expect("reachable");
        assert!(contrast_ratio(s, Rgb::WHITE) >= 4.5);
        assert!((rgb_to_oklch(s).h - rgb_to_oklch(fg).h).abs() < 2.0);
    }

    #[test]
    fn passing_colour_is_unchanged_and_impossible_target_is_none() {
        assert_eq!(suggest_lightness(Rgb::BLACK, Rgb::WHITE, 7.0), Some(Rgb::BLACK));
        assert_eq!(suggest_lightness(Rgb::new(0.5, 0.5, 0.5), Rgb::WHITE, 25.0), None);
    }
}
