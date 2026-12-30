//! Distance redlines and measurement pins (Req 54.2).
//!
//! A redline is a line along one axis with a distance label. Between two boxes that are apart
//! on an axis there is one redline: the gap between the facing edges. When the boxes overlap
//! on an axis (one contains the other, or they cross) there are two: the offset between the
//! left (top) edges and the offset between the right (bottom) edges. Zero distances are left
//! out because there is nothing to draw.

use lamina_scene::kurbo::{Point, Rect};
use lamina_scene::{NodeId, SceneGraph};

use crate::geom::world_rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// The redline runs left to right and measures a horizontal distance.
    Horizontal,
    /// The redline runs top to bottom and measures a vertical distance.
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedlineKind {
    /// Empty space between two edges that face each other.
    Gap,
    /// Distance between two edges on the same side of boxes that overlap on this axis.
    Offset,
}

/// A measured distance. The line runs along `axis` from `from` to `to`, at coordinate `at` on
/// the other axis. `distance` is `to - from`, never negative.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Redline {
    pub axis: Axis,
    pub kind: RedlineKind,
    pub from: f64,
    pub to: f64,
    pub at: f64,
    pub distance: f64,
}

/// Redlines between the selected node and a target, with both boxes for drawing.
#[derive(Clone, Debug, PartialEq)]
pub struct Measurements {
    pub selected: Rect,
    pub target: NodeId,
    pub target_rect: Rect,
    pub redlines: Vec<Redline>,
}

/// A measurement pin between two arbitrary points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointPin {
    pub a: Point,
    pub b: Point,
    pub dx: f64,
    pub dy: f64,
    /// Straight-line distance.
    pub distance: f64,
    /// Direction from `a` to `b` in degrees, `0` pointing right and `90` pointing down.
    pub angle_deg: f64,
}

/// Pin between two points. Non-finite input gives `None`.
pub fn point_pin(a: Point, b: Point) -> Option<PointPin> {
    if ![a.x, a.y, b.x, b.y].iter().all(|v| v.is_finite()) {
        return None;
    }
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    Some(PointPin { a, b, dx, dy, distance: dx.hypot(dy), angle_deg: dy.atan2(dx).to_degrees() })
}

/// Midpoint of the overlap of `a0..a1` and `b0..b1`, or the middle of `a` when they are apart.
fn cross_coordinate(a0: f64, a1: f64, b0: f64, b1: f64) -> f64 {
    let (lo, hi) = (a0.max(b0), a1.min(b1));
    if lo <= hi {
        (lo + hi) / 2.0
    } else {
        (a0 + a1) / 2.0
    }
}

/// One axis: `a` is the selected span, `b` the target span. `at` is where the line sits on the
/// other axis.
fn along(axis: Axis, (a0, a1): (f64, f64), (b0, b1): (f64, f64), at: f64, out: &mut Vec<Redline>) {
    let mut push = |kind, from: f64, to: f64| {
        let distance = (to - from).abs();
        if distance > 1e-9 {
            out.push(Redline { axis, kind, from: from.min(to), to: from.max(to), at, distance });
        }
    };
    if a1 <= b0 {
        push(RedlineKind::Gap, a1, b0);
    } else if b1 <= a0 {
        push(RedlineKind::Gap, b1, a0);
    } else {
        push(RedlineKind::Offset, b0, a0);
        push(RedlineKind::Offset, a1, b1);
    }
}

/// Redlines between two boxes.
pub fn redlines(selected: Rect, other: Rect) -> Vec<Redline> {
    let mut out = Vec::new();
    let y = cross_coordinate(selected.y0, selected.y1, other.y0, other.y1);
    let x = cross_coordinate(selected.x0, selected.x1, other.x0, other.x1);
    along(Axis::Horizontal, (selected.x0, selected.x1), (other.x0, other.x1), y, &mut out);
    along(Axis::Vertical, (selected.y0, selected.y1), (other.y0, other.y1), x, &mut out);
    out
}

/// Measures `selected` against `hovered`, or against the parent of `hovered` when
/// `against_parent` is set or `hovered` is the selected node itself. Returns `None` when a node
/// is missing, has no box, or the target would be the scene root.
pub fn measure_nodes(g: &SceneGraph, selected: NodeId, hovered: NodeId, against_parent: bool) -> Option<Measurements> {
    let target = if against_parent || hovered == selected { g.get(hovered)?.parent? } else { hovered };
    if target == g.root() {
        return None;
    }
    let sel = world_rect(g, selected)?;
    let tgt = world_rect(g, target)?;
    Some(Measurements { selected: sel, target, target_rect: tgt, redlines: redlines(sel, tgt) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn horizontal(r: &[Redline]) -> Vec<(RedlineKind, f64, f64, f64)> {
        r.iter().filter(|l| l.axis == Axis::Horizontal).map(|l| (l.kind, l.from, l.to, l.distance)).collect()
    }

    #[test]
    fn separated_boxes_have_one_gap_per_axis() {
        let r = redlines(Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(30.0, 25.0, 50.0, 45.0));
        assert_eq!(r.len(), 2);
        assert_eq!(horizontal(&r), vec![(RedlineKind::Gap, 10.0, 30.0, 20.0)]);
        let v = r.iter().find(|l| l.axis == Axis::Vertical).unwrap();
        assert_eq!((v.kind, v.from, v.to, v.distance), (RedlineKind::Gap, 10.0, 25.0, 15.0));
    }

    #[test]
    fn target_to_the_left_measures_the_same_gap() {
        let r = redlines(Rect::new(30.0, 0.0, 40.0, 10.0), Rect::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(horizontal(&r), vec![(RedlineKind::Gap, 10.0, 30.0, 20.0)]);
    }

    #[test]
    fn contained_box_has_offsets_to_all_four_edges() {
        let r = redlines(Rect::new(10.0, 20.0, 30.0, 40.0), Rect::new(0.0, 0.0, 100.0, 80.0));
        assert!(r.iter().all(|l| l.kind == RedlineKind::Offset));
        let mut h: Vec<f64> = r.iter().filter(|l| l.axis == Axis::Horizontal).map(|l| l.distance).collect();
        h.sort_by(f64::total_cmp);
        assert_eq!(h, vec![10.0, 70.0]);
        let mut v: Vec<f64> = r.iter().filter(|l| l.axis == Axis::Vertical).map(|l| l.distance).collect();
        v.sort_by(f64::total_cmp);
        assert_eq!(v, vec![20.0, 40.0]);
    }

    #[test]
    fn flush_edges_have_no_redline() {
        let r = redlines(Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(0.0, 0.0, 10.0, 10.0));
        assert!(r.is_empty());
    }

    #[test]
    fn pin_reports_delta_distance_and_angle() {
        let p = point_pin(Point::new(0.0, 0.0), Point::new(3.0, 4.0)).unwrap();
        assert_eq!((p.dx, p.dy, p.distance), (3.0, 4.0, 5.0));
        assert!((p.angle_deg - 53.13010235415598).abs() < 1e-9);
        assert!(point_pin(Point::new(f64::NAN, 0.0), Point::ZERO).is_none());
    }
}
