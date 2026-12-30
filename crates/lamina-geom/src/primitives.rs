//! Primitive shape generators (rectangle, rounded rectangle, ellipse,
//! polygon, star, line) and Shift-constraint helpers.

use crate::{Anchor, AnchorMode, SubPath};
use kurbo::{Point, Rect, Vec2};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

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

/// Per-corner radii in the order top-left, top-right, bottom-right, bottom-left.
pub type CornerRadii = [f64; 4];

/// Largest smoothing handle fraction (squircle) reached at smoothing 1.
const SQUIRCLE_HANDLE: f64 = 0.8;

fn clean(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        0.0
    }
}

/// Smoothing clamped to `[0, 1]`; non-finite input gives 0.
pub fn clamp_smoothing(s: f64) -> f64 {
    if s.is_finite() {
        s.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Radii after clamping: negatives and non-finite values become 0, and all radii are scaled
/// down together so that the curve extents `r * (1 + smoothing)` of adjacent corners fit on
/// every side. The bounding box of the shape therefore always equals `rect`.
pub fn effective_corner_radii(rect: Rect, radii: CornerRadii, smoothing: f64) -> CornerRadii {
    let r = rect.abs();
    let k = 1.0 + clamp_smoothing(smoothing);
    let mut out = radii.map(clean);
    let (w, h) = (r.width(), r.height());
    // Sides: top (0,1), right (1,2), bottom (2,3), left (3,0).
    let sides = [(0, 1, w), (1, 2, h), (2, 3, w), (3, 0, h)];
    let mut scale: f64 = 1.0;
    for (a, b, len) in sides {
        let need = (out[a] + out[b]) * k;
        if need > len && need > 0.0 {
            scale = scale.min(len / need);
        }
    }
    for v in &mut out {
        *v *= scale;
    }
    out
}

/// Rectangle with an independent radius per corner and optional squircle smoothing in `[0, 1]`.
///
/// Each rounded corner is one cubic whose extent along both edges is `r * (1 + smoothing)`;
/// smoothing 0 reproduces the circular-arc corner of [`rounded_rectangle`]. Corners with a zero
/// radius contribute a single Corner anchor.
pub fn rounded_rectangle_corners(rect: Rect, radii: CornerRadii, smoothing: f64) -> SubPath {
    let r = rect.abs();
    let s = clamp_smoothing(smoothing);
    let rad = effective_corner_radii(r, radii, s);
    if rad.iter().all(|v| *v <= 0.0) {
        return rectangle(r);
    }
    // Corner position, unit direction along the incoming edge (towards the corner) and along
    // the outgoing edge (away from the corner), clockwise from the top-left.
    let corners = [
        (Point::new(r.x0, r.y0), Vec2::new(0.0, -1.0), Vec2::new(1.0, 0.0)),
        (Point::new(r.x1, r.y0), Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0)),
        (Point::new(r.x1, r.y1), Vec2::new(0.0, 1.0), Vec2::new(-1.0, 0.0)),
        (Point::new(r.x0, r.y1), Vec2::new(-1.0, 0.0), Vec2::new(0.0, -1.0)),
    ];
    let mut anchors = Vec::with_capacity(8);
    for (i, (p, din, dout)) in corners.into_iter().enumerate() {
        let rv = rad[i];
        if rv <= 0.0 {
            anchors.push(Anchor::corner(p));
            continue;
        }
        let e = rv * (1.0 + s);
        let hk = ARC_K + (SQUIRCLE_HANDLE - ARC_K) * s;
        let h = e * hk;
        // Incoming edge `din` points towards the corner, so the tangent point lies behind it.
        anchors.push(curve_anchor(p - din * e, Vec2::ZERO, din * h));
        anchors.push(curve_anchor(p + dout * e, -dout * h, Vec2::ZERO));
    }
    SubPath::new(anchors, true)
}

/// New radius for a live corner widget drag: the pointer's offset from `corner` (0 = top-left,
/// clockwise) measured along the inward diagonal, clamped like the shape itself.
pub fn corner_radius_from_drag(rect: Rect, corner: usize, pointer: Point) -> f64 {
    let r = rect.abs();
    let (origin, sx, sy) = match corner % 4 {
        0 => (Point::new(r.x0, r.y0), 1.0, 1.0),
        1 => (Point::new(r.x1, r.y0), -1.0, 1.0),
        2 => (Point::new(r.x1, r.y1), -1.0, -1.0),
        _ => (Point::new(r.x0, r.y1), 1.0, -1.0),
    };
    let d = pointer - origin;
    clamp_corner_radius(((d.x * sx) + (d.y * sy)) / 2.0, r)
}

fn arc_anchors(c: Point, rx: f64, ry: f64, start: f64, sweep: f64) -> Vec<Anchor> {
    let sweep = if sweep.is_finite() { sweep.clamp(-TAU, TAU) } else { 0.0 };
    let start = if start.is_finite() { start } else { 0.0 };
    let n = ((sweep.abs() / FRAC_PI_2).ceil() as usize).max(1);
    let dt = sweep / n as f64;
    let k = 4.0 / 3.0 * (dt / 4.0).tan();
    let at = |t: f64| c + Vec2::new(rx * t.cos(), ry * t.sin());
    let tan = |t: f64| Vec2::new(-rx * t.sin(), ry * t.cos()) * k;
    (0..=n)
        .map(|i| {
            let t = start + dt * i as f64;
            let hin = if i == 0 { Vec2::ZERO } else { -tan(t) };
            let hout = if i == n { Vec2::ZERO } else { tan(t) };
            curve_anchor(at(t), hin, hout)
        })
        .collect()
}

/// Open elliptical arc inscribed in `rect`. Angles are radians, 0 along +x and positive
/// clockwise on screen (y down). `sweep` is clamped to one full turn either way.
pub fn arc(rect: Rect, start: f64, sweep: f64) -> SubPath {
    let r = rect.abs();
    SubPath::new(arc_anchors(r.center(), r.width() / 2.0, r.height() / 2.0, start, sweep), false)
}

/// Closed pie slice: the arc of [`arc`] joined to the ellipse centre.
pub fn pie(rect: Rect, start: f64, sweep: f64) -> SubPath {
    let r = rect.abs();
    let mut anchors = arc_anchors(r.center(), r.width() / 2.0, r.height() / 2.0, start, sweep);
    anchors.push(Anchor::corner(r.center()));
    SubPath::new(anchors, true)
}

/// Maximum number of spiral turns.
pub const MAX_SPIRAL_TURNS: f64 = 64.0;

/// Open logarithmic spiral from `start_radius` at angle 0 (+x), clockwise on screen.
/// The radius is multiplied by `decay` on every turn (below 1 winds inward, above 1 outward).
/// `turns` is clamped to `(0, 64]`; `decay` to a positive finite value.
pub fn spiral(center: Point, turns: f64, decay: f64, start_radius: f64) -> SubPath {
    let turns = if turns.is_finite() { turns.clamp(0.0, MAX_SPIRAL_TURNS) } else { 0.0 };
    let decay = if decay.is_finite() && decay > 0.0 { decay } else { 1.0 };
    let r0 = clean(start_radius);
    let total = turns * TAU;
    let n = ((turns * 4.0).ceil() as usize).max(1);
    let dt = total / n as f64;
    let g = decay.ln() / TAU;
    let anchors = (0..=n)
        .map(|i| {
            let t = dt * i as f64;
            let rad = r0 * (g * t).exp();
            let (s, c) = t.sin_cos();
            let pos = center + Vec2::new(c, s) * rad;
            // d/dt of rad * (cos t, sin t), scaled to a cubic handle of one third of the step.
            let d = (Vec2::new(c, s) * (rad * g) + Vec2::new(-s, c) * rad) * (dt / 3.0);
            let hin = if i == 0 { Vec2::ZERO } else { -d };
            let hout = if i == n { Vec2::ZERO } else { d };
            curve_anchor(pos, hin, hout)
        })
        .collect();
    SubPath::new(anchors, false)
}

/// Parameters of a primitive. Regenerating the geometry from a spec is how live widgets and
/// Convert to Path obtain the equivalent Vector_Path.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum PrimitiveSpec {
    Rectangle { rect: Rect, radii: CornerRadii, smoothing: f64 },
    Ellipse { rect: Rect },
    Arc { rect: Rect, start: f64, sweep: f64 },
    Pie { rect: Rect, start: f64, sweep: f64 },
    Line { a: Point, b: Point },
    Polygon { center: Point, radius: f64, sides: usize },
    Star { center: Point, outer: f64, inner: f64, points: usize },
    Spiral { center: Point, turns: f64, decay: f64, start_radius: f64 },
}

