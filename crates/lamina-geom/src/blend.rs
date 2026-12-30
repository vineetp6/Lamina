//! Blend tool geometry (Req 16): interpolation between paths.
//!
//! Paths with different anchor counts are first resampled to the same count by splitting the
//! longest segments with de Casteljau subdivision, which does not change the outline. The start
//! anchor (and direction) of the second path is then chosen to minimise the summed distance
//! between matching anchors, and anchors, handles, widths and colours are interpolated linearly.

use kurbo::{Point, Vec2};
use serde::{Deserialize, Serialize};

use crate::{Anchor, AnchorMode, SubPath};

/// Most intermediate steps one blend may create.
pub const MAX_STEPS: u32 = 1000;
/// Most anchors a resampled path may have.
pub const MAX_ANCHORS: usize = 10_000;

/// How the intermediate steps are distributed between two sources (Req 16.2, spacing).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendSpacing {
    /// Equal parameter steps `k / (steps + 1)`.
    #[default]
    Even,
    /// Steps bunch up near the first source.
    EaseIn,
    /// Steps bunch up near the last source.
    EaseOut,
    /// Steps bunch up near both sources.
    EaseInOut,
}

impl BlendSpacing {
    /// Maps an even parameter `s` in `[0, 1]` to the spaced parameter. `0` and `1` are fixed.
    pub fn apply(self, s: f64) -> f64 {
        match self {
            Self::Even => s,
            Self::EaseIn => s * s,
            Self::EaseOut => 1.0 - (1.0 - s) * (1.0 - s),
            Self::EaseInOut => s * s * (3.0 - 2.0 * s),
        }
    }
}

/// Interpolation parameters of the `steps` intermediate paths: `spacing(k / (steps + 1))`.
pub fn step_params(steps: u32, spacing: BlendSpacing) -> Vec<f64> {
    let n = f64::from(steps) + 1.0;
    (1..=steps).map(|k| spacing.apply(f64::from(k) / n)).collect()
}

pub fn lerp(a: f64, b: f64, s: f64) -> f64 {
    a + (b - a) * s
}

fn srgb_to_linear(c: f32) -> f64 {
    let c = f64::from(c);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f64) -> f32 {
    let c = c.clamp(0.0, 1.0);
    let v = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    v as f32
}

/// Interpolates two sRGB colours (`[r, g, b, a]`) in linear light. Alpha is interpolated as is.
pub fn lerp_color_linear(a: [f32; 4], b: [f32; 4], s: f64) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for i in 0..3 {
        out[i] = linear_to_srgb(lerp(srgb_to_linear(a[i]), srgb_to_linear(b[i]), s));
    }
    out[3] = lerp(f64::from(a[3]), f64::from(b[3]), s) as f32;
    out
}

fn segment_count(sp: &SubPath) -> usize {
    let n = sp.anchors.len();
    if n < 2 {
        0
    } else if sp.closed {
        n
    } else {
        n - 1
    }
}

/// Control points of the segment leaving anchor `i`.
fn segment(sp: &SubPath, i: usize) -> [Point; 4] {
    let a = &sp.anchors[i];
    let b = &sp.anchors[(i + 1) % sp.anchors.len()];
    [a.pos, a.pos + a.handle_out, b.pos + b.handle_in, b.pos]
}

fn polygon_length(p: &[Point; 4]) -> f64 {
    (p[1] - p[0]).hypot() + (p[2] - p[1]).hypot() + (p[3] - p[2]).hypot()
}

/// Splits the longest segment at `t = 0.5` (de Casteljau). The outline does not change. Returns
/// false when the path has no segment to split.
pub fn split_longest(sp: &mut SubPath) -> bool {
    let segs = segment_count(sp);
    if segs == 0 {
        return false;
    }
    let mut best = 0;
    let mut best_len = -1.0;
    for i in 0..segs {
        let l = polygon_length(&segment(sp, i));
        if l > best_len {
            best_len = l;
            best = i;
        }
    }
    let [p0, p1, p2, p3] = segment(sp, best);
    let q0 = p0.midpoint(p1);
    let q1 = p1.midpoint(p2);
    let q2 = p2.midpoint(p3);
    let r0 = q0.midpoint(q1);
    let r1 = q1.midpoint(q2);
    let s = r0.midpoint(r1);
    let next = (best + 1) % sp.anchors.len();
    {
        let a = &mut sp.anchors[best];
        a.handle_out = q0 - p0;
        a.mode = AnchorMode::Independent;
    }
    {
        let b = &mut sp.anchors[next];
        b.handle_in = q2 - p3;
        b.mode = AnchorMode::Independent;
    }
    let mid = Anchor { pos: s, mode: AnchorMode::Independent, handle_in: r0 - s, handle_out: r1 - s };
    sp.anchors.insert(best + 1, mid);
    true
}

