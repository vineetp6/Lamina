//! Primitive shape generators (rectangle, rounded rectangle, ellipse,
//! polygon, star, line) and Shift-constraint helpers.

use crate::{Anchor, AnchorMode, SubPath};
use kurbo::{Point, Rect, Vec2};
use std::f64::consts::{FRAC_PI_4, PI, TAU};

/// Cubic Bezier circle-arc constant for a quarter circle.
pub const ARC_K: f64 = 0.552_284_749_8;

fn corner_anchors(points: impl IntoIterator<Item = Point>) -> Vec<Anchor> {
    points.into_iter().map(Anchor::corner).collect()
}

fn curve_anchor(pos: Point, handle_in: Vec2, handle_out: Vec2) -> Anchor {
    Anchor {
        pos,
        mode: AnchorMode::Independent,
        handle_in,
        handle_out,
    }
}

/// Closed rectangle with four Corner anchors, clockwise from the top-left.
pub fn rectangle(rect: Rect) -> SubPath {
    let r = rect.abs();
    SubPath::new(
        corner_anchors([
            Point::new(r.x0, r.y0),
            Point::new(r.x1, r.y0),
            Point::new(r.x1, r.y1),
            Point::new(r.x0, r.y1),
        ]),
        true,
    )
}

/// Radius clamped to `[0, min(w, h) / 2]`. Non-finite or negative input gives 0.
pub fn clamp_corner_radius(radius: f64, rect: Rect) -> f64 {
    let max = rect.width().abs().min(rect.height().abs()) / 2.0;
    if radius.is_finite() && radius > 0.0 {
        radius.min(max)
    } else {
        0.0
    }
}

/// Rectangle with the same corner radius on every corner, clamped to half of
/// the shorter side. A zero effective radius yields a plain rectangle.
pub fn rounded_rectangle(rect: Rect, radius: f64) -> SubPath {
    let r = rect.abs();
    let rad = clamp_corner_radius(radius, r);
    if rad <= 0.0 {
        return rectangle(r);
    }
    let h = rad * ARC_K;
    let (x0, y0, x1, y1) = (r.x0, r.y0, r.x1, r.y1);
    let z = Vec2::ZERO;
    // Clockwise from the top edge's left end. Each corner contributes two anchors.
    let anchors = vec![
        curve_anchor(Point::new(x0 + rad, y0), Vec2::new(-h, 0.0), z),
        curve_anchor(Point::new(x1 - rad, y0), z, Vec2::new(h, 0.0)),
        curve_anchor(Point::new(x1, y0 + rad), Vec2::new(0.0, -h), z),
        curve_anchor(Point::new(x1, y1 - rad), z, Vec2::new(0.0, h)),
        curve_anchor(Point::new(x1 - rad, y1), Vec2::new(h, 0.0), z),
        curve_anchor(Point::new(x0 + rad, y1), z, Vec2::new(-h, 0.0)),
        curve_anchor(Point::new(x0, y1 - rad), Vec2::new(0.0, h), z),
        curve_anchor(Point::new(x0, y0 + rad), z, Vec2::new(0.0, -h)),
    ];
    SubPath::new(anchors, true)
}

/// Ellipse inscribed in `rect`, as four cubic arcs (four Independent anchors).
pub fn ellipse(rect: Rect) -> SubPath {
    let r = rect.abs();
    let c = r.center();
    let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
    let (hx, hy) = (rx * ARC_K, ry * ARC_K);
    let anchors = vec![
        curve_anchor(
            Point::new(c.x, r.y0),
            Vec2::new(-hx, 0.0),
            Vec2::new(hx, 0.0),
        ),
        curve_anchor(
            Point::new(r.x1, c.y),
            Vec2::new(0.0, -hy),
            Vec2::new(0.0, hy),
        ),
        curve_anchor(
            Point::new(c.x, r.y1),
            Vec2::new(hx, 0.0),
            Vec2::new(-hx, 0.0),
        ),
        curve_anchor(
            Point::new(r.x0, c.y),
            Vec2::new(0.0, hy),
            Vec2::new(0.0, -hy),
        ),
    ];
    SubPath::new(anchors, true)
}

/// Regular polygon with `sides` (minimum 3) vertices on a circle of `radius`
/// around `center`. The first vertex points up (negative y).
pub fn polygon(center: Point, radius: f64, sides: usize) -> SubPath {
    let n = sides.max(3);
    let pts = (0..n).map(|i| {
        let a = -PI / 2.0 + TAU * i as f64 / n as f64;
        center + Vec2::new(a.cos(), a.sin()) * radius
    });
    SubPath::new(corner_anchors(pts), true)
}

