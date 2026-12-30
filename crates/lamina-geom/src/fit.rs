//! Schneider cubic Bezier fitting ("An Algorithm for Automatically Fitting Digitized Curves",
//! Graphics Gems I).
//!
//! Reusable by Boolean refit, image trace and Simplify Path:
//! - [`fit_cubics`] fits one open run of points.
//! - [`fit_polyline`] fits a whole polyline into a [`SubPath`], splitting at corners.

use kurbo::{CubicBez, Point, Vec2};

use crate::{Anchor, AnchorMode, SubPath};

const EPS: f64 = 1e-12;
const MAX_REPARAM_ITERATIONS: usize = 4;

/// Default corner threshold: a turn sharper than this many radians starts a new run.
pub const DEFAULT_CORNER_ANGLE: f64 = 0.55;

fn unit(v: Vec2) -> Vec2 {
    let l = v.hypot();
    if l > EPS && l.is_finite() {
        v / l
    } else {
        Vec2::ZERO
    }
}

/// Fit cubics through `pts` (an open run) with maximum error `error`. `t1` is the unit tangent
/// at the start pointing into the run, `t2` the unit tangent at the end pointing back into the
/// run. Zero tangents fall back to a straight-chord heuristic.
pub fn fit_cubics(pts: &[Point], t1: Vec2, t2: Vec2, error: f64) -> Vec<CubicBez> {
    let mut clean: Vec<Point> = Vec::with_capacity(pts.len());
    for p in pts {
        if clean.last().is_none_or(|l| (*l - *p).hypot() > EPS) {
            clean.push(*p);
        }
    }
    let mut out = Vec::new();
    if clean.len() < 2 {
        return out;
    }
    fit_recursive(&clean, t1, t2, error.max(1e-9), &mut out);
    out
}

fn line(a: Point, b: Point) -> CubicBez {
    CubicBez::new(a, a, b, b)
}

fn fit_recursive(d: &[Point], t1: Vec2, t2: Vec2, error: f64, out: &mut Vec<CubicBez>) {
    let n = d.len();
    if n == 2 {
        let dist = (d[1] - d[0]).hypot() / 3.0;
        out.push(CubicBez::new(d[0], d[0] + t1 * dist, d[1] + t2 * dist, d[1]));
        return;
    }
    let mut u = chord_length_parameterize(d);
    let mut bez = generate_bezier(d, &u, t1, t2);
    let (mut max_err, mut split) = max_error(d, &bez, &u);
    if max_err < error {
        out.push(bez);
        return;
    }
    if max_err < error * error.max(1.0) * 16.0 {
        for _ in 0..MAX_REPARAM_ITERATIONS {
            u = reparameterize(d, &u, &bez);
            bez = generate_bezier(d, &u, t1, t2);
            (max_err, split) = max_error(d, &bez, &u);
            if max_err < error {
                out.push(bez);
                return;
            }
        }
    }
    let split = split.clamp(1, n - 2);
    let center = unit(d[split - 1] - d[split + 1]);
    fit_recursive(&d[..=split], t1, center, error, out);
    fit_recursive(&d[split..], -center, t2, error, out);
}

fn chord_length_parameterize(d: &[Point]) -> Vec<f64> {
    let mut u = vec![0.0; d.len()];
    for i in 1..d.len() {
        u[i] = u[i - 1] + (d[i] - d[i - 1]).hypot();
    }
    let total = u[d.len() - 1];
    if total > EPS {
        for v in u.iter_mut().skip(1) {
            *v /= total;
        }
    }
    u
}

fn generate_bezier(d: &[Point], u: &[f64], t1: Vec2, t2: Vec2) -> CubicBez {
    let first = d[0];
    let last = d[d.len() - 1];
    let mut c = [[0.0_f64; 2]; 2];
    let mut x = [0.0_f64; 2];
    for (p, &t) in d.iter().zip(u) {
        let mt = 1.0 - t;
        let b0 = mt * mt * mt;
        let b1 = 3.0 * t * mt * mt;
        let b2 = 3.0 * t * t * mt;
        let b3 = t * t * t;
        let a1 = t1 * b1;
        let a2 = t2 * b2;
        c[0][0] += a1.dot(a1);
        c[0][1] += a1.dot(a2);
        c[1][1] += a2.dot(a2);
        let tmp = p.to_vec2() - (first.to_vec2() * (b0 + b1) + last.to_vec2() * (b2 + b3));
        x[0] += a1.dot(tmp);
        x[1] += a2.dot(tmp);
    }
    c[1][0] = c[0][1];
    let det_c = c[0][0] * c[1][1] - c[1][0] * c[0][1];
    let seg = (last - first).hypot();
    let eps = 1e-6 * seg;
    let (mut alpha1, mut alpha2) = (0.0, 0.0);
    if det_c.abs() > EPS {
        let det_x = c[0][0] * x[1] - c[1][0] * x[0];
        let det_a = x[0] * c[1][1] - x[1] * c[0][1];
        alpha1 = det_a / det_c;
        alpha2 = det_x / det_c;
    }
    if !(alpha1 >= eps && alpha2 >= eps && alpha1.is_finite() && alpha2.is_finite()) {
        alpha1 = seg / 3.0;
        alpha2 = alpha1;
    }
    CubicBez::new(first, first + t1 * alpha1, last + t2 * alpha2, last)
}

