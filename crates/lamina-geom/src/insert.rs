//! On-path anchor insertion by de Casteljau subdivision, nearest-point
//! projection onto a segment, and healing delete.

use crate::{Anchor, AnchorMode, SubPath};
use kurbo::{CubicBez, ParamCurve, ParamCurveDeriv, Point, Vec2};

pub use crate::edit::{delete_anchors as healing_delete, DeleteOutcome};

/// Smallest and largest parameter accepted by [`insert_anchor_at`].
pub const T_MIN: f64 = 0.001;
pub const T_MAX: f64 = 0.999;

const SAMPLES: usize = 32;
const NEWTON_ITERS: usize = 16;
const NEWTON_TOL: f64 = 1e-6;

/// Errors from geometry edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeomError {
    /// The segment index does not exist in the path.
    SegmentOutOfRange,
    /// The parameter or a control point was not finite.
    NotFinite,
}

impl std::fmt::Display for GeomError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SegmentOutOfRange => write!(f, "segment index out of range"),
            Self::NotFinite => write!(f, "non-finite parameter or control point"),
        }
    }
}

impl std::error::Error for GeomError {}

fn seg_count(path: &SubPath) -> usize {
    let n = path.anchors.len();
    if n < 2 {
        0
    } else if path.closed {
        n
    } else {
        n - 1
    }
}

/// The cubic for segment `seg` (a straight segment has coincident handles).
fn segment_cubic(path: &SubPath, seg: usize) -> Option<CubicBez> {
    if seg >= seg_count(path) {
        return None;
    }
    let n = path.anchors.len();
    let a = &path.anchors[seg];
    let b = &path.anchors[(seg + 1) % n];
    Some(CubicBez::new(
        a.pos,
        a.pos + a.handle_out,
        b.pos + b.handle_in,
        b.pos,
    ))
}

/// Parameter `t` in `[0, 1]` of the point on segment `seg` nearest to `p`:
/// 32 coarse samples, then Newton refinement to 1e-6.
pub fn project_to_segment(path: &SubPath, seg: usize, p: Point) -> Result<f64, GeomError> {
    let c = segment_cubic(path, seg).ok_or(GeomError::SegmentOutOfRange)?;
    if !(p.x.is_finite() && p.y.is_finite()) {
        return Err(GeomError::NotFinite);
    }
    let dist2 = |t: f64| (c.eval(t) - p).hypot2();
    let mut best_t = 0.0;
    let mut best_d = f64::INFINITY;
    for i in 0..=SAMPLES {
        let t = i as f64 / SAMPLES as f64;
        let d = dist2(t);
        if d < best_d {
            best_d = d;
            best_t = t;
        }
    }
    let d1 = c.deriv();
    let d2 = d1.deriv();
    let mut t = best_t;
    for _ in 0..NEWTON_ITERS {
        let diff = c.eval(t) - p;
        let v = d1.eval(t).to_vec2();
        let a = d2.eval(t).to_vec2();
        let f = diff.dot(v);
        let fp = v.dot(v) + diff.dot(a);
        if fp.abs() < 1e-12 {
            break;
        }
        let nt = (t - f / fp).clamp(0.0, 1.0);
        let moved = (nt - t).abs();
        // Only accept steps that do not increase the distance.
        if dist2(nt) <= dist2(t) {
            t = nt;
        } else {
            break;
        }
        if moved < NEWTON_TOL * 1e-3 {
            break;
        }
    }
    Ok(if dist2(t) <= best_d { t } else { best_t })
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    a + (b - a) * t
}