impl PrimitiveSpec {
    /// The equivalent Vector_Path geometry.
    pub fn to_subpath(&self) -> SubPath {
        match *self {
            PrimitiveSpec::Rectangle { rect, radii, smoothing } => rounded_rectangle_corners(rect, radii, smoothing),
            PrimitiveSpec::Ellipse { rect } => ellipse(rect),
            PrimitiveSpec::Arc { rect, start, sweep } => arc(rect, start, sweep),
            PrimitiveSpec::Pie { rect, start, sweep } => pie(rect, start, sweep),
            PrimitiveSpec::Line { a, b } => line(a, b),
            PrimitiveSpec::Polygon { center, radius, sides } => polygon(center, radius, sides),
            PrimitiveSpec::Star { center, outer, inner, points } => star(center, outer, inner, points),
            PrimitiveSpec::Spiral { center, turns, decay, start_radius } => spiral(center, turns, decay, start_radius),
        }
    }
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

    fn bb(p: &SubPath) -> Rect {
        crate::to_bez_path(p).bounding_box()
    }

    #[test]
    fn per_corner_radii_and_smoothing_keep_bounds() {
        let r = Rect::new(0.0, 0.0, 100.0, 60.0);
        let p = rounded_rectangle_corners(r, [0.0, 10.0, 20.0, 30.0], 0.6);
        assert_eq!(p.anchors.len(), 7);
        let b = bb(&p);
        assert!((b.width() - 100.0).abs() < 1e-9 && (b.height() - 60.0).abs() < 1e-9);
        // Smoothing 0 with a uniform radius matches rounded_rectangle.
        let (u, v) = (rounded_rectangle_corners(r, [8.0; 4], 0.0), rounded_rectangle(r, 8.0));
        assert_eq!(u.anchors.len(), v.anchors.len());
        for a in &u.anchors {
            assert!(v.anchors.iter().any(|b| (a.pos - b.pos).hypot() < 1e-9
                && (a.handle_in - b.handle_in).hypot() < 1e-9
                && (a.handle_out - b.handle_out).hypot() < 1e-9));
        }
        // Oversized radii are scaled to fit and smoothing is clamped.
        let e = effective_corner_radii(r, [500.0; 4], 2.0);
        assert!(e[0] * 2.0 * 2.0 <= 60.0 + 1e-9);
        assert_eq!(rounded_rectangle_corners(r, [0.0; 4], 1.0), rectangle(r));
    }

