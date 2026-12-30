//! lamina-geom: Bezier path types and the auto-smooth spline solver.

pub use kurbo;

pub mod arrangement;
pub mod blend;
pub mod boolean;
pub mod codes;
pub mod edit;
pub mod fit;
pub mod grid;
pub mod warp;
pub mod insert;
pub mod pattern;
pub mod primitives;
pub mod sculpt;
pub mod stroke;
pub mod symbol;
pub mod trace;
pub mod width;

use kurbo::{BezPath, Point, Vec2};
use serde::{Deserialize, Serialize};

/// Distances below this are treated as degenerate (coincident points).
const EPS: f64 = 1e-9;

/// How the handles of an [`Anchor`] are managed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnchorMode {
    /// Handles are collinear and computed automatically.
    Smooth,
    /// Both handles are zero.
    Corner,
    /// Handles are set by the user and never recomputed by the solver.
    Independent,
}

/// A path anchor with handle offsets relative to `pos`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub pos: Point,
    pub mode: AnchorMode,
    pub handle_in: Vec2,
    pub handle_out: Vec2,
}

impl Anchor {
    pub fn new(pos: Point, mode: AnchorMode) -> Self {
        Self {
            pos,
            mode,
            handle_in: Vec2::ZERO,
            handle_out: Vec2::ZERO,
        }
    }

    pub fn smooth(pos: Point) -> Self {
        Self::new(pos, AnchorMode::Smooth)
    }

    pub fn corner(pos: Point) -> Self {
        Self::new(pos, AnchorMode::Corner)
    }
}

/// An ordered list of anchors, optionally closed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SubPath {
    pub anchors: Vec<Anchor>,
    pub closed: bool,
}

impl SubPath {
    pub fn new(anchors: Vec<Anchor>, closed: bool) -> Self {
        Self { anchors, closed }
    }
}

/// Auto-smooth spline solver (chord-scaled tangent rule, G1 continuity).
pub struct SplineSolver;

impl SplineSolver {
    /// Recompute handles of every anchor. Reference implementation.
    pub fn solve_all(path: &mut SubPath) {
        for i in 0..path.anchors.len() {
            Self::solve_anchor(path, i);
        }
    }

    /// Recompute handles of `idx` and its immediate neighbours.
    ///
    /// `idx` may be one past the end (for example after removing the last
    /// anchor); it is clamped. Anchors further away are untouched.
    pub fn update_around(path: &mut SubPath, idx: usize) {
        let n = path.anchors.len();
        if n == 0 {
            return;
        }
        let idx = idx.min(n - 1);
        let mut targets = Vec::with_capacity(3);
        if path.closed {
            targets.push((idx + n - 1) % n);
            targets.push(idx);
            targets.push((idx + 1) % n);
        } else {
            if idx > 0 {
                targets.push(idx - 1);
            }
            targets.push(idx);
            if idx + 1 < n {
                targets.push(idx + 1);
            }
        }
        targets.sort_unstable();
        targets.dedup();
        for i in targets {
            Self::solve_anchor(path, i);
        }
    }

    /// Convert a sub-path to a `BezPath`. Straight segments (both adjacent
    /// handles zero) become lines.
    pub fn to_bez_path(path: &SubPath) -> BezPath {
        to_bez_path(path)
    }

    fn solve_anchor(path: &mut SubPath, i: usize) {
        let n = path.anchors.len();
        let a = path.anchors[i];
        match a.mode {
            AnchorMode::Independent => {}
            AnchorMode::Corner => {
                path.anchors[i].handle_in = Vec2::ZERO;
                path.anchors[i].handle_out = Vec2::ZERO;
            }
            AnchorMode::Smooth => {
                let prev = if i > 0 {
                    Some(path.anchors[i - 1].pos)
                } else if path.closed && n > 1 {
                    Some(path.anchors[n - 1].pos)
                } else {
                    None
                };
                let next = if i + 1 < n {
                    Some(path.anchors[i + 1].pos)
                } else if path.closed && n > 1 {
                    Some(path.anchors[0].pos)
                } else {
                    None
                };
                let (hin, hout) = smooth_handles(a.pos, prev, next);
                path.anchors[i].handle_in = hin;
                path.anchors[i].handle_out = hout;
            }
        }
    }
}

/// Free-function form of [`SplineSolver::to_bez_path`].
pub fn to_bez_path(path: &SubPath) -> BezPath {
    let mut bp = BezPath::new();
    let n = path.anchors.len();
    if n == 0 {
        return bp;
    }
    bp.move_to(path.anchors[0].pos);
    let seg_count = if path.closed { n } else { n - 1 };
    for i in 0..seg_count {
        let a = &path.anchors[i];
        let b = &path.anchors[(i + 1) % n];
        if a.handle_out == Vec2::ZERO && b.handle_in == Vec2::ZERO {
            bp.line_to(b.pos);
        } else {
            bp.curve_to(a.pos + a.handle_out, b.pos + b.handle_in, b.pos);
        }
    }
    if path.closed && n > 1 {
        bp.close_path();
    }
    bp
}

