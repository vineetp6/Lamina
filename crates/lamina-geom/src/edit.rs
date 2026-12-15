//! Anchor editing operations: align, delete-with-reconnect and simplify.

use crate::{to_bez_path, AnchorMode, SplineSolver, SubPath};
use kurbo::{ParamCurve, ParamCurveNearest, PathSeg};

/// Axis along which anchors are aligned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignAxis {
    /// Anchors end up on a common horizontal line (equal `y`).
    Horizontal,
    /// Anchors end up on a common vertical line (equal `x`).
    Vertical,
}

/// Result of [`delete_anchors`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteOutcome {
    /// Anchors were removed and neighbours reconnected.
    Updated,
    /// Fewer than two anchors would remain; the path is left unchanged and
    /// the owning Vector_Path Node must be deleted by the caller.
    RemovePath,
}

/// Align the anchors at `indices` along `axis`, onto the mean coordinate of
/// the selection. Out-of-range and duplicate indices are ignored. Handle
/// offsets are preserved for Independent anchors and re-solved otherwise.
/// Returns the coordinate used, or `None` if fewer than one valid anchor.
pub fn align_anchors(path: &mut SubPath, indices: &[usize], axis: AlignAxis) -> Option<f64> {
    let n = path.anchors.len();
    let mut idx: Vec<usize> = indices.iter().copied().filter(|&i| i < n).collect();
    idx.sort_unstable();
    idx.dedup();
    if idx.is_empty() {
        return None;
    }
    let coord = |i: usize| match axis {
        AlignAxis::Horizontal => path.anchors[i].pos.y,
        AlignAxis::Vertical => path.anchors[i].pos.x,
    };
    let target = idx.iter().map(|&i| coord(i)).sum::<f64>() / idx.len() as f64;
    if !target.is_finite() {
        return None;
    }
    for &i in &idx {
        match axis {
            AlignAxis::Horizontal => path.anchors[i].pos.y = target,
            AlignAxis::Vertical => path.anchors[i].pos.x = target,
        }
    }
    for &i in &idx {
        SplineSolver::update_around(path, i);
    }
    Some(target)
}

/// Delete the anchors at `indices` and reconnect their neighbours.
///
/// If fewer than two anchors would remain, the path is not modified and
/// [`DeleteOutcome::RemovePath`] is returned.
pub fn delete_anchors(path: &mut SubPath, indices: &[usize]) -> DeleteOutcome {
    let n = path.anchors.len();
    let mut idx: Vec<usize> = indices.iter().copied().filter(|&i| i < n).collect();
    idx.sort_unstable();
    idx.dedup();
    if idx.is_empty() {
        return DeleteOutcome::Updated;
    }
    if n - idx.len() < 2 {
        return DeleteOutcome::RemovePath;
    }
    for &i in idx.iter().rev() {
        path.anchors.remove(i);
    }
    // Re-solve around every join point (positions shifted by earlier removals).
    let m = path.anchors.len();
    let mut joins: Vec<usize> = idx
        .iter()
        .enumerate()
        .map(|(k, &i)| (i - k).min(m - 1))
        .collect();
    joins.dedup();
    for j in joins {
        SplineSolver::update_around(path, j);
    }
    DeleteOutcome::Updated
}

const SAMPLES_PER_SEG: usize = 32;

fn sample_segments(path: &SubPath) -> Vec<PathSeg> {
    to_bez_path(path).segments().collect()
}

/// One-sided max distance from points sampled on `from` to the curve `to`.
fn directed_deviation(from: &[PathSeg], to: &[PathSeg]) -> f64 {
    let mut worst: f64 = 0.0;
    for seg in from {
        for k in 0..=SAMPLES_PER_SEG {
            let p = seg.eval(k as f64 / SAMPLES_PER_SEG as f64);
            let mut best = f64::INFINITY;
            for other in to {
                let d = other.nearest(p, 1e-7).distance_sq;
                if d < best {
                    best = d;
                }
            }
            if best.is_finite() {
                worst = worst.max(best.sqrt());
            } else {
                return f64::INFINITY;
            }
        }
    }
    worst
}

/// Symmetric (Hausdorff) deviation between two paths, by dense sampling.
fn deviation(a: &[PathSeg], b: &[PathSeg]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return if a.is_empty() && b.is_empty() { 0.0 } else { f64::INFINITY };
    }
    directed_deviation(a, b).max(directed_deviation(b, a))
}

