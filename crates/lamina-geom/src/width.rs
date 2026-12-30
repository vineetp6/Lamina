//! Variable-width strokes (Req 13): width profiles interpolated by arc length with monotone
//! cubic (PCHIP) interpolation, and filled outline generation with caps and joins.
//!
//! A [`WidthProfile`] is a list of `(t, width)` points where `t` is the fraction of the
//! sub-path's arc length in `0.0..=1.0`. Interpolation never overshoots the neighbouring
//! widths (Property 16).

use kurbo::{BezPath, PathEl, Point, Vec2};
use serde::{Deserialize, Serialize};

/// Two arc fractions closer than this are the same width point.
pub const WIDTH_T_EPSILON: f64 = 1e-6;

/// One control point of a width profile.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WidthPoint {
    /// Arc-length fraction, `0.0..=1.0`.
    pub t: f64,
    /// Full stroke width at `t` (not the half width), `>= 0`.
    pub width: f64,
}

/// Width points sorted by `t`, with unique `t` values.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WidthProfile {
    pub points: Vec<WidthPoint>,
}

fn sanitize(t: f64, width: f64) -> Option<WidthPoint> {
    (t.is_finite() && width.is_finite()).then(|| WidthPoint { t: t.clamp(0.0, 1.0), width: width.max(0.0) })
}