/// `sp` with `count` anchors: segments are split until the count is reached. Paths that already
/// have `count` or more anchors are returned unchanged. A path without segments repeats its
/// last anchor.
pub fn resample(sp: &SubPath, count: usize) -> SubPath {
    let count = count.min(MAX_ANCHORS);
    let mut out = sp.clone();
    while out.anchors.len() < count {
        if !split_longest(&mut out) {
            let Some(last) = out.anchors.last().copied() else { break };
            out.anchors.push(Anchor { handle_in: Vec2::ZERO, handle_out: Vec2::ZERO, ..last });
        }
    }
    out
}

fn reversed(sp: &SubPath) -> SubPath {
    let anchors = sp
        .anchors
        .iter()
        .rev()
        .map(|a| Anchor { handle_in: a.handle_out, handle_out: a.handle_in, ..*a })
        .collect();
    SubPath::new(anchors, sp.closed)
}

fn rotated(sp: &SubPath, k: usize) -> SubPath {
    let mut anchors = sp.anchors.clone();
    anchors.rotate_left(k);
    SubPath::new(anchors, sp.closed)
}

fn distance_sum(a: &SubPath, b: &SubPath) -> f64 {
    a.anchors.iter().zip(&b.anchors).map(|(x, y)| (x.pos - y.pos).hypot()).sum()
}

/// `b` with its start anchor and direction chosen so the summed distance to the anchors of `a`
/// is smallest. Both paths must have the same anchor count. Open paths are only reversed.
pub fn align(a: &SubPath, b: &SubPath) -> SubPath {
    let n = b.anchors.len();
    if n == 0 || a.anchors.len() != n {
        return b.clone();
    }
    let rev = reversed(b);
    let mut best = b.clone();
    let mut best_cost = distance_sum(a, b);
    let shifts = if b.closed { n } else { 1 };
    for cand in [b, &rev] {
        for k in 0..shifts {
            let c = if k == 0 { cand.clone() } else { rotated(cand, k) };
            let cost = distance_sum(a, &c);
            if cost < best_cost - 1e-12 {
                best_cost = cost;
                best = c;
            }
        }
    }
    best
}

/// Both paths with the same anchor count (the larger of the two) and `b` aligned to `a`. If one
/// path is closed and the other is open, both are treated as open.
pub fn match_pair(a: &SubPath, b: &SubPath) -> (SubPath, SubPath) {
    let mut a = a.clone();
    let mut b = b.clone();
    if a.closed != b.closed {
        a.closed = false;
        b.closed = false;
    }
    let n = a.anchors.len().max(b.anchors.len());
    let a = resample(&a, n);
    let b = resample(&b, n);
    let b = align(&a, &b);
    (a, b)
}

/// Linear interpolation of two paths with the same anchor count and closure.
pub fn interpolate(a: &SubPath, b: &SubPath, s: f64) -> SubPath {
    let anchors = a
        .anchors
        .iter()
        .zip(&b.anchors)
        .map(|(x, y)| Anchor {
            pos: x.pos.lerp(y.pos, s),
            mode: if x.mode == y.mode { x.mode } else { AnchorMode::Independent },
            handle_in: x.handle_in.lerp(y.handle_in, s),
            handle_out: x.handle_out.lerp(y.handle_out, s),
        })
        .collect();
    SubPath::new(anchors, a.closed && b.closed)
}

/// The `steps` intermediate paths between `a` and `b` with even spacing.
pub fn blend(a: &SubPath, b: &SubPath, steps: u32) -> Vec<SubPath> {
    blend_spaced(a, b, steps, BlendSpacing::Even)
}