/// Star with `points` (minimum 3) tips. Tips lie on `outer_radius`, inner
/// vertices on `inner_radius`. The first tip points up (negative y).
pub fn star(center: Point, outer_radius: f64, inner_radius: f64, points: usize) -> SubPath {
    let n = points.max(3);
    let pts = (0..n * 2).map(|i| {
        let a = -PI / 2.0 + PI * i as f64 / n as f64;
        let rad = if i % 2 == 0 { outer_radius } else { inner_radius };
        center + Vec2::new(a.cos(), a.sin()) * rad
    });
    SubPath::new(corner_anchors(pts), true)
}

/// Open two-anchor line.
pub fn line(a: Point, b: Point) -> SubPath {
    SubPath::new(corner_anchors([a, b]), false)
}

/// Shift constraint for box shapes: moves `end` so the box from `start` has
/// equal width and height (the larger extent wins), keeping drag directions.
pub fn constrain_square(start: Point, end: Point) -> Point {
    let d = end - start;
    let m = d.x.abs().max(d.y.abs());
    let sx = if d.x < 0.0 { -1.0 } else { 1.0 };
    let sy = if d.y < 0.0 { -1.0 } else { 1.0 };
    Point::new(start.x + sx * m, start.y + sy * m)
}

/// Shift constraint for lines: snaps the direction from `start` to the nearest
/// multiple of 45 degrees, preserving the length.
pub fn constrain_line_45(start: Point, end: Point) -> Point {
    let d = end - start;
    let len = d.hypot();
    if len == 0.0 {
        return end;
    }
    let step = (d.y.atan2(d.x) / FRAC_PI_4).round() * FRAC_PI_4;
    start + Vec2::new(step.cos(), step.sin()) * len
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{ParamCurve, Shape};

    #[test]
    fn rectangle_has_four_corners() {
        let p = rectangle(Rect::new(10.0, 20.0, 0.0, 0.0));
        assert_eq!(p.anchors.len(), 4);
        assert!(p.closed);
        assert_eq!(p.anchors[0].pos, Point::new(0.0, 0.0));
        assert_eq!(p.anchors[2].pos, Point::new(10.0, 20.0));
    }

    #[test]
    fn radius_is_clamped_to_half_shorter_side() {
        let r = Rect::new(0.0, 0.0, 100.0, 20.0);
        assert_eq!(clamp_corner_radius(50.0, r), 10.0);
        assert_eq!(clamp_corner_radius(-3.0, r), 0.0);
        assert_eq!(clamp_corner_radius(4.0, r), 4.0);
        let p = rounded_rectangle(r, 50.0);
        let bb = crate::to_bez_path(&p).bounding_box();
        assert!((bb.width() - 100.0).abs() < 1e-9 && (bb.height() - 20.0).abs() < 1e-9);
        assert_eq!(rounded_rectangle(r, 0.0).anchors.len(), 4);
    }

    #[test]
    fn ellipse_radial_error_within_tenth_percent() {
        let p = ellipse(Rect::new(-50.0, -50.0, 50.0, 50.0));
        let path = crate::to_bez_path(&p);
        let mut max_err: f64 = 0.0;
        for seg in path.segments() {
            for i in 0..=100 {
                let pt = seg.eval(i as f64 / 100.0);
                max_err = max_err.max((pt.to_vec2().hypot() - 50.0).abs() / 50.0);
            }
        }
        assert!(max_err < 0.001, "err {max_err}");
    }

    #[test]
    fn polygon_star_line_counts() {
        assert_eq!(polygon(Point::ZERO, 10.0, 6).anchors.len(), 6);
        assert_eq!(polygon(Point::ZERO, 10.0, 1).anchors.len(), 3);
        assert_eq!(star(Point::ZERO, 10.0, 4.0, 5).anchors.len(), 10);
        let l = line(Point::ZERO, Point::new(1.0, 1.0));
        assert!(!l.closed && l.anchors.len() == 2);
    }

    #[test]
    fn shift_constraints() {
        let s = Point::new(1.0, 1.0);
        let e = constrain_square(s, Point::new(-9.0, 4.0));
        assert_eq!(e, Point::new(-9.0, 11.0));
        let e = constrain_line_45(s, Point::new(11.0, 2.0));
        let d = e - s;
        assert!((d.x - d.y).abs() < 1e-9 || d.y.abs() < 1e-9);
    }
}
