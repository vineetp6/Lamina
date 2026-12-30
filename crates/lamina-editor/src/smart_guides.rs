//! Smart guides: edge, centre and equal-spacing detection while moving Nodes, guide-aware
//! snapping, and Alt distance measurements (Req 3.1 to 3.5, 34.4).

use kurbo::{Point, Rect, Vec2};
use lamina_scene::{NodeId, NodeKind, SceneGraph};

use crate::select::node_bounds;
use crate::snap::{Guide, Snapper};

/// Tolerance for treating two floating point positions as the same line.
const EPS: f64 = 1e-9;

/// A line of alignment between the moving bounds and another Node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SmartGuide {
    /// True for a vertical line (constant x), false for a horizontal line (constant y).
    pub vertical: bool,
    /// World x of a vertical line or world y of a horizontal line.
    pub position: f64,
    /// Extent along the line.
    pub start: f64,
    pub end: f64,
}

/// An equal-gap indicator: each segment is a gap along the axis, drawn at `cross`.
#[derive(Clone, Debug, PartialEq)]
pub struct SpacingIndicator {
    /// True when gaps are measured along x (segments are horizontal).
    pub horizontal: bool,
    /// Gap size in world units (mean of the segments).
    pub gap: f64,
    /// World coordinate on the other axis where the segments are drawn.
    pub cross: f64,
    /// `(from, to)` along the measured axis.
    pub segments: Vec<(f64, f64)>,
}

/// Guides and spacing indicators for one moving rectangle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SmartGuideSet {
    pub guides: Vec<SmartGuide>,
    pub spacing: Vec<SpacingIndicator>,
}

/// A distance between two Nodes, drawn from `from` to `to` (Req 3.5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measurement {
    pub from: Point,
    pub to: Point,
    pub distance: f64,
}

fn xs(r: Rect) -> [f64; 3] {
    [r.x0, (r.x0 + r.x1) * 0.5, r.x1]
}

fn swap(r: Rect) -> Rect {
    Rect::new(r.y0, r.x0, r.y1, r.x1)
}

/// Alignment lines on the x axis: every edge or centre of `moving` within `threshold` of an
/// edge or centre of an `others` rectangle. Also returns the signed shift to the closest match.
fn align_x(moving: Rect, others: &[Rect], threshold: f64) -> (Vec<SmartGuide>, Option<f64>) {
    let mut out: Vec<SmartGuide> = Vec::new();
    let mut shift: Option<f64> = None;
    for o in others {
        for ov in xs(*o) {
            for mv in xs(moving) {
                let diff = ov - mv;
                if diff.abs() <= threshold {
                    if shift.is_none_or(|s| diff.abs() < s.abs()) {
                        shift = Some(diff);
                    }
                    let (start, end) = (moving.y0.min(o.y0), moving.y1.max(o.y1));
                    match out.iter_mut().find(|g| (g.position - ov).abs() <= EPS) {
                        Some(g) => {
                            g.start = g.start.min(start);
                            g.end = g.end.max(end);
                        }
                        None => out.push(SmartGuide { vertical: true, position: ov, start, end }),
                    }
                }
            }
        }
    }
    (out, shift)
}