    #[test]
    fn corner_drag_maps_to_clamped_radius() {
        let r = Rect::new(0.0, 0.0, 100.0, 40.0);
        assert_eq!(corner_radius_from_drag(r, 0, Point::new(10.0, 10.0)), 10.0);
        assert_eq!(corner_radius_from_drag(r, 2, Point::new(90.0, 30.0)), 10.0);
        assert_eq!(corner_radius_from_drag(r, 0, Point::new(90.0, 90.0)), 20.0);
        assert_eq!(corner_radius_from_drag(r, 1, Point::new(150.0, -5.0)), 0.0);
    }

    #[test]
    fn arc_pie_ends_and_radius() {
        let r = Rect::new(-50.0, -50.0, 50.0, 50.0);
        let a = arc(r, 0.0, PI);
        assert!(!a.closed && a.anchors.len() == 3);
        let last = a.anchors.last().unwrap().pos;
        assert!((last.x + 50.0).abs() < 1e-9 && last.y.abs() < 1e-9);
        let path = crate::to_bez_path(&a);
        for seg in path.segments() {
            let m = seg.eval(0.5).to_vec2().hypot();
            assert!((m - 50.0).abs() / 50.0 < 0.001);
        }
        let p = pie(r, 0.0, FRAC_PI_2);
        assert!(p.closed && p.anchors.last().unwrap().pos == Point::ZERO);
    }

    #[test]
    fn spiral_follows_decay_per_turn() {
        let p = spiral(Point::ZERO, 3.0, 0.5, 80.0);
        assert!(!p.closed && p.anchors.len() == 13);
        assert!((p.anchors[0].pos.x - 80.0).abs() < 1e-9);
        assert!((p.anchors[4].pos.x - 40.0).abs() < 1e-9);
        assert!((p.anchors[12].pos.x - 10.0).abs() < 1e-9);
        let b = bb(&p);
        assert!(b.x1 <= 80.0 + 0.5);
    }

    #[test]
    fn spec_round_trips_to_geometry() {
        let spec = PrimitiveSpec::Spiral { center: Point::ZERO, turns: 2.0, decay: 0.8, start_radius: 10.0 };
        assert_eq!(spec.to_subpath(), spiral(Point::ZERO, 2.0, 0.8, 10.0));
    }
}