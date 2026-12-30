//! Easing curves (Req 47): cubic Bezier and damped springs.
//!
//! [`ease`] maps a normalised time in `0..=1` to progress. Every curve starts at 0 and ends
//! at exactly 1. Bezier curves with control y values inside `0..=1` are monotone. Springs can
//! overshoot, which is what a spring looks like.

use lamina_scene::Easing;

/// A cubic Bezier from (0,0) to (1,1) with control points (x1,y1) and (x2,y2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubicBezier {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

impl CubicBezier {
    pub const EASE: CubicBezier = CubicBezier { x1: 0.25, y1: 0.1, x2: 0.25, y2: 1.0 };
    pub const EASE_IN: CubicBezier = CubicBezier { x1: 0.42, y1: 0.0, x2: 1.0, y2: 1.0 };
    pub const EASE_OUT: CubicBezier = CubicBezier { x1: 0.0, y1: 0.0, x2: 0.58, y2: 1.0 };
    pub const EASE_IN_OUT: CubicBezier = CubicBezier { x1: 0.42, y1: 0.0, x2: 0.58, y2: 1.0 };
    pub const LINEAR: CubicBezier = CubicBezier { x1: 0.0, y1: 0.0, x2: 1.0, y2: 1.0 };

    /// Control x values are clamped to `0..=1` so x(t) stays monotone. Non-finite inputs
    /// become 0 (x) or 0 (y).
    pub fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        let cx = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        let cy = |v: f64| if v.is_finite() { v } else { 0.0 };
        Self { x1: cx(x1), y1: cy(y1), x2: cx(x2), y2: cy(y2) }
    }

    fn coord(a: f64, b: f64, t: f64) -> f64 {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    }

    fn dx(&self, t: f64) -> f64 {
        let u = 1.0 - t;
        3.0 * u * u * self.x1 + 6.0 * u * t * (self.x2 - self.x1) + 3.0 * t * t * (1.0 - self.x2)
    }

    /// Progress at normalised time `x`. `f(0) = 0` and `f(1) = 1`.
    pub fn at(&self, x: f64) -> f64 {
        if !x.is_finite() || x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        // Newton iteration on x(t) = x.
        let mut t = x;
        let mut solved = false;
        for _ in 0..8 {
            let err = Self::coord(self.x1, self.x2, t) - x;
            if err.abs() < 1e-9 {
                solved = true;
                break;
            }
            let d = self.dx(t);
            if d.abs() < 1e-7 {
                break;
            }
            t -= err / d;
            if !(0.0..=1.0).contains(&t) {
                break;
            }
        }
        if !solved {
            // Bisection: x(t) is monotone because the control xs are in 0..=1.
            let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
            t = x;
            for _ in 0..64 {
                let v = Self::coord(self.x1, self.x2, t);
                if (v - x).abs() < 1e-9 {
                    break;
                }
                if v < x {
                    lo = t;
                } else {
                    hi = t;
                }
                t = 0.5 * (lo + hi);
            }
        }
        Self::coord(self.y1, self.y2, t)
    }
}

/// A damped harmonic oscillator released from rest, moving from 0 toward 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    mass: f64,
    stiffness: f64,
    damping: f64,
}

/// How a spring damps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Damping {
    Under,
    Critical,
    Over,
}

/// The remaining distance at which a spring counts as settled.
pub const SETTLE_EPSILON: f64 = 0.001;

impl Spring {
    /// Non-finite or non-positive mass and stiffness fall back to 1 and 100. Negative or
    /// non-finite damping becomes 0 (an undamped spring never settles; see [`Spring::settle_time`]).
    pub fn new(mass: f64, stiffness: f64, damping: f64) -> Self {
        let pos = |v: f64, d: f64| if v.is_finite() && v > 0.0 { v } else { d };
        let damping = if damping.is_finite() && damping > 0.0 { damping } else { 0.0 };
        Self { mass: pos(mass, 1.0), stiffness: pos(stiffness, 100.0), damping }
    }

    /// Natural angular frequency in rad/s.
    fn omega(&self) -> f64 {
        (self.stiffness / self.mass).sqrt()
    }

    /// Damping ratio.
    fn zeta(&self) -> f64 {
        self.damping / (2.0 * (self.stiffness * self.mass).sqrt())
    }