/// Equal gaps along x between `moving` and Nodes that share its vertical range. Returns the
/// indicators and the signed shift that would make the gaps exactly equal.
fn spacing_x(moving: Rect, others: &[Rect], threshold: f64) -> (Vec<SpacingIndicator>, Option<f64>) {
    let overlapping: Vec<Rect> = others.iter().copied().filter(|o| o.y0 < moving.y1 && o.y1 > moving.y0).collect();
    let left: Vec<Rect> = overlapping.iter().copied().filter(|o| o.x1 <= moving.x0 + EPS).collect();
    let right: Vec<Rect> = overlapping.iter().copied().filter(|o| o.x0 >= moving.x1 - EPS).collect();
    let nearest_left = |from: f64| left.iter().copied().filter(|o| o.x1 <= from + EPS).max_by(|a, b| a.x1.total_cmp(&b.x1));
    let nearest_right = |from: f64| right.iter().copied().filter(|o| o.x0 >= from - EPS).min_by(|a, b| a.x0.total_cmp(&b.x0));
    let cross = (moving.y0 + moving.y1) * 0.5;

    let mut out = Vec::new();
    let mut shift: Option<f64> = None;
    let mut note = |s: f64| {
        if shift.is_none_or(|c| s.abs() < c.abs()) {
            shift = Some(s);
        }
    };
    let mut push = |segments: Vec<(f64, f64)>| {
        let gap = segments.iter().map(|(a, b)| b - a).sum::<f64>() / segments.len() as f64;
        out.push(SpacingIndicator { horizontal: true, gap, cross, segments });
    };

    let l1 = nearest_left(moving.x0);
    let r1 = nearest_right(moving.x1);
    // Moving sits between two Nodes with equal gaps.
    if let (Some(l), Some(r)) = (l1, r1) {
        let (gl, gr) = (moving.x0 - l.x1, r.x0 - moving.x1);
        if (gl - gr).abs() <= threshold {
            note((gr - gl) * 0.5);
            push(vec![(l.x1, moving.x0), (moving.x1, r.x0)]);
        }
    }
    // Moving continues a row of two Nodes on its left.
    if let Some(l) = l1 {
        if let Some(l2) = nearest_left(l.x0) {
            let (gap, g) = (moving.x0 - l.x1, l.x0 - l2.x1);
            if (gap - g).abs() <= threshold && l2.x1 <= l.x0 {
                note(g - gap);
                push(vec![(l2.x1, l.x0), (l.x1, moving.x0)]);
            }
        }
    }
    // Moving continues a row of two Nodes on its right.
    if let Some(r) = r1 {
        if let Some(r2) = nearest_right(r.x1) {
            let (gap, g) = (r.x0 - moving.x1, r2.x0 - r.x1);
            if (gap - g).abs() <= threshold && r2.x0 >= r.x1 {
                note(gap - g);
                push(vec![(moving.x1, r.x0), (r.x1, r2.x0)]);
            }
        }
    }
    (out, shift)
}

/// Detects alignment guides and equal-spacing indicators for `moving` against `others`,
/// using `threshold` in world units (Req 3.1, 3.2, 34.4).
pub fn detect(moving: Rect, others: &[Rect], threshold: f64) -> SmartGuideSet {
    if !(threshold.is_finite() && threshold >= 0.0) {
        return SmartGuideSet::default();
    }
    let swapped: Vec<Rect> = others.iter().copied().map(swap).collect();
    let mut set = SmartGuideSet::default();
    set.guides.extend(align_x(moving, others, threshold).0);
    set.guides.extend(align_x(swap(moving), &swapped, threshold).0.into_iter().map(|g| SmartGuide { vertical: false, ..g }));
    set.spacing.extend(spacing_x(moving, others, threshold).0);
    set.spacing.extend(
        spacing_x(swap(moving), &swapped, threshold)
            .0
            .into_iter()
            .map(|s| SpacingIndicator { horizontal: false, ..s }),
    );
    set
}

/// Distances from `a` to `b`: the gap on each axis where they are apart, and the edge offsets
/// where they overlap (Req 3.5). Zero-length distances are omitted.
pub fn measure(a: Rect, b: Rect) -> Vec<Measurement> {
    let mut out = Vec::new();
    axis_measure(a, b, &mut out);
    let mut flipped = Vec::new();
    axis_measure(swap(a), swap(b), &mut flipped);
    out.extend(flipped.into_iter().map(|m| Measurement {
        from: Point::new(m.from.y, m.from.x),
        to: Point::new(m.to.y, m.to.x),
        distance: m.distance,
    }));
    out
}