fn eval(b: &CubicBez, t: f64) -> Point {
    use kurbo::ParamCurve;
    b.eval(t)
}

fn max_error(d: &[Point], b: &CubicBez, u: &[f64]) -> (f64, usize) {
    let mut worst = 0.0;
    let mut idx = d.len() / 2;
    for i in 1..d.len() - 1 {
        let dist = (eval(b, u[i]) - d[i]).hypot2();
        if dist >= worst {
            worst = dist;
            idx = i;
        }
    }
    (worst.sqrt(), idx)
}

fn reparameterize(d: &[Point], u: &[f64], b: &CubicBez) -> Vec<f64> {
    d.iter().zip(u).map(|(p, &t)| newton_raphson(b, *p, t)).collect()
}

fn newton_raphson(b: &CubicBez, p: Point, t: f64) -> f64 {
    use kurbo::ParamCurveDeriv;
    let d1 = b.deriv();
    let d2 = d1.deriv();
    let diff = {
        use kurbo::ParamCurve;
        b.eval(t) - p
    };
    let (q1, q2) = {
        use kurbo::ParamCurve;
        (d1.eval(t).to_vec2(), d2.eval(t).to_vec2())
    };
    let num = diff.dot(q1);
    let den = q1.dot(q1) + diff.dot(q2);
    if den.abs() < EPS {
        t
    } else {
        (t - num / den).clamp(0.0, 1.0)
    }
}

fn dist_to_chord(p: Point, a: Point, b: Point) -> f64 {
    let ab = b - a;
    let l2 = ab.hypot2();
    if l2 < EPS {
        return (p - a).hypot();
    }
    let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
    (p - (a + ab * t)).hypot()
}

fn is_straight(run: &[Point], error: f64) -> bool {
    let (a, b) = (run[0], run[run.len() - 1]);
    run[1..run.len() - 1].iter().all(|p| dist_to_chord(*p, a, b) <= error)
}

fn fit_run(run: &[Point], t1: Vec2, t2: Vec2, error: f64, out: &mut Vec<CubicBez>) {
    if run.len() < 2 {
        return;
    }
    if run.len() == 2 || is_straight(run, error) {
        out.push(line(run[0], run[run.len() - 1]));
        return;
    }
    // Keep a one-sided tangent estimate if the caller gave none.
    let t1 = if t1 == Vec2::ZERO { unit(run[1] - run[0]) } else { t1 };
    let t2 = if t2 == Vec2::ZERO { unit(run[run.len() - 2] - run[run.len() - 1]) } else { t2 };
    out.extend(fit_cubics(run, t1, t2, error));
}