    pub fn damping_kind(&self) -> Damping {
        let z = self.zeta();
        if (z - 1.0).abs() < 1e-9 {
            Damping::Critical
        } else if z < 1.0 {
            Damping::Under
        } else {
            Damping::Over
        }
    }

    /// Position at `t` seconds. Starts at 0 and approaches 1.
    pub fn value(&self, t: f64) -> f64 {
        if !t.is_finite() || t <= 0.0 {
            return 0.0;
        }
        let (w, z) = (self.omega(), self.zeta());
        match self.damping_kind() {
            Damping::Under => {
                let wd = w * (1.0 - z * z).sqrt();
                let decay = (-z * w * t).exp();
                1.0 - decay * ((wd * t).cos() + (z * w / wd) * (wd * t).sin())
            }
            Damping::Critical => 1.0 - (-w * t).exp() * (1.0 + w * t),
            Damping::Over => {
                let r = (z * z - 1.0).sqrt();
                let s1 = -w * (z - r);
                let s2 = -w * (z + r);
                1.0 - (s2 * (s1 * t).exp() - s1 * (s2 * t).exp()) / (s2 - s1)
            }
        }
    }

    /// Seconds until the position stays within [`SETTLE_EPSILON`] of 1. `None` for an
    /// undamped spring, which never settles.
    pub fn settle_time(&self) -> Option<f64> {
        let (w, z) = (self.omega(), self.zeta());
        if z <= 0.0 {
            return None;
        }
        match self.damping_kind() {
            Damping::Under => {
                // The error is bounded by an exponential envelope with amplitude 1/sqrt(1-z^2).
                let amp = 1.0 / (1.0 - z * z).sqrt();
                Some(((amp / SETTLE_EPSILON).ln() / (z * w)).max(0.0))
            }
            Damping::Critical | Damping::Over => {
                // The error decreases monotonically, so bisect for the crossing.
                let mut hi = 1.0 / w;
                while (1.0 - self.value(hi)).abs() > SETTLE_EPSILON && hi < 1e6 {
                    hi *= 2.0;
                }
                let mut lo = 0.0;
                for _ in 0..60 {
                    let mid = 0.5 * (lo + hi);
                    if (1.0 - self.value(mid)).abs() > SETTLE_EPSILON {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                Some(hi)
            }
        }
    }

    /// Settle time in milliseconds, rounded up and capped at 60 s. Undamped springs get the cap.
    pub fn settle_ms(&self) -> u32 {
        const CAP_MS: f64 = 60_000.0;
        self.settle_time().map_or(CAP_MS, |s| (s * 1000.0).ceil().min(CAP_MS)) as u32
    }
}

/// Progress for normalised time `t`. Springs run over their settle time, so `t = 1` is the
/// moment the spring settles. Output at `t >= 1` is exactly 1 and at `t <= 0` exactly 0.
pub fn ease(e: &Easing, t: f64) -> f64 {
    if !t.is_finite() || t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    match *e {
        Easing::Linear => t,
        Easing::Ease => CubicBezier::EASE.at(t),
        Easing::EaseIn => CubicBezier::EASE_IN.at(t),
        Easing::EaseOut => CubicBezier::EASE_OUT.at(t),
        Easing::EaseInOut => CubicBezier::EASE_IN_OUT.at(t),
        Easing::CubicBezier { x1, y1, x2, y2 } => CubicBezier::new(x1, y1, x2, y2).at(t),
        Easing::Spring { mass, stiffness, damping } => {
            let s = Spring::new(mass, stiffness, damping);
            let total = f64::from(s.settle_ms()) / 1000.0;
            s.value(t * total)
        }
    }
}

/// How long a transition with this easing runs: springs use their settle time, everything
/// else the configured duration.
pub fn effective_duration_ms(e: &Easing, duration_ms: u32) -> u32 {
    match *e {
        Easing::Spring { mass, stiffness, damping } => Spring::new(mass, stiffness, damping).settle_ms(),
        _ => duration_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presets() -> Vec<Easing> {
        vec![
            Easing::Linear,
            Easing::Ease,
            Easing::EaseIn,
            Easing::EaseOut,
            Easing::EaseInOut,
            Easing::CubicBezier { x1: 0.9, y1: 0.0, x2: 0.1, y2: 1.0 },
            Easing::CubicBezier { x1: 5.0, y1: 0.2, x2: -3.0, y2: 0.8 },
        ]
    }

    #[test]
    fn endpoints_are_exact() {
        let mut all = presets();
        all.push(Easing::Spring { mass: 1.0, stiffness: 170.0, damping: 26.0 });
        for e in all {
            assert_eq!(ease(&e, 0.0), 0.0, "{e:?}");
            assert_eq!(ease(&e, 1.0), 1.0, "{e:?}");
            assert_eq!(ease(&e, -1.0), 0.0);
            assert_eq!(ease(&e, 2.0), 1.0);
        }
    }

    #[test]
    fn bezier_presets_are_monotone() {
        for e in presets() {
            let mut prev = 0.0;
            for i in 0..=1000 {
                let v = ease(&e, f64::from(i) / 1000.0);
                assert!(v >= prev - 1e-9, "{e:?} dropped at {i}: {v} < {prev}");
                prev = v;
            }
        }
    }

    #[test]
    fn linear_is_identity_and_ease_in_out_is_symmetric() {
        assert!((ease(&Easing::Linear, 0.3) - 0.3).abs() < 1e-12);
        assert!((CubicBezier::LINEAR.at(0.3) - 0.3).abs() < 1e-6);
        let v = ease(&Easing::EaseInOut, 0.5);
        assert!((v - 0.5).abs() < 1e-6);
        assert!(ease(&Easing::EaseIn, 0.5) < 0.5);
        assert!(ease(&Easing::EaseOut, 0.5) > 0.5);
    }

    #[test]
    fn bezier_clamps_control_x() {
        assert_eq!(CubicBezier::new(5.0, 0.2, -3.0, 0.8), CubicBezier::new(1.0, 0.2, 0.0, 0.8));
    }

    #[test]
    fn spring_damping_forms() {
        // omega = 10 rad/s, critical damping = 2 * sqrt(k*m) = 20.
        assert_eq!(Spring::new(1.0, 100.0, 5.0).damping_kind(), Damping::Under);
        assert_eq!(Spring::new(1.0, 100.0, 20.0).damping_kind(), Damping::Critical);
        assert_eq!(Spring::new(1.0, 100.0, 40.0).damping_kind(), Damping::Over);
        for c in [5.0, 20.0, 40.0] {
            let s = Spring::new(1.0, 100.0, c);
            assert_eq!(s.value(0.0), 0.0);
            assert!((s.value(100.0) - 1.0).abs() < 1e-9);
            // Zero initial velocity: the first step is much smaller than linear growth.
            assert!(s.value(1e-4) < 1e-4);
            let settle = s.settle_time().unwrap();
            for k in 0..50 {
                let t = settle + f64::from(k) * 0.05;
                assert!((s.value(t) - 1.0).abs() <= SETTLE_EPSILON * 1.01, "c={c} t={t}");
            }
        }
    }

    #[test]
    fn underdamped_overshoots_and_others_do_not() {
        let max = |c: f64| (0..2000).map(|i| Spring::new(1.0, 100.0, c).value(f64::from(i) * 0.001)).fold(0.0, f64::max);
        assert!(max(5.0) > 1.0);
        assert!(max(20.0) <= 1.0 + 1e-12);
        assert!(max(40.0) <= 1.0 + 1e-12);
    }

    #[test]
    fn critical_closed_form_matches_known_value() {
        // 1 - e^{-wt}(1 + wt) at wt = 1.
        let s = Spring::new(1.0, 100.0, 20.0);
        let expected = 1.0 - (-1.0_f64).exp() * 2.0;
        assert!((s.value(0.1) - expected).abs() < 1e-12);
    }

    #[test]
    fn undamped_spring_never_settles_and_duration_is_capped() {
        let s = Spring::new(1.0, 100.0, 0.0);
        assert_eq!(s.settle_time(), None);
        assert_eq!(s.settle_ms(), 60_000);
        assert_eq!(effective_duration_ms(&Easing::Linear, 250), 250);
        let e = Easing::Spring { mass: 1.0, stiffness: 100.0, damping: 20.0 };
        assert!(effective_duration_ms(&e, 250) > 0);
    }
}