fn axis_measure(a: Rect, b: Rect, out: &mut Vec<Measurement>) {
    // Row on which the measurement is drawn: the middle of the shared vertical range, or the
    // centre of `a` when the rectangles do not share one.
    let (lo, hi) = (a.y0.max(b.y0), a.y1.min(b.y1));
    let y = if lo < hi { (lo + hi) * 0.5 } else { (a.y0 + a.y1) * 0.5 };
    let mut add = |x0: f64, x1: f64| {
        let d = (x1 - x0).abs();
        if d > EPS {
            out.push(Measurement { from: Point::new(x0, y), to: Point::new(x1, y), distance: d });
        }
    };
    if b.x0 >= a.x1 {
        add(a.x1, b.x0);
    } else if b.x1 <= a.x0 {
        add(b.x1, a.x0);
    } else {
        add(a.x0, b.x0);
        add(a.x1, b.x1);
    }
}

/// Everything the Select tool needs to snap a move: the user's guides, the other Nodes'
/// bounds and the snapper settings (Req 3.3, 3.4).
#[derive(Clone, Debug, Default)]
pub struct SmartSnapContext {
    pub guides: Vec<Guide>,
    pub others: Vec<Rect>,
    pub snapper: Snapper,
}

impl SmartSnapContext {
    /// Shift to add to `moving` so it aligns with the closest guide, Node alignment or equal
    /// gap within 6 screen pixels at `zoom`. Zero when the snapper is disabled.
    pub fn move_correction(&self, moving: Rect, zoom: f64) -> Vec2 {
        if !self.snapper.settings.enabled || (!zoom.is_finite() || zoom <= 0.0) {
            return Vec2::ZERO;
        }
        let thr = Snapper::threshold_world(zoom);
        let swapped: Vec<Rect> = self.others.iter().copied().map(swap).collect();
        let mut dx = nearest_guide_shift(&self.snapper, true, xs(moving), &self.guides, thr);
        let mut dy = nearest_guide_shift(&self.snapper, false, xs(swap(moving)), &self.guides, thr);
        let better = |cur: &mut Option<f64>, c: Option<f64>| {
            if let Some(c) = c {
                if cur.is_none_or(|v| c.abs() < v.abs()) {
                    *cur = Some(c);
                }
            }
        };
        better(&mut dx, align_x(moving, &self.others, thr).1);
        better(&mut dx, spacing_x(moving, &self.others, thr).1);
        better(&mut dy, align_x(swap(moving), &swapped, thr).1);
        better(&mut dy, spacing_x(swap(moving), &swapped, thr).1);
        Vec2::new(dx.unwrap_or(0.0), dy.unwrap_or(0.0))
    }
}

fn nearest_guide_shift(snapper: &Snapper, vertical: bool, values: [f64; 3], guides: &[Guide], thr: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    for v in values {
        if let Some(t) = snapper.snap_to_guides(vertical, v, guides, thr) {
            let d = t - v;
            if best.is_none_or(|b| d.abs() < b.abs()) {
                best = Some(d);
            }
        }
    }
    best
}