/// Remove redundant anchors so the result stays within `tolerance` (Hausdorff
/// distance) of the original curve.
///
/// Greedy: repeatedly removes the anchor whose removal deviates least from the
/// original, while that deviation is at most `tolerance`. End anchors of open
/// paths are always kept; closed paths keep at least three anchors. Each
/// candidate is measured against the original, so the bound does not
/// accumulate. A non-finite or negative tolerance returns the path unchanged.
pub fn simplify(path: &SubPath, tolerance: f64) -> SubPath {
    let mut current = path.clone();
    if !tolerance.is_finite() || tolerance < 0.0 {
        return current;
    }
    let min_anchors = if path.closed { 3 } else { 2 };
    let original = sample_segments(path);
    loop {
        let n = current.anchors.len();
        if n <= min_anchors {
            break;
        }
        let range = if current.closed { 0..n } else { 1..n - 1 };
        let mut best: Option<(f64, SubPath)> = None;
        for i in range {
            let mut cand = current.clone();
            cand.anchors.remove(i);
            let m = cand.anchors.len();
            // Neighbours of the removed anchor get fresh handles if auto-managed.
            for j in [(i + m - 1) % m, i % m] {
                if cand.anchors[j].mode == AnchorMode::Smooth {
                    SplineSolver::update_around(&mut cand, j);
                }
            }
            let dev = deviation(&original, &sample_segments(&cand));
            if dev <= tolerance && best.as_ref().is_none_or(|(d, _)| dev < *d) {
                best = Some((dev, cand));
            }
        }
        match best {
            Some((_, cand)) => current = cand,
            None => break,
        }
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Anchor;
    use kurbo::Point;

    fn path(ps: &[(f64, f64)], closed: bool) -> SubPath {
        let mut p = SubPath::new(
            ps.iter().map(|&(x, y)| Anchor::smooth(Point::new(x, y))).collect(),
            closed,
        );
        SplineSolver::solve_all(&mut p);
        p
    }

    #[test]
    fn align_horizontal_and_vertical() {
        let mut p = path(&[(0.0, 0.0), (4.0, 2.0), (8.0, 6.0), (12.0, 1.0)], false);
        let t = align_anchors(&mut p, &[1, 2, 2, 99], AlignAxis::Horizontal).unwrap();
        assert_eq!(t, 4.0);
        assert_eq!(p.anchors[1].pos.y, 4.0);
        assert_eq!(p.anchors[2].pos.y, 4.0);
        assert_eq!(p.anchors[0].pos.y, 0.0);
        align_anchors(&mut p, &[0, 3], AlignAxis::Vertical);
        assert_eq!(p.anchors[0].pos.x, 6.0);
        assert_eq!(p.anchors[3].pos.x, 6.0);
        assert!(align_anchors(&mut p, &[], AlignAxis::Vertical).is_none());
    }

    #[test]
    fn delete_reconnects_and_signals_removal() {
        let mut p = path(&[(0.0, 0.0), (4.0, 2.0), (8.0, 0.0), (12.0, 3.0)], false);
        assert_eq!(delete_anchors(&mut p, &[1]), DeleteOutcome::Updated);
        assert_eq!(p.anchors.len(), 3);
        let mut full = p.clone();
        SplineSolver::solve_all(&mut full);
        assert_eq!(p, full);

        let mut q = path(&[(0.0, 0.0), (4.0, 2.0), (8.0, 0.0)], false);
        let before = q.clone();
        assert_eq!(delete_anchors(&mut q, &[0, 1]), DeleteOutcome::RemovePath);
        assert_eq!(q, before);
        assert_eq!(delete_anchors(&mut q, &[0, 1, 2]), DeleteOutcome::RemovePath);
    }

    #[test]
    fn delete_multiple_and_last_anchor() {
        let mut p = path(&[(0.0, 0.0), (1.0, 2.0), (2.0, 0.0), (3.0, 2.0), (4.0, 0.0)], false);
        assert_eq!(delete_anchors(&mut p, &[4, 1, 2]), DeleteOutcome::Updated);
        assert_eq!(p.anchors.len(), 2);
        let mut full = p.clone();
        SplineSolver::solve_all(&mut full);
        assert_eq!(p, full);
    }

    #[test]
    fn simplify_removes_collinear_keeps_corners() {
        let mut p = path(&[(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (3.0, 0.0), (4.0, 0.0)], false);
        for a in &mut p.anchors {
            a.mode = AnchorMode::Corner;
        }
        SplineSolver::solve_all(&mut p);
        let s = simplify(&p, 0.01);
        assert_eq!(s.anchors.len(), 2);
        assert_eq!(s.anchors[0].pos, p.anchors[0].pos);
        assert_eq!(s.anchors[1].pos, p.anchors[4].pos);

        let mut z = path(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)], false);
        for a in &mut z.anchors {
            a.mode = AnchorMode::Corner;
        }
        SplineSolver::solve_all(&mut z);
        assert_eq!(simplify(&z, 0.5).anchors.len(), 3);
        assert_eq!(simplify(&z, f64::NAN), z);
    }

    #[test]
    fn simplify_respects_tolerance() {
        let p = path(
            &[(0.0, 0.0), (2.0, 0.3), (4.0, -0.2), (6.0, 0.25), (8.0, 0.0), (10.0, 5.0)],
            false,
        );
        let tol = 0.5;
        let s = simplify(&p, tol);
        assert!(s.anchors.len() < p.anchors.len());
        let dev = deviation(&sample_segments(&p), &sample_segments(&s));
        assert!(dev <= tol + 1e-9, "dev {dev}");
    }
}