/// Handles `(handle_in, handle_out)` for a Smooth anchor at `pos`.
fn smooth_handles(pos: Point, prev: Option<Point>, next: Option<Point>) -> (Vec2, Vec2) {
    let back = prev.map(|p| pos - p).and_then(unit_and_len);
    let fwd = next.map(|p| p - pos).and_then(unit_and_len);
    let (u1, d1) = back.unwrap_or((Vec2::ZERO, 0.0));
    let (u2, d2) = fwd.unwrap_or((Vec2::ZERO, 0.0));
    let sum = u1 + u2;
    let len = sum.hypot();
    if len.is_nan() || len <= EPS || !len.is_finite() {
        return (Vec2::ZERO, Vec2::ZERO);
    }
    let t = sum / len;
    (-t * (d1 / 3.0), t * (d2 / 3.0))
}

/// Unit direction and length of `v`, or `None` if degenerate or non-finite.
fn unit_and_len(v: Vec2) -> Option<(Vec2, f64)> {
    let d = v.hypot();
    if d > EPS && d.is_finite() {
        Some((v / d, d))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(ps: &[(f64, f64)], closed: bool) -> SubPath {
        SubPath::new(
            ps.iter().map(|&(x, y)| Anchor::smooth(Point::new(x, y))).collect(),
            closed,
        )
    }

    #[test]
    fn open_end_anchors_use_one_sided_rule() {
        let mut p = pts(&[(0.0, 0.0), (3.0, 0.0), (6.0, 3.0)], false);
        SplineSolver::solve_all(&mut p);
        assert_eq!(p.anchors[0].handle_in, Vec2::ZERO);
        assert_eq!(p.anchors[0].handle_out, Vec2::new(1.0, 0.0));
        assert_eq!(p.anchors[2].handle_out, Vec2::ZERO);
        assert!(p.anchors[2].handle_in.hypot() > 0.0);
    }

    #[test]
    fn interior_handles_are_collinear_and_opposed() {
        let mut p = pts(&[(0.0, 0.0), (4.0, 3.0), (10.0, 0.0)], false);
        SplineSolver::solve_all(&mut p);
        let a = p.anchors[1];
        assert!(a.handle_in.cross(a.handle_out).abs() < 1e-12);
        assert!(a.handle_in.dot(a.handle_out) < 0.0);
        assert!((a.handle_in.hypot() - 5.0 / 3.0).abs() < 1e-12);
        assert!((a.handle_out.hypot() - 6.708203932499369 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn corner_has_zero_handles_and_independent_is_kept() {
        let mut p = pts(&[(0.0, 0.0), (4.0, 3.0), (10.0, 0.0)], false);
        p.anchors[1].mode = AnchorMode::Corner;
        p.anchors[1].handle_in = Vec2::new(1.0, 1.0);
        p.anchors[0].mode = AnchorMode::Independent;
        p.anchors[0].handle_out = Vec2::new(0.5, 0.5);
        SplineSolver::solve_all(&mut p);
        assert_eq!(p.anchors[1].handle_in, Vec2::ZERO);
        assert_eq!(p.anchors[1].handle_out, Vec2::ZERO);
        assert_eq!(p.anchors[0].handle_out, Vec2::new(0.5, 0.5));
    }

    #[test]
    fn degenerate_inputs_stay_finite() {
        let mut p = pts(&[(1.0, 1.0), (1.0, 1.0), (1.0, 1.0)], true);
        SplineSolver::solve_all(&mut p);
        assert!(p.anchors.iter().all(|a| a.handle_in == Vec2::ZERO && a.handle_out == Vec2::ZERO));
        // Reversal (cusp) and tiny paths.
        let mut q = pts(&[(0.0, 0.0), (5.0, 0.0), (0.0, 0.0)], false);
        SplineSolver::solve_all(&mut q);
        assert!(q.anchors.iter().all(|a| a.handle_in.is_finite() && a.handle_out.is_finite()));
        let mut one = pts(&[(2.0, 2.0)], true);
        SplineSolver::solve_all(&mut one);
        let mut empty = SubPath::default();
        SplineSolver::solve_all(&mut empty);
        SplineSolver::update_around(&mut empty, 3);
    }

    #[test]
    fn closed_path_wraps() {
        let mut p = pts(&[(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)], true);
        SplineSolver::solve_all(&mut p);
        let a = p.anchors[0];
        assert!(a.handle_in.hypot() > 0.0 && a.handle_out.hypot() > 0.0);
        assert!(a.handle_in.cross(a.handle_out).abs() < 1e-12);
    }

    #[test]
    fn update_around_matches_solve_all_after_move() {
        let mut p = pts(&[(0.0, 0.0), (4.0, 3.0), (10.0, 0.0), (12.0, 5.0), (20.0, 1.0)], false);
        SplineSolver::solve_all(&mut p);
        p.anchors[2].pos = Point::new(9.0, -4.0);
        let mut full = p.clone();
        SplineSolver::solve_all(&mut full);
        SplineSolver::update_around(&mut p, 2);
        assert_eq!(p, full);
    }

    #[test]
    fn bez_path_lines_and_curves() {
        let mut p = pts(&[(0.0, 0.0), (4.0, 0.0)], false);
        p.anchors[0].mode = AnchorMode::Corner;
        p.anchors[1].mode = AnchorMode::Corner;
        let bp = SplineSolver::to_bez_path(&p);
        assert_eq!(bp.elements().len(), 2);
        let mut c = pts(&[(0.0, 0.0), (4.0, 3.0), (8.0, 0.0)], true);
        SplineSolver::solve_all(&mut c);
        let bp = to_bez_path(&c);
        // move + 3 segments + close
        assert_eq!(bp.elements().len(), 5);
        assert!(to_bez_path(&SubPath::default()).elements().is_empty());
    }
}