/// Bounds of every visible vector Node that is not part of `selection`, as snap targets.
pub fn snap_candidates(g: &SceneGraph, selection: &[NodeId]) -> Vec<Rect> {
    g.iter()
        .filter(|n| matches!(n.kind, NodeKind::VectorPath { .. }))
        .filter(|n| !selection.iter().any(|s| g.is_ancestor_or_self(*s, n.id)))
        .filter(|n| {
            let mut cur = Some(n.id);
            while let Some(id) = cur {
                match g.get(id) {
                    Some(x) if x.visible => cur = x.parent,
                    Some(_) => return false,
                    None => break,
                }
            }
            true
        })
        .filter_map(|n| node_bounds(g, n.id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x0: f64, y0: f64, x1: f64, y1: f64) -> Rect {
        Rect::new(x0, y0, x1, y1)
    }

    #[test]
    fn reports_edge_and_centre_alignment_within_threshold() {
        let set = detect(r(0.0, 0.0, 10.0, 10.0), &[r(30.0, 20.0, 40.0, 30.0)], 1.0);
        // Nothing within 1 unit.
        assert!(set.guides.is_empty());
        // Left edges differ by 0.5 and centres by 0.5.
        let set = detect(r(0.5, 0.0, 10.5, 10.0), &[r(0.0, 20.0, 10.0, 30.0)], 1.0);
        let xs: Vec<f64> = set.guides.iter().filter(|g| g.vertical).map(|g| g.position).collect();
        assert_eq!(xs.len(), 3);
        assert!(set.guides.iter().all(|g| !g.vertical || (g.start, g.end) == (0.0, 30.0)));
    }

    #[test]
    fn threshold_is_inclusive() {
        let set = detect(r(6.0, 0.0, 16.0, 10.0), &[r(0.0, 100.0, 10.0, 110.0)], 6.0);
        assert!(set.guides.iter().any(|g| g.vertical && g.position == 0.0));
        let set = detect(r(6.5, 0.0, 16.5, 10.0), &[r(0.0, 100.0, 10.0, 110.0)], 6.0);
        assert!(!set.guides.iter().any(|g| g.vertical && g.position == 0.0));
    }

    #[test]
    fn detects_equal_spacing_between_two_neighbours() {
        let others = [r(0.0, 0.0, 10.0, 10.0), r(40.0, 0.0, 50.0, 10.0)];
        let set = detect(r(20.0, 0.0, 30.0, 10.0), &others, 0.5);
        assert!(set.spacing.iter().any(|s| s.horizontal && s.segments == vec![(10.0, 20.0), (30.0, 40.0)]));
        let off = detect(r(25.0, 0.0, 35.0, 10.0), &others, 0.5);
        assert!(off.spacing.is_empty());
    }

    #[test]
    fn detects_spacing_continuing_a_row() {
        let others = [r(0.0, 0.0, 10.0, 10.0), r(20.0, 0.0, 30.0, 10.0)];
        let set = detect(r(40.0, 0.0, 50.0, 10.0), &others, 0.5);
        assert_eq!(set.spacing.len(), 1);
        assert_eq!(set.spacing[0].gap, 10.0);
    }

    #[test]
    fn move_correction_snaps_to_guide_and_to_nodes() {
        let ctx = SmartSnapContext {
            guides: vec![Guide::Vertical(100.0)],
            others: vec![r(0.0, 50.0, 10.0, 60.0)],
            snapper: Snapper::default(),
        };
        // Zoom 1: 6 world units. Right edge 2 left of the guide; top edge 3 above `others` top.
        let d = ctx.move_correction(r(88.0, 47.0, 98.0, 57.0), 1.0);
        assert_eq!(d, Vec2::new(2.0, -2.0));
        // Far from everything: no correction.
        assert_eq!(ctx.move_correction(r(300.0, 300.0, 310.0, 310.0), 1.0), Vec2::ZERO);
    }

    #[test]
    fn disabled_snapper_gives_no_correction() {
        let mut ctx = SmartSnapContext { guides: vec![Guide::Vertical(0.0)], ..Default::default() };
        ctx.snapper.settings.enabled = false;
        assert_eq!(ctx.move_correction(r(1.0, 1.0, 5.0, 5.0), 1.0), Vec2::ZERO);
    }

    #[test]
    fn measures_gap_and_overlap_offsets() {
        let m = measure(r(0.0, 0.0, 10.0, 10.0), r(30.0, 0.0, 40.0, 10.0));
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].distance, 20.0);
        let m = measure(r(0.0, 0.0, 10.0, 10.0), r(2.0, 20.0, 9.0, 30.0));
        let d: Vec<f64> = m.iter().map(|m| m.distance).collect();
        assert_eq!(d, vec![2.0, 1.0, 10.0]);
    }
}