impl WidthProfile {
    /// Builds a profile from arbitrary points: non-finite points are dropped, `t` is clamped to
    /// `0..=1`, widths to `>= 0`, and the result is sorted with duplicate `t` values merged
    /// (the later point wins).
    pub fn new(points: impl IntoIterator<Item = (f64, f64)>) -> Self {
        let mut p = Self::default();
        for (t, w) in points {
            p.add_point(t, w);
        }
        p
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Adds a width point (Req 13.1) and returns its index. A point at the same `t` is replaced.
    /// Returns `None` if the values are not finite.
    pub fn add_point(&mut self, t: f64, width: f64) -> Option<usize> {
        let np = sanitize(t, width)?;
        if let Some(i) = self.points.iter().position(|p| (p.t - np.t).abs() < WIDTH_T_EPSILON) {
            self.points[i].width = np.width;
            return Some(i);
        }
        let i = self.points.partition_point(|p| p.t < np.t);
        self.points.insert(i, np);
        Some(i)
    }

    /// Moves point `index` to `(t, width)` (Req 13.2) and returns its new index.
    pub fn move_point(&mut self, index: usize, t: f64, width: f64) -> Option<usize> {
        if index >= self.points.len() {
            return None;
        }
        let np = sanitize(t, width)?;
        let old = self.points.remove(index);
        match self.add_point(np.t, np.width) {
            Some(i) => Some(i),
            None => {
                self.points.insert(index, old);
                None
            }
        }
    }

    pub fn remove_point(&mut self, index: usize) -> Option<WidthPoint> {
        (index < self.points.len()).then(|| self.points.remove(index))
    }

    /// Index of the point nearest to `t` within `tolerance` (in fraction units).
    pub fn nearest_point(&self, t: f64, tolerance: f64) -> Option<usize> {
        self.points
            .iter()
            .enumerate()
            .map(|(i, p)| (i, (p.t - t).abs()))
            .filter(|(_, d)| *d <= tolerance)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Full width at arc fraction `t`, or `None` for an empty profile. Outside the first and
    /// last point the end widths hold. Between points the value is the PCHIP interpolant, which
    /// stays within the widths of the two neighbouring points (Req 13.3).
    pub fn width_at(&self, t: f64) -> Option<f64> {
        let pts = &self.points;
        let (first, last) = (pts.first()?, pts.last()?);
        if pts.len() == 1 || t <= first.t {
            return Some(first.width);
        }
        if t >= last.t {
            return Some(last.width);
        }
        let k = pts.partition_point(|p| p.t <= t) - 1;
        let slopes = self.slopes();
        let (a, b) = (pts[k], pts[k + 1]);
        let h = b.t - a.t;
        let s = (t - a.t) / h;
        let (s2, s3) = (s * s, s * s * s);
        let y = (2.0 * s3 - 3.0 * s2 + 1.0) * a.width
            + (s3 - 2.0 * s2 + s) * h * slopes[k]
            + (-2.0 * s3 + 3.0 * s2) * b.width
            + (s3 - s2) * h * slopes[k + 1];
        Some(y.clamp(a.width.min(b.width), a.width.max(b.width)))
    }

    /// Fritsch-Carlson / Fritsch-Butland PCHIP derivatives at each point.
    fn slopes(&self) -> Vec<f64> {
        let p = &self.points;
        let n = p.len();
        let h: Vec<f64> = p.windows(2).map(|w| w[1].t - w[0].t).collect();
        let d: Vec<f64> = p.windows(2).zip(&h).map(|(w, h)| (w[1].width - w[0].width) / h).collect();
        if n == 2 {
            return vec![d[0], d[0]];
        }
        let mut m = vec![0.0; n];
        for k in 1..n - 1 {
            if d[k - 1] * d[k] > 0.0 {
                let w1 = 2.0 * h[k] + h[k - 1];
                let w2 = h[k] + 2.0 * h[k - 1];
                m[k] = (w1 + w2) / (w1 / d[k - 1] + w2 / d[k]);
            }
        }
        m[0] = end_slope(h[0], h[1], d[0], d[1]);
        m[n - 1] = end_slope(h[n - 2], h[n - 3], d[n - 2], d[n - 3]);
        m
    }
}

fn end_slope(h0: f64, h1: f64, d0: f64, d1: f64) -> f64 {
    let m = ((2.0 * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
    if m * d0 <= 0.0 {
        0.0
    } else if d0 * d1 <= 0.0 && m.abs() > 3.0 * d0.abs() {
        3.0 * d0
    } else {
        m
    }
}

/// End cap of a variable-width outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutlineCap {
    #[default]
    Butt,
    Round,
    Square,
}

/// Corner join of a variable-width outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutlineJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

/// Cap and join settings for [`variable_width_outline`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutlineStyle {
    pub cap: OutlineCap,
    pub join: OutlineJoin,
    pub miter_limit: f64,
}

impl Default for OutlineStyle {
    fn default() -> Self {
        Self { cap: OutlineCap::Butt, join: OutlineJoin::Miter, miter_limit: 4.0 }
    }
}

/// Angular step for round caps and joins, in radians.
const ARC_STEP: f64 = 0.25;
/// Turns below this angle are treated as smooth and use a single mitred point.
const SMOOTH_TURN: f64 = 0.2;

/// A flattened sub-path.
struct Poly {
    pts: Vec<Point>,
    closed: bool,
}

fn flatten_subpaths(path: &BezPath, tolerance: f64) -> Vec<Poly> {
    let mut out: Vec<Poly> = Vec::new();
    let mut cur: Vec<Point> = Vec::new();
    let finish = |cur: &mut Vec<Point>, closed: bool, out: &mut Vec<Poly>| {
        let mut pts = std::mem::take(cur);
        pts.dedup_by(|a, b| a.distance(*b) < 1e-9);
        if closed && pts.len() > 1 && pts[0].distance(pts[pts.len() - 1]) < 1e-9 {
            pts.pop();
        }
        if pts.len() >= 2 {
            out.push(Poly { pts, closed });
        }
    };
    kurbo::flatten(path.elements().iter().copied(), tolerance.max(1e-4), |el| match el {
        PathEl::MoveTo(p) => {
            finish(&mut cur, false, &mut out);
            cur.push(p);
        }
        PathEl::LineTo(p) => cur.push(p),
        PathEl::ClosePath => finish(&mut cur, true, &mut out),
        _ => {}
    });
    finish(&mut cur, false, &mut out);
    out
}

fn total_len(poly: &Poly) -> f64 {
    let n = poly.pts.len();
    let segs = if poly.closed { n } else { n - 1 };
    (0..segs).map(|i| poly.pts[i].distance(poly.pts[(i + 1) % n])).sum()
}

fn unit(v: Vec2) -> Vec2 {
    let l = v.hypot();
    if l > 0.0 {
        v / l
    } else {
        Vec2::new(1.0, 0.0)
    }
}

fn perp(d: Vec2) -> Vec2 {
    Vec2::new(-d.y, d.x)
}

/// Cumulative arc fractions of the polygon's vertices (closed polygons end at the closing edge).
fn fractions(poly: &Poly) -> Vec<f64> {
    let mut acc = vec![0.0];
    let n = poly.pts.len();
    let segs = if poly.closed { n } else { n - 1 };
    for i in 0..segs {
        let a = poly.pts[i];
        let b = poly.pts[(i + 1) % n];
        acc.push(acc[i] + a.distance(b));
    }
    let total = *acc.last().unwrap_or(&0.0);
    if total <= 0.0 {
        return vec![0.0; n];
    }
    acc.iter().take(n).map(|s| s / total).collect()
}

fn arc_points(center: Point, from: Vec2, via: Vec2, h: f64, out: &mut Vec<Point>) {
    // Even step count so the apex of the cap is a sampled point.
    let steps = (std::f64::consts::PI / ARC_STEP).ceil() as usize / 2 * 2 + 2;
    for k in 1..steps {
        let phi = std::f64::consts::PI * k as f64 / steps as f64;
        out.push(center + (from * phi.cos() + via * phi.sin()) * h);
    }
}

/// One offset side of the polygon. `sign` is `+1.0` for the left side, `-1.0` for the right.
fn side(poly: &Poly, hs: &[f64], sign: f64, style: &OutlineStyle) -> Vec<Point> {
    let n = poly.pts.len();
    let segs = if poly.closed { n } else { n - 1 };
    let dirs: Vec<Vec2> = (0..segs).map(|i| unit(poly.pts[(i + 1) % n] - poly.pts[i])).collect();
    let mut out = Vec::new();
    for i in 0..n {
        let p = poly.pts[i];
        let h = hs[i];
        let (a, b) = if poly.closed {
            (dirs[(i + n - 1) % n], dirs[i])
        } else if i == 0 {
            out.push(p + perp(dirs[0]) * sign * h);
            continue;
        } else if i == n - 1 {
            out.push(p + perp(dirs[n - 2]) * sign * h);
            continue;
        } else {
            (dirs[i - 1], dirs[i])
        };
        let (ma, mb) = (perp(a) * sign, perp(b) * sign);
        let c = a.dot(b).clamp(-1.0, 1.0);
        if c > SMOOTH_TURN.cos() {
            out.push(p + (ma + mb) * (h / (1.0 + c)));
            continue;
        }
        let outer = ma.dot(b) < 0.0;
        let (p0, p1) = (p + ma * h, p + mb * h);
        if !outer {
            out.extend([p0, p, p1]);
            continue;
        }
        match style.join {
            OutlineJoin::Bevel => out.extend([p0, p1]),
            OutlineJoin::Miter => {
                let ratio = (2.0 / (1.0 + c)).sqrt();
                if ratio <= style.miter_limit.max(1.0) {
                    out.push(p + (ma + mb) * (h / (1.0 + c)));
                } else {
                    out.extend([p0, p1]);
                }
            }
            OutlineJoin::Round => {
                out.push(p0);
                let cross = ma.x * mb.y - ma.y * mb.x;
                let ang = ma.dot(mb).clamp(-1.0, 1.0).acos() * cross.signum();
                let steps = (ang.abs() / ARC_STEP).ceil() as usize;
                for k in 1..steps {
                    let phi = ang * k as f64 / steps as f64;
                    let (s, co) = phi.sin_cos();
                    out.push(p + Vec2::new(ma.x * co - ma.y * s, ma.x * s + ma.y * co) * h);
                }
                out.push(p1);
            }
        }
    }
    out
}

fn push_cap(out: &mut Vec<Point>, center: Point, from: Vec2, via: Vec2, h: f64, cap: OutlineCap) {
    match cap {
        OutlineCap::Butt => {}
        OutlineCap::Square => {
            out.push(center + from * h + via * h);
            out.push(center - from * h + via * h);
        }
        OutlineCap::Round => arc_points(center, from, via, h, out),
    }
}

fn emit(out: &mut BezPath, pts: &[Point]) {
    if let Some((first, rest)) = pts.split_first() {
        out.move_to(*first);
        for p in rest {
            out.line_to(*p);
        }
        out.close_path();
    }
}

/// Builds the filled outline of `path` stroked with `profile` widths (Req 13.2, 13.5).
///
/// Each sub-path is flattened to `tolerance`, offset by half the interpolated width along the
/// normal on both sides, joined with `style.join` at corners and capped with `style.cap`. Open
/// sub-paths give one closed outline. Closed sub-paths give two closed loops of opposite winding,
/// which a non-zero fill renders as a ring. An empty profile gives an empty path.
pub fn variable_width_outline(path: &BezPath, profile: &WidthProfile, style: &OutlineStyle, tolerance: f64) -> BezPath {
    let mut out = BezPath::new();
    if profile.is_empty() {
        return out;
    }
    for poly in flatten_subpaths(path, tolerance) {
        let fr = fractions(&poly);
        let hs: Vec<f64> = fr.iter().map(|t| profile.width_at(*t).unwrap_or(0.0) * 0.5).collect();
        let n = poly.pts.len();
        let left = side(&poly, &hs, 1.0, style);
        let mut right = side(&poly, &hs, -1.0, style);
        if poly.closed {
            right.reverse();
            emit(&mut out, &left);
            emit(&mut out, &right);
            continue;
        }
        let d_end = unit(poly.pts[n - 1] - poly.pts[n - 2]);
        let d_start = unit(poly.pts[1] - poly.pts[0]);
        let mut ring = left;
        push_cap(&mut ring, poly.pts[n - 1], perp(d_end), d_end, hs[n - 1], style.cap);
        right.reverse();
        ring.extend(right);
        push_cap(&mut ring, poly.pts[0], -perp(d_start), -d_start, hs[0], style.cap);
        emit(&mut out, &ring);
    }
    out
}

/// Where a point projects onto a path's centreline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WidthHit {
    /// Arc fraction of the nearest centreline point within its sub-path, `0.0..=1.0`.
    pub t: f64,
    /// Distance from the query point to the centreline.
    pub distance: f64,
    /// Nearest centreline point.
    pub point: Point,
    /// Total length of the sub-path that was hit.
    pub length: f64,
}

/// Projects `p` onto the flattened centreline of `path` and returns the arc fraction of the
/// nearest point, used by the Width tool to place and find width points.
pub fn project_to_arc_fraction(path: &BezPath, p: Point, tolerance: f64) -> Option<WidthHit> {
    let mut best: Option<WidthHit> = None;
    for poly in flatten_subpaths(path, tolerance) {
        let fr = fractions(&poly);
        let n = poly.pts.len();
        let segs = if poly.closed { n } else { n - 1 };
        for i in 0..segs {
            let (a, b) = (poly.pts[i], poly.pts[(i + 1) % n]);
            let ab = b - a;
            let len2 = ab.hypot2();
            let u = if len2 > 0.0 { ((p - a).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let q = a + ab * u;
            let t0 = fr[i];
            let t1 = if i + 1 < n { fr[i + 1] } else { 1.0 };
            let hit = WidthHit { t: t0 + (t1 - t0) * u, distance: p.distance(q), point: q, length: total_len(&poly) };
            if best.is_none_or(|b| hit.distance < b.distance) {
                best = Some(hit);
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Shape;

    fn line() -> BezPath {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((100.0, 0.0));
        p
    }

    #[test]
    fn pchip_hits_points_and_stays_bounded() {
        let pr = WidthProfile::new([(0.0, 2.0), (0.3, 10.0), (0.6, 10.0), (1.0, 1.0)]);
        assert_eq!(pr.width_at(0.3), Some(10.0));
        for i in 0..=100 {
            let w = pr.width_at(i as f64 / 100.0).unwrap();
            assert!((1.0..=10.0).contains(&w), "{w}");
        }
        // Flat plateau stays flat (no overshoot).
        assert!((pr.width_at(0.45).unwrap() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn add_sorts_replaces_and_moves() {
        let mut pr = WidthProfile::default();
        pr.add_point(0.8, 4.0);
        pr.add_point(0.2, 2.0);
        assert_eq!(pr.add_point(0.2, 3.0), Some(0));
        assert_eq!(pr.points.len(), 2);
        assert_eq!(pr.move_point(0, 0.9, 5.0), Some(1));
        assert_eq!(pr.points[1], WidthPoint { t: 0.9, width: 5.0 });
        assert_eq!(pr.add_point(f64::NAN, 1.0), None);
        assert_eq!(WidthProfile::default().width_at(0.5), None);
    }

    #[test]
    fn butt_outline_of_tapered_line() {
        let pr = WidthProfile::new([(0.0, 10.0), (1.0, 2.0)]);
        let o = variable_width_outline(&line(), &pr, &OutlineStyle::default(), 0.1);
        let b = o.bounding_box();
        assert!((b.y0 + 5.0).abs() < 1e-9 && (b.y1 - 5.0).abs() < 1e-9);
        assert!((b.x0).abs() < 1e-9 && (b.x1 - 100.0).abs() < 1e-9);
    }

    #[test]
    fn caps_extend_the_outline() {
        let pr = WidthProfile::new([(0.0, 10.0)]);
        let sq = OutlineStyle { cap: OutlineCap::Square, ..Default::default() };
        let rd = OutlineStyle { cap: OutlineCap::Round, ..Default::default() };
        let bs = variable_width_outline(&line(), &pr, &sq, 0.1).bounding_box();
        let br = variable_width_outline(&line(), &pr, &rd, 0.1).bounding_box();
        assert!((bs.x0 + 5.0).abs() < 1e-9 && (bs.x1 - 105.0).abs() < 1e-9);
        assert!((br.x0 + 5.0).abs() < 1e-9 && (br.x1 - 105.0).abs() < 1e-9);
    }

    #[test]
    fn miter_join_reaches_corner_and_bevel_does_not() {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((50.0, 0.0));
        p.line_to((50.0, 50.0));
        let pr = WidthProfile::new([(0.0, 10.0)]);
        let m = variable_width_outline(&p, &pr, &OutlineStyle::default(), 0.1).bounding_box();
        let bv = OutlineStyle { join: OutlineJoin::Bevel, ..Default::default() };
        let b = variable_width_outline(&p, &pr, &bv, 0.1).bounding_box();
        assert!((m.x1 - 55.0).abs() < 1e-9 && (m.y0 + 5.0).abs() < 1e-9);
        assert!(b.x1 <= 55.0 + 1e-9 && b.area() <= m.area());
    }

    #[test]
    fn closed_path_gives_two_loops_and_empty_profile_gives_nothing() {
        let c = kurbo::Circle::new((0.0, 0.0), 20.0).to_path(0.01);
        let pr = WidthProfile::new([(0.0, 4.0)]);
        let o = variable_width_outline(&c, &pr, &OutlineStyle::default(), 0.05);
        assert_eq!(o.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count(), 2);
        assert!(variable_width_outline(&c, &WidthProfile::default(), &OutlineStyle::default(), 0.05).elements().is_empty());
    }

    #[test]
    fn projection_gives_arc_fraction() {
        let h = project_to_arc_fraction(&line(), Point::new(25.0, 7.0), 0.1).unwrap();
        assert!((h.t - 0.25).abs() < 1e-9 && (h.distance - 7.0).abs() < 1e-9);
    }
}