/// Fit a polyline into a [`SubPath`] within `error`. Vertices whose turning angle exceeds
/// `corner_angle` (radians) stay sharp; straight stretches become zero-handle segments.
/// For `closed` input the last point must not repeat the first.
pub fn fit_polyline(points: &[Point], closed: bool, error: f64, corner_angle: f64) -> SubPath {
    let mut pts: Vec<Point> = Vec::with_capacity(points.len());
    for p in points {
        if pts.last().is_none_or(|l| (*l - *p).hypot() > EPS) {
            pts.push(*p);
        }
    }
    if closed && pts.len() > 1 && (pts[0] - pts[pts.len() - 1]).hypot() <= EPS {
        pts.pop();
    }
    let n = pts.len();
    if n < 2 || (closed && n < 3) {
        return SubPath::new(pts.iter().map(|p| Anchor::corner(*p)).collect(), closed && n >= 3);
    }

    let at = |i: isize| pts[i.rem_euclid(n as isize) as usize];
    let is_corner = |i: usize| -> bool {
        let i = i as isize;
        let a = unit(at(i) - at(i - 1));
        let b = unit(at(i + 1) - at(i));
        a.dot(b).clamp(-1.0, 1.0).acos() > corner_angle
    };
    let mut cubics = Vec::new();
    if closed {
        let corners: Vec<usize> = (0..n).filter(|&i| is_corner(i)).collect();
        if corners.is_empty() {
            let mut run = pts.clone();
            run.push(pts[0]);
            let t = unit(pts[1] - pts[n - 1]);
            fit_run(&run, t, -t, error, &mut cubics);
        } else {
            for (k, &s) in corners.iter().enumerate() {
                let e = corners[(k + 1) % corners.len()];
                let len = (e + n - s) % n;
                let len = if len == 0 { n } else { len };
                let run: Vec<Point> = (0..=len).map(|j| pts[(s + j) % n]).collect();
                fit_run(&run, Vec2::ZERO, Vec2::ZERO, error, &mut cubics);
            }
        }
    } else {
        let mut starts = vec![0usize];
        starts.extend((1..n - 1).filter(|&i| is_corner(i)));
        starts.push(n - 1);
        for w in starts.windows(2) {
            fit_run(&pts[w[0]..=w[1]], Vec2::ZERO, Vec2::ZERO, error, &mut cubics);
        }
    }
    cubics_to_subpath(&cubics, closed)
}

/// Convert consecutive cubics (each starting where the previous ended) into a [`SubPath`].
pub fn cubics_to_subpath(cubics: &[CubicBez], closed: bool) -> SubPath {
    let Some(first) = cubics.first() else {
        return SubPath::default();
    };
    let mut anchors = vec![Anchor::corner(first.p0)];
    for (i, c) in cubics.iter().enumerate() {
        anchors[i].handle_out = c.p1 - c.p0;
        if closed && i + 1 == cubics.len() {
            anchors[0].handle_in = c.p2 - c.p3;
        } else {
            let mut a = Anchor::corner(c.p3);
            a.handle_in = c.p2 - c.p3;
            anchors.push(a);
        }
    }
    for a in &mut anchors {
        if a.handle_in != Vec2::ZERO || a.handle_out != Vec2::ZERO {
            a.mode = AnchorMode::Independent;
        }
    }
    SubPath::new(anchors, closed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::ParamCurve;

    fn circle(n: usize, r: f64) -> Vec<Point> {
        (0..n)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / n as f64;
                Point::new(r * a.cos(), r * a.sin())
            })
            .collect()
    }

    #[test]
    fn square_keeps_four_corners_and_lines() {
        let sq = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0), Point::new(0.0, 10.0)];
        let sp = fit_polyline(&sq, true, 0.05, DEFAULT_CORNER_ANGLE);
        assert_eq!(sp.anchors.len(), 4);
        assert!(sp.closed);
        assert!(sp.anchors.iter().all(|a| a.handle_in == Vec2::ZERO && a.handle_out == Vec2::ZERO));
    }

    #[test]
    fn dense_circle_is_fitted_with_few_cubics_within_tolerance() {
        let pts = circle(200, 50.0);
        let sp = fit_polyline(&pts, true, 0.05, DEFAULT_CORNER_ANGLE);
        assert!(sp.anchors.len() <= 12, "got {}", sp.anchors.len());
        let bp = crate::to_bez_path(&sp);
        for seg in bp.segments() {
            for k in 0..=10 {
                let p = seg.eval(k as f64 / 10.0);
                assert!((p.to_vec2().hypot() - 50.0).abs() < 0.1);
            }
        }
    }

    #[test]
    fn open_polyline_with_corner_splits_there() {
        let mut pts = Vec::new();
        for i in 0..=10 {
            pts.push(Point::new(i as f64, 0.0));
        }
        for i in 1..=10 {
            pts.push(Point::new(10.0, i as f64));
        }
        let sp = fit_polyline(&pts, false, 0.05, DEFAULT_CORNER_ANGLE);
        assert_eq!(sp.anchors.len(), 3);
        assert_eq!(sp.anchors[1].pos, Point::new(10.0, 0.0));
    }

    #[test]
    fn degenerate_inputs_do_not_panic() {
        assert!(fit_polyline(&[], false, 0.05, 0.5).anchors.is_empty());
        let one = fit_polyline(&[Point::new(1.0, 1.0)], true, 0.05, 0.5);
        assert_eq!(one.anchors.len(), 1);
        assert!(fit_cubics(&[Point::new(1.0, 1.0)], Vec2::ZERO, Vec2::ZERO, 0.1).is_empty());
    }
}
