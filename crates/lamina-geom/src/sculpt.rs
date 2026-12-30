//! Quick Pen editing operations: live preview segment, anchor mode toggle
//! and segment sculpting.

use kurbo::{CubicBez, ParamCurve, ParamCurveNearest, Point, Vec2};

use crate::{Anchor, AnchorMode, SplineSolver, SubPath};

/// Squared-length threshold below which a handle counts as zero.
const HANDLE_EPS: f64 = 1e-12;

/// Number of segments in `path` (closed paths have one more than open).
pub fn segment_count(path: &SubPath) -> usize {
    let n = path.anchors.len();
    if n < 2 {
        0
    } else if path.closed {
        n
    } else {
        n - 1
    }
}

/// The cubic for segment `seg`, running from anchor `seg` to anchor `seg + 1`
/// (wrapping for closed paths). Straight segments are returned as cubics with
/// control points on the chord.
pub fn segment_cubic(path: &SubPath, seg: usize) -> Option<CubicBez> {
    if seg >= segment_count(path) {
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

impl SplineSolver {
    /// Preview of the segment that would be created by placing a Smooth
    /// anchor at `cursor`. See [`SplineSolver::preview_segment_with_mode`].
    pub fn preview_segment(path: &SubPath, cursor: Point) -> (CubicBez, Option<(usize, Anchor)>) {
        Self::preview_segment_with_mode(path, cursor, AnchorMode::Smooth)
    }

    /// Preview segment from the last anchor to `cursor`, as if an anchor of
    /// `mode` were committed there.
    ///
    /// Returns the segment and the re-solved last anchor with its index
    /// (`None` when the path is empty, in which case the segment is a
    /// zero-length cubic at the cursor). The preview is computed by committing
    /// to a scratch copy with [`SplineSolver::commit_anchor`], so a real commit
    /// at the same cursor yields an identical segment (Req 6.4).
    pub fn preview_segment_with_mode(
        path: &SubPath,
        cursor: Point,
        mode: AnchorMode,
    ) -> (CubicBez, Option<(usize, Anchor)>) {
        if path.anchors.is_empty() {
            return (CubicBez::new(cursor, cursor, cursor, cursor), None);
        }
        let mut scratch = path.clone();
        scratch.closed = false;
        let last = scratch.anchors.len() - 1;
        Self::commit_anchor(&mut scratch, Anchor::new(cursor, mode));
        let seg = segment_cubic(&scratch, last).expect("scratch has at least two anchors");
        (seg, Some((last, scratch.anchors[last])))
    }

    /// Append `anchor` to the path and recompute handles locally.
    /// Returns the index of the new anchor.
    pub fn commit_anchor(path: &mut SubPath, anchor: Anchor) -> usize {
        path.anchors.push(Anchor {
            handle_in: Vec2::ZERO,
            handle_out: Vec2::ZERO,
            ..anchor
        });
        let idx = path.anchors.len() - 1;
        Self::update_around(path, idx);
        idx
    }

    /// Toggle anchor `idx` between Smooth and Corner and recompute handles.
    ///
    /// Smooth becomes Corner (zero handles). Corner and Independent become
    /// Smooth (auto-smooth rule). Returns the new mode, or `None` if `idx` is
    /// out of range.
    pub fn toggle_mode(path: &mut SubPath, idx: usize) -> Option<AnchorMode> {
        let a = path.anchors.get_mut(idx)?;
        let new_mode = match a.mode {
            AnchorMode::Smooth => AnchorMode::Corner,
            AnchorMode::Corner | AnchorMode::Independent => AnchorMode::Smooth,
        };
        a.mode = new_mode;
        Self::update_around(path, idx);
        Some(new_mode)
    }

    /// Nearest curve parameter on segment `seg` to `point`, with the squared
    /// distance. Used to pick the grab parameter for [`SplineSolver::sculpt`].
    pub fn nearest_on_segment(path: &SubPath, seg: usize, point: Point) -> Option<(f64, f64)> {
        let c = segment_cubic(path, seg)?;
        let n = c.nearest(point, 1e-9);
        Some((n.t, n.distance_sq))
    }

    /// Bend segment `seg` so that the curve at parameter `t` passes through
    /// `target`. Anchor positions never change.
    ///
    /// - A straight segment is first converted to a cubic with control points
    ///   at 1/3 and 2/3 of the chord (Req 8.6).
    /// - The control points move by `delta * w1` and `delta * w2` with
    ///   `w1 = b1 / (b1^2 + b2^2)` and `w2 = b2 / (b1^2 + b2^2)`, so
    ///   `B(t)` moves by exactly `delta`.
    /// - Endpoint anchors whose handles were moved become `Independent` so the
    ///   sculpted shape survives later local solves. Anchors that were Smooth
    ///   have their opposite handle rotated to stay collinear, keeping its
    ///   length (Req 8.3).
    ///
    /// Returns `false` (leaving the path untouched) for an invalid segment,
    /// `t` outside (0, 1) or a non-finite target.
    pub fn sculpt(path: &mut SubPath, seg: usize, t: f64, target: Point) -> bool {
        if seg >= segment_count(path)
            || t.is_nan()
            || t <= 0.0
            || t >= 1.0
            || !target.x.is_finite()
            || !target.y.is_finite()
        {
            return false;
        }
        let n = path.anchors.len();
        let (ia, ib) = (seg, (seg + 1) % n);
        let (a, b) = (path.anchors[ia], path.anchors[ib]);

        // Convert straight segments to a cubic.
        let (mut out, mut inn) = (a.handle_out, b.handle_in);
        if out.hypot2() < HANDLE_EPS && inn.hypot2() < HANDLE_EPS {
            let third = (b.pos - a.pos) / 3.0;
            out = third;
            inn = -third;
        }

        let cubic = CubicBez::new(a.pos, a.pos + out, b.pos + inn, b.pos);
        let delta = target - cubic.eval(t);
        let s = 1.0 - t;
        let b1 = 3.0 * t * s * s;
        let b2 = 3.0 * t * t * s;
        let denom = b1 * b1 + b2 * b2;
        let (new_out, new_in) = (out + delta * (b1 / denom), inn + delta * (b2 / denom));
        if !(new_out.is_finite() && new_in.is_finite()) {
            return false;
        }

        apply_handle(path, ia, HandleSide::Out, new_out);
        apply_handle(path, ib, HandleSide::In, new_in);
        true
    }
}

#[derive(Clone, Copy)]
enum HandleSide {
    In,
    Out,
}

/// Set one handle of an anchor, rotating the opposite handle if the anchor was
/// Smooth, and mark the anchor Independent so the result persists.
fn apply_handle(path: &mut SubPath, idx: usize, side: HandleSide, h: Vec2) {
    let a = &mut path.anchors[idx];
    let was_smooth = a.mode == AnchorMode::Smooth;
    match side {
        HandleSide::Out => {
            a.handle_out = h;
            if was_smooth {
                a.handle_in = opposite(a.handle_in, h);
            }
        }
        HandleSide::In => {
            a.handle_in = h;
            if was_smooth {
                a.handle_out = opposite(a.handle_out, h);
            }
        }
    }
    if a.mode != AnchorMode::Independent {
        a.mode = AnchorMode::Independent;
    }
}

/// Vector with the length of `old` pointing opposite to `moved`.
/// If `moved` is zero, `old` is kept.
fn opposite(old: Vec2, moved: Vec2) -> Vec2 {
    let m = moved.hypot();
    if m > 1e-9 && m.is_finite() {
        -moved * (old.hypot() / m)
    } else {
        old
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn smooth_path(ps: &[(f64, f64)]) -> SubPath {
        let mut p = SubPath::new(
            ps.iter().map(|&(x, y)| Anchor::smooth(Point::new(x, y))).collect(),
            false,
        );
        SplineSolver::solve_all(&mut p);
        p
    }

    #[test]
    fn preview_equals_committed_segment() {
        let mut p = smooth_path(&[(0.0, 0.0), (4.0, 3.0), (10.0, 0.0)]);
        let cursor = Point::new(13.0, 6.0);
        let (seg, adj) = SplineSolver::preview_segment(&p, cursor);
        let (idx, last) = adj.unwrap();
        assert_eq!(idx, 2);
        SplineSolver::commit_anchor(&mut p, Anchor::smooth(cursor));
        assert_eq!(segment_cubic(&p, 2).unwrap(), seg);
        assert_eq!(p.anchors[2], last);
    }

    #[test]
    fn preview_does_not_mutate_and_handles_empty_and_single() {
        let p = smooth_path(&[(0.0, 0.0)]);
        let before = p.clone();
        let (seg, adj) = SplineSolver::preview_segment(&p, Point::new(3.0, 0.0));
        assert_eq!(p, before);
        assert_eq!(seg.p0, Point::ZERO);
        assert_eq!(seg.p3, Point::new(3.0, 0.0));
        assert!(adj.is_some());
        let (z, none) = SplineSolver::preview_segment(&SubPath::default(), Point::new(1.0, 1.0));
        assert!(none.is_none());
        assert_eq!(z.p0, z.p3);
    }

    #[test]
    fn toggle_is_involution_for_smooth() {
        let mut p = smooth_path(&[(0.0, 0.0), (4.0, 3.0), (10.0, 0.0), (12.0, 7.0)]);
        let orig = p.clone();
        assert_eq!(SplineSolver::toggle_mode(&mut p, 1), Some(AnchorMode::Corner));
        assert_eq!(p.anchors[1].handle_in, Vec2::ZERO);
        assert_eq!(p.anchors[1].handle_out, Vec2::ZERO);
        assert_eq!(SplineSolver::toggle_mode(&mut p, 1), Some(AnchorMode::Smooth));
        assert_eq!(p, orig);
        assert_eq!(SplineSolver::toggle_mode(&mut p, 9), None);
    }

    #[test]
    fn sculpt_passes_through_target_and_keeps_anchors() {
        let mut p = smooth_path(&[(0.0, 0.0), (4.0, 3.0), (10.0, 0.0), (12.0, 7.0)]);
        let pos: Vec<_> = p.anchors.iter().map(|a| a.pos).collect();
        let target = Point::new(6.0, 8.0);
        assert!(SplineSolver::sculpt(&mut p, 1, 0.4, target));
        let c = segment_cubic(&p, 1).unwrap();
        assert!((c.eval(0.4) - target).hypot() < 1e-9);
        assert_eq!(pos, p.anchors.iter().map(|a| a.pos).collect::<Vec<_>>());
        for i in [1usize, 2] {
            let a = p.anchors[i];
            assert!(a.handle_in.cross(a.handle_out).abs() < 1e-9);
        }
    }

    #[test]
    fn sculpt_converts_straight_corner_segment() {
        let mut p = SubPath::new(
            vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(9.0, 0.0))],
            false,
        );
        let target = Point::new(4.5, 3.0);
        assert!(SplineSolver::sculpt(&mut p, 0, 0.5, target));
        let c = segment_cubic(&p, 0).unwrap();
        assert!((c.eval(0.5) - target).hypot() < 1e-9);
        assert_eq!(p.anchors[0].pos, Point::new(0.0, 0.0));
        // Handles survive a local solve because the anchors are Independent.
        SplineSolver::update_around(&mut p, 0);
        assert_eq!(segment_cubic(&p, 0).unwrap(), c);
    }

    #[test]
    fn sculpt_rejects_invalid_input() {
        let mut p = smooth_path(&[(0.0, 0.0), (4.0, 3.0)]);
        let before = p.clone();
        assert!(!SplineSolver::sculpt(&mut p, 1, 0.5, Point::new(1.0, 1.0)));
        assert!(!SplineSolver::sculpt(&mut p, 0, 0.0, Point::new(1.0, 1.0)));
        assert!(!SplineSolver::sculpt(&mut p, 0, 0.5, Point::new(f64::NAN, 1.0)));
        assert_eq!(p, before);
    }

    #[test]
    fn nearest_on_segment_finds_grab_parameter() {
        let p = smooth_path(&[(0.0, 0.0), (10.0, 0.0)]);
        let (t, d2) = SplineSolver::nearest_on_segment(&p, 0, Point::new(5.0, 2.0)).unwrap();
        assert!((t - 0.5).abs() < 1e-6 && (d2 - 4.0).abs() < 1e-6);
    }
}