/// The `steps` intermediate paths between `a` and `b`. Interpolating at `0` gives `a` and at `1`
/// gives `b`, both with the matched anchor count.
pub fn blend_spaced(a: &SubPath, b: &SubPath, steps: u32, spacing: BlendSpacing) -> Vec<SubPath> {
    let steps = steps.min(MAX_STEPS);
    let (ma, mb) = match_pair(a, b);
    step_params(steps, spacing).into_iter().map(|s| interpolate(&ma, &mb, s)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{ParamCurve, ParamCurveNearest};

    fn poly(pts: &[(f64, f64)], closed: bool) -> SubPath {
        SubPath::new(pts.iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect(), closed)
    }

    fn curve(sp: &SubPath) -> Vec<kurbo::CubicBez> {
        (0..segment_count(sp))
            .map(|i| {
                let p = segment(sp, i);
                kurbo::CubicBez::new(p[0], p[1], p[2], p[3])
            })
            .collect()
    }

    /// Largest distance from sampled points of `a` to the outline of `b`.
    fn deviation(a: &SubPath, b: &SubPath) -> f64 {
        let cb = curve(b);
        curve(a)
            .iter()
            .flat_map(|c| (0..=20).map(move |i| c.eval(f64::from(i) / 20.0)))
            .map(|p| cb.iter().map(|c| c.nearest(p, 1e-9).distance_sq).fold(f64::INFINITY, f64::min).sqrt())
            .fold(0.0, f64::max)
    }

    #[test]
    fn resampling_reaches_the_count_without_changing_the_outline() {
        let mut a = poly(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)], false);
        a.anchors[1].handle_in = Vec2::new(-3.0, 4.0);
        a.anchors[1].handle_out = Vec2::new(2.0, -1.0);
        a.anchors[1].mode = AnchorMode::Independent;
        let r = resample(&a, 9);
        assert_eq!(r.anchors.len(), 9);
        assert!(deviation(&r, &a) < 1e-6 && deviation(&a, &r) < 1e-6);
        assert_eq!(resample(&a, 2).anchors.len(), 3);
        let closed = poly(&[(0.0, 0.0), (4.0, 0.0), (4.0, 4.0)], true);
        let r = resample(&closed, 7);
        assert_eq!(r.anchors.len(), 7);
        assert!(deviation(&r, &closed) < 1e-6);
    }

    #[test]
    fn blend_makes_the_requested_steps_and_endpoints_match_the_sources() {
        let a = poly(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], true);
        let b = poly(&[(20.0, 0.0), (30.0, 0.0), (25.0, 12.0)], true);
        let mid = blend(&a, &b, 3);
        assert_eq!(mid.len(), 3);
        let (ma, mb) = match_pair(&a, &b);
        assert_eq!(ma.anchors.len(), mb.anchors.len());
        assert!(mid.iter().all(|p| p.anchors.len() == ma.anchors.len()));
        assert!(deviation(&interpolate(&ma, &mb, 0.0), &ma) < 1e-9);
        assert!(deviation(&interpolate(&ma, &mb, 1.0), &mb) < 1e-9);
        assert!(deviation(&ma, &a) < 1e-9 && deviation(&mb, &b) < 1e-9);
        // Halfway between mirrored squares sits halfway between them.
        let c = poly(&[(20.0, 0.0), (30.0, 0.0), (30.0, 10.0), (20.0, 10.0)], true);
        let halfway = blend(&a, &c, 1);
        assert!((halfway[0].anchors[0].pos - Point::new(10.0, 0.0)).hypot() < 1e-9);
        assert!(blend(&a, &b, 0).is_empty());
    }

    #[test]
    fn alignment_picks_the_closest_start_and_direction() {
        let a = poly(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], true);
        // Same square, started at another corner and wound the other way.
        let b = poly(&[(10.0, 10.0), (10.0, 0.0), (0.0, 0.0), (0.0, 10.0)], true);
        let al = align(&a, &b);
        assert!(distance_sum(&a, &al) < 1e-9);
    }

    #[test]
    fn spacing_keeps_endpoints_and_orders_steps() {
        for s in [BlendSpacing::Even, BlendSpacing::EaseIn, BlendSpacing::EaseOut, BlendSpacing::EaseInOut] {
            assert_eq!((s.apply(0.0), s.apply(1.0)), (0.0, 1.0));
            let p = step_params(4, s);
            assert_eq!(p.len(), 4);
            assert!(p.windows(2).all(|w| w[0] < w[1]) && p.iter().all(|v| *v > 0.0 && *v < 1.0));
        }
    }

    #[test]
    fn colours_blend_in_linear_light() {
        let mid = lerp_color_linear([0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0], 0.5);
        // Linear 0.5 is about 0.735 in sRGB, brighter than the naive 0.5.
        assert!((mid[0] - 0.735_35).abs() < 1e-3 && mid[3] == 1.0);
        assert_eq!(lerp_color_linear([0.2, 0.4, 0.6, 0.5], [0.9, 0.1, 0.3, 1.0], 0.0)[1], 0.4);
        let end = lerp_color_linear([0.2, 0.4, 0.6, 0.5], [0.9, 0.1, 0.3, 1.0], 1.0);
        assert!((end[0] - 0.9).abs() < 1e-5 && (end[3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn degenerate_inputs_do_not_panic() {
        let empty = SubPath::new(vec![], false);
        let one = poly(&[(1.0, 1.0)], false);
        assert_eq!(blend(&empty, &one, 2).len(), 2);
        assert_eq!(resample(&one, 4).anchors.len(), 4);
        assert_eq!(blend(&one, &one, 5000).len(), MAX_STEPS as usize);
    }
}
