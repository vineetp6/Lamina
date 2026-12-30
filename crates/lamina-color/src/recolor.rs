//! Recolor: harmony wheel moves in OKLCH with an optional contrast lock.

use serde::{Deserialize, Serialize};

use crate::contrast::{contrast_ratio, search_toward};
use crate::space::{oklch_to_rgb_in_gamut, rgb_to_oklch, Oklch, Rgb};

/// Maximum binary search steps used by the contrast lock (design: Colour system).
pub const MAX_LOCK_STEPS: u32 = 20;
const MAX_PASSES: usize = 4;

/// A move of the whole palette on the harmony wheel. Every colour is moved by the same amounts,
/// so hue relationships inside the palette are preserved.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HarmonyMove {
    /// Hue rotation in degrees.
    pub hue_delta: f64,
    /// Multiplier on OKLCH chroma (`1.0` keeps it).
    pub chroma_scale: f64,
    /// Added to OKLCH lightness.
    pub lightness_delta: f64,
}

impl HarmonyMove {
    pub const IDENTITY: HarmonyMove = HarmonyMove { hue_delta: 0.0, chroma_scale: 1.0, lightness_delta: 0.0 };

    pub fn rotate(hue_delta: f64) -> Self {
        Self { hue_delta, ..Self::IDENTITY }
    }

    fn apply(&self, c: Rgb) -> Rgb {
        if *self == Self::IDENTITY {
            return c;
        }
        let lch = rgb_to_oklch(c);
        oklch_to_rgb_in_gamut(Oklch {
            l: (lch.l + self.lightness_delta).clamp(0.0, 1.0),
            c: (lch.c * self.chroma_scale).max(0.0),
            h: (lch.h + self.hue_delta).rem_euclid(360.0),
        })
    }
}

/// A colour pair whose contrast ratio must not drop below its original value. `fg` is the colour
/// the lock may adjust; `bg` is held. Both are indices into the palette passed to
/// [`recolor_palette`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContrastPair {
    pub fg: usize,
    pub bg: usize,
}

/// Classic harmony rules, as hue offsets from a base hue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Harmony {
    Complementary,
    SplitComplementary,
    Analogous,
    Triadic,
    Tetradic,
}

/// Hues (degrees, `0..360`) of a harmony rule around `base_hue`.
pub fn harmony_hues(rule: Harmony, base_hue: f64) -> Vec<f64> {
    let offsets: &[f64] = match rule {
        Harmony::Complementary => &[0.0, 180.0],
        Harmony::SplitComplementary => &[0.0, 150.0, 210.0],
        Harmony::Analogous => &[-30.0, 0.0, 30.0],
        Harmony::Triadic => &[0.0, 120.0, 240.0],
        Harmony::Tetradic => &[0.0, 90.0, 180.0, 270.0],
    };
    offsets.iter().map(|o| (base_hue + o).rem_euclid(360.0)).collect()
}

/// The distinct colours of `palette` in first-seen order (the list shown by the Recolor tool).
pub fn unique_colors(palette: &[Rgb]) -> Vec<Rgb> {
    let mut out: Vec<Rgb> = Vec::new();
    for c in palette {
        if !out.contains(c) {
            out.push(*c);
        }
    }
    out
}

/// Lets `fg` move in OKLCH lightness (fixed hue and chroma) until its contrast against `bg` is
/// at least `target`, using at most [`MAX_LOCK_STEPS`] binary search steps. If the target is
/// unreachable the more contrasting lightness extreme is returned.
fn lock_pair(fg: Rgb, bg: Rgb, target: f64) -> Rgb {
    if contrast_ratio(fg, bg) >= target {
        return fg;
    }
    let lch = rgb_to_oklch(fg);
    let mut best: Option<(f64, Rgb)> = None;
    for end in [0.0, 1.0] {
        if let Some(c) = search_toward(lch.l, end, lch.c, lch.h, bg, target, MAX_LOCK_STEPS) {
            let moved = (rgb_to_oklch(c).l - lch.l).abs();
            if best.is_none_or(|(d, _)| moved < d) {
                best = Some((moved, c));
            }
        }
    }
    if let Some((_, c)) = best {
        return c;
    }
    let dark = oklch_to_rgb_in_gamut(Oklch { l: 0.0, ..lch });
    let light = oklch_to_rgb_in_gamut(Oklch { l: 1.0, ..lch });
    if contrast_ratio(dark, bg) >= contrast_ratio(light, bg) {
        dark
    } else {
        light
    }
}

/// Remaps `palette` by `mv`. Equal input colours always give equal output colours. For each
/// pair in `lock`, the result keeps the pair's contrast ratio at or above its original value, or
/// as close as achievable by changing only `fg`'s lightness. Returns one colour per input colour.
pub fn recolor_palette(palette: &[Rgb], mv: HarmonyMove, lock: &[ContrastPair]) -> Vec<Rgb> {
    let unique = unique_colors(palette);
    let index = |c: &Rgb| unique.iter().position(|u| u == c).unwrap_or(0);
    let mut mapped: Vec<Rgb> = unique.iter().map(|c| mv.apply(*c)).collect();

    let pairs: Vec<(usize, usize, f64)> = lock
        .iter()
        .filter_map(|p| {
            let (a, b) = (palette.get(p.fg)?, palette.get(p.bg)?);
            let (fu, bu) = (index(a), index(b));
            (fu != bu).then(|| (fu, bu, contrast_ratio(*a, *b)))
        })
        .collect();
    for _ in 0..MAX_PASSES {
        let mut changed = false;
        for &(f, b, target) in &pairs {
            if contrast_ratio(mapped[f], mapped[b]) < target {
                mapped[f] = lock_pair(mapped[f], mapped[b], target);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    palette.iter().map(|c| mapped[index(c)]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_move_changes_nothing() {
        let p = [Rgb::new(0.1, 0.4, 0.8), Rgb::new(0.9, 0.2, 0.2)];
        assert_eq!(recolor_palette(&p, HarmonyMove::IDENTITY, &[]), p);
    }

    #[test]
    fn rotation_moves_hue_and_equal_colours_stay_equal() {
        let a = Rgb::new(0.8, 0.2, 0.2);
        let p = [a, Rgb::new(0.2, 0.2, 0.8), a];
        let out = recolor_palette(&p, HarmonyMove::rotate(120.0), &[]);
        assert_eq!(out[0], out[2]);
        let dh = (rgb_to_oklch(out[0]).h - rgb_to_oklch(a).h).rem_euclid(360.0);
        assert!((dh - 120.0).abs() < 3.0, "{dh}");
    }

    #[test]
    fn contrast_lock_keeps_original_ratio() {
        let fg = Rgb::new(0.1, 0.1, 0.5);
        let bg = Rgb::new(0.95, 0.95, 0.85);
        let orig = contrast_ratio(fg, bg);
        let mv = HarmonyMove { hue_delta: 90.0, chroma_scale: 1.0, lightness_delta: 0.6 };
        let unlocked = recolor_palette(&[fg, bg], mv, &[]);
        assert!(contrast_ratio(unlocked[0], unlocked[1]) < orig);
        let locked = recolor_palette(&[fg, bg], mv, &[ContrastPair { fg: 0, bg: 1 }]);
        assert!(contrast_ratio(locked[0], locked[1]) >= orig);
    }

    #[test]
    fn harmony_rules() {
        assert_eq!(harmony_hues(Harmony::Complementary, 200.0), vec![200.0, 20.0]);
        assert_eq!(harmony_hues(Harmony::Triadic, 0.0).len(), 3);
    }
}