/// Insert an anchor into segment `seg` at parameter `t` by de Casteljau
/// subdivision. `t` is clamped to `[0.001, 0.999]`. Returns the index of the
/// new anchor.
///
/// The outline is unchanged. The new anchor is `Independent` with handles
/// `R0 - S` and `R1 - S`. Neighbour anchors whose handles had to change are
/// set to `Independent` so a later solve cannot move them. A straight
/// segment becomes two straight segments (the new anchor has zero handles).
pub fn insert_anchor_at(path: &mut SubPath, seg: usize, t: f64) -> Result<usize, GeomError> {
    if !t.is_finite() {
        return Err(GeomError::NotFinite);
    }
    let c = segment_cubic(path, seg).ok_or(GeomError::SegmentOutOfRange)?;
    let t = t.clamp(T_MIN, T_MAX);
    let n = path.anchors.len();
    let bi = (seg + 1) % n;
    let straight = path.anchors[seg].handle_out == Vec2::ZERO
        && path.anchors[bi].handle_in == Vec2::ZERO;

    let new_anchor = if straight {
        Anchor {
            pos: lerp(c.p0, c.p3, t),
            mode: AnchorMode::Independent,
            handle_in: Vec2::ZERO,
            handle_out: Vec2::ZERO,
        }
    } else {
        let q0 = lerp(c.p0, c.p1, t);
        let q1 = lerp(c.p1, c.p2, t);
        let q2 = lerp(c.p2, c.p3, t);
        let r0 = lerp(q0, q1, t);
        let r1 = lerp(q1, q2, t);
        let s = lerp(r0, r1, t);
        path.anchors[seg].handle_out = q0 - c.p0;
        path.anchors[seg].mode = AnchorMode::Independent;
        path.anchors[bi].handle_in = q2 - c.p3;
        path.anchors[bi].mode = AnchorMode::Independent;
        Anchor {
            pos: s,
            mode: AnchorMode::Independent,
            handle_in: r0 - s,
            handle_out: r1 - s,
        }
    };
    // For the closing segment of a closed path (bi == 0) append at the end.
    let at = seg + 1;
    path.anchors.insert(at, new_anchor);
    Ok(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SplineSolver;
    use kurbo::ParamCurveNearest;

    fn curved() -> SubPath {
        let mut p = SubPath::new(
            vec![
                Anchor::smooth(Point::new(0.0, 0.0)),
                Anchor::smooth(Point::new(40.0, 30.0)),
                Anchor::smooth(Point::new(100.0, 0.0)),
            ],
            false,
        );
        SplineSolver::solve_all(&mut p);
        p
    }

    #[test]
    fn subdivision_preserves_curve() {
        let orig = curved();
        let before = segment_cubic(&orig, 1).unwrap();
        let mut p = orig.clone();
        let i = insert_anchor_at(&mut p, 1, 0.37).unwrap();
        assert_eq!(i, 2);
        assert_eq!(p.anchors.len(), 4);
        for seg in [1, 2] {
            let c = segment_cubic(&p, seg).unwrap();
            for k in 0..=20 {
                let pt = c.eval(k as f64 / 20.0);
                assert!(before.nearest(pt, 1e-9).distance_sq.sqrt() < 1e-3);
            }
        }
        assert!(before.nearest(p.anchors[2].pos, 1e-9).distance_sq < 1e-12);
    }

    #[test]
    fn straight_segment_stays_straight_and_t_is_clamped() {
        let mut p = SubPath::new(
            vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(10.0, 0.0))],
            false,
        );
        let i = insert_anchor_at(&mut p, 0, 0.5).unwrap();
        assert_eq!(p.anchors[i].pos, Point::new(5.0, 0.0));
        assert_eq!(p.anchors[i].handle_in, Vec2::ZERO);
        assert_eq!(p.anchors[i].handle_out, Vec2::ZERO);
        let j = insert_anchor_at(&mut p, 0, -3.0).unwrap();
        assert!((p.anchors[j].pos.x - 0.005).abs() < 1e-12);
    }

    #[test]
    fn closing_segment_and_errors() {
        let mut p = curved();
        p.closed = true;
        SplineSolver::solve_all(&mut p);
        assert_eq!(insert_anchor_at(&mut p, 2, 0.5), Ok(3));
        assert_eq!(p.anchors.len(), 4);
        assert_eq!(insert_anchor_at(&mut p, 9, 0.5), Err(GeomError::SegmentOutOfRange));
        assert_eq!(insert_anchor_at(&mut p, 0, f64::NAN), Err(GeomError::NotFinite));
    }

    #[test]
    fn projection_finds_nearest_t() {
        let p = curved();
        let c = segment_cubic(&p, 0).unwrap();
        let target = c.eval(0.6);
        let t = project_to_segment(&p, 0, target + Vec2::new(0.0, 0.0)).unwrap();
        assert!((t - 0.6).abs() < 1e-5);
        assert_eq!(project_to_segment(&p, 5, target), Err(GeomError::SegmentOutOfRange));
    }

    #[test]
    fn healing_delete_reconnects() {
        let mut p = curved();
        assert_eq!(healing_delete(&mut p, &[1]), DeleteOutcome::Updated);
        assert_eq!(p.anchors.len(), 2);
        let mut q = p.clone();
        assert_eq!(healing_delete(&mut q, &[0]), DeleteOutcome::RemovePath);
    }
}
