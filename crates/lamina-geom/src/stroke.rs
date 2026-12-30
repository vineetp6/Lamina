//! Stroke geometry for the Appearance Stack (Req 12).
//!
//! * [`stroke_outline`] turns a path plus a [`StrokeSpec`] (alignment, caps, joins, dashes,
//!   arrowheads) into fillable outlines.
//! * [`offset_path`] grows or shrinks closed contours (Offset Path).
//! * [`bez_to_subpaths`] converts the resulting `BezPath` back to editable anchors.
//!
//! Inside and outside alignment are built without boolean operations: the closed contour is
//! offset by half the stroke width towards the requested side, then stroked centred. For
//! convex and mildly concave shapes this keeps the stroke on the requested side of the
//! original outline. Open paths have no inside or outside and are stroked centred.

use kurbo::{stroke as kstroke, BezPath, Cap, Circle, Join, ParamCurve, PathEl, PathSeg, Point, Shape, Stroke, StrokeOpts, Vec2};
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};
use serde::{Deserialize, Serialize};

use crate::{Anchor, AnchorMode, SubPath};

/// Default curve flattening tolerance for generated outlines, in path units.
pub const DEFAULT_TOLERANCE: f64 = 0.05;

/// Where the stroke sits relative to the path outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StrokeAlign {
    #[default]
    Centre,
    Inside,
    Outside,
}

/// Shape drawn at an open end of a stroke. Sized relative to the stroke width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Arrowhead {
    #[default]
    None,
    Triangle,
    Diamond,
    Circle,
}

/// Everything needed to build a stroke outline.
#[derive(Clone, Debug, PartialEq)]
pub struct StrokeSpec {
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f64,
    pub align: StrokeAlign,
    /// Alternating dash and gap lengths. Empty means solid.
    pub dashes: Vec<f64>,
    pub dash_offset: f64,
    pub start: Arrowhead,
    pub end: Arrowhead,
}

impl StrokeSpec {
    /// A solid, centred, butt-capped, mitred stroke.
    pub fn new(width: f64) -> Self {
        Self {
            width,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 4.0,
            align: StrokeAlign::Centre,
            dashes: Vec::new(),
            dash_offset: 0.0,
            start: Arrowhead::None,
            end: Arrowhead::None,
        }
    }

    /// Whether the dash pattern is usable (finite, non-negative, not all zero).
    pub fn dashes_valid(&self) -> bool {
        !self.dashes.is_empty()
            && self.dash_offset.is_finite()
            && self.dashes.iter().all(|d| d.is_finite() && *d >= 0.0)
            && self.dashes.iter().sum::<f64>() > 0.0
    }
}

/// Fillable outline of a stroke. `body` and `heads` are filled separately with the stroke
/// colour (non-zero rule), so overlapping parts never cancel each other.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrokeGeometry {
    pub body: BezPath,
    pub heads: BezPath,
}

impl StrokeGeometry {
    pub fn is_empty(&self) -> bool {
        self.body.elements().is_empty() && self.heads.elements().is_empty()
    }
}

/// Splits a path into its sub-paths, dropping lone `MoveTo`s.
pub fn split_subpaths(path: &BezPath) -> Vec<BezPath> {
    let mut out: Vec<BezPath> = Vec::new();
    for el in path.elements() {
        match el {
            PathEl::MoveTo(_) => out.push(BezPath::from_vec(vec![*el])),
            _ => {
                if let Some(last) = out.last_mut() {
                    last.push(*el);
                }
            }
        }
    }
    out.retain(|s| s.elements().len() > 1);
    out
}

fn is_closed(sub: &BezPath) -> bool {
    matches!(sub.elements().last(), Some(PathEl::ClosePath))
}

/// For each sub-path: whether it is a hole (closed, with winding opposite to the overall sign).
fn hole_flags(subs: &[BezPath]) -> Vec<bool> {
    let total: f64 = subs.iter().filter(|s| is_closed(s)).map(|s| s.area()).sum();
    subs.iter().map(|s| is_closed(s) && s.area() * total < 0.0).collect()
}

fn outline_of(path: &BezPath, style: &Stroke, tol: f64) -> BezPath {
    kstroke(path.elements().iter().copied(), style, &StrokeOpts::default(), tol)
}

/// Flattens one contour to polygon points (closing duplicate removed).
fn flatten_points(sub: &BezPath, tol: f64) -> Vec<[f64; 2]> {
    let mut pts: Vec<[f64; 2]> = Vec::new();
    kurbo::flatten(sub.elements().iter().copied(), tol, |el| match el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => pts.push([p.x, p.y]),
        _ => {}
    });
    if pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    pts
}

/// Offsets one closed contour by `d` (positive grows it, negative shrinks it) with the
/// `i_overlay` outline engine, which removes the self-intersections a naive offset leaves on
/// the inside of corners. Returns an empty path when a shrunken contour collapses.
fn offset_contour(sub: &BezPath, d: f64, join: Join, miter_limit: f64, tol: f64) -> BezPath {
    if d == 0.0 {
        return sub.clone();
    }
    let pts = flatten_points(sub, tol);
    if pts.len() < 3 {
        return BezPath::new();
    }
    let line_join = match join {
        Join::Bevel => LineJoin::Bevel,
        // A miter of ratio `m` is cut off below the turn angle `2 * asin(1 / m)`.
        Join::Miter => LineJoin::Miter(2.0 * (1.0 / miter_limit.max(1.0)).asin()),
        // Maximum arc step as a fraction of the radius so the arc stays within `tol`.
        Join::Round => LineJoin::Round((8.0 * tol / d.abs()).sqrt()),
    };
    let style = OutlineStyle::new(d).line_join(line_join);
    let mut out = BezPath::new();
    for contour in pts.as_slice().outline(&style).into_iter().flatten() {
        let mut it = contour.iter();
        let Some(first) = it.next() else { continue };
        out.move_to((first[0], first[1]));
        for p in it {
            out.line_to((p[0], p[1]));
        }
        out.close_path();
    }
    out
}
/// Offset Path (Req 12.4). Closed contours grow by `distance` (shrink when negative); holes
/// move the opposite way so the shape as a whole grows or shrinks. Open sub-paths become the
/// outline of a stroke of width `2 * |distance|`.
pub fn offset_path(path: &BezPath, distance: f64, join: Join, miter_limit: f64, tol: f64) -> BezPath {
    let mut out = BezPath::new();
    if !distance.is_finite() || !path.is_finite() {
        return out;
    }
    let subs = split_subpaths(path);
    let holes = hole_flags(&subs);
    for (s, hole) in subs.iter().zip(holes) {
        let piece = if is_closed(s) {
            offset_contour(s, if hole { -distance } else { distance }, join, miter_limit, tol)
        } else if distance != 0.0 {
            let style = Stroke::new(2.0 * distance.abs()).with_join(join).with_miter_limit(miter_limit);
            outline_of(s, &style, tol)
        } else {
            s.clone()
        };
        out.extend(piece.elements().iter().copied());
    }
    out
}

fn kurbo_style(spec: &StrokeSpec) -> Stroke {
    let mut s = Stroke::new(spec.width).with_caps(spec.cap).with_join(spec.join).with_miter_limit(spec.miter_limit);
    if spec.dashes_valid() {
        s = s.with_dashes(spec.dash_offset, spec.dashes.iter().copied());
    }
    s
}

/// Position and outward unit direction at the start or end of an open sub-path.
fn end_frame(sub: &BezPath, at_end: bool) -> Option<(Point, Vec2)> {
    let segs: Vec<PathSeg> = sub.segments().collect();
    let seg = if at_end { segs.last()? } else { segs.first()? };
    let (p, t0) = if at_end { (seg.eval(1.0), 1.0) } else { (seg.eval(0.0), 0.0) };
    for dt in [1e-3, 1e-2, 0.1, 0.5, 1.0] {
        let t = if at_end { t0 - dt } else { t0 + dt };
        let v = p - seg.eval(t);
        let len = v.hypot();
        if len > 1e-9 {
            return Some((p, v / len));
        }
    }
    None
}

fn polygon(mut pts: Vec<Point>) -> BezPath {
    let mut bp = BezPath::new();
    let twice_area: f64 = (0..pts.len()).map(|i| pts[i].to_vec2().cross(pts[(i + 1) % pts.len()].to_vec2())).sum();
    if twice_area < 0.0 {
        pts.reverse();
    }
    for (i, p) in pts.iter().enumerate() {
        if i == 0 {
            bp.move_to(*p);
        } else {
            bp.line_to(*p);
        }
    }
    bp.close_path();
    bp
}

fn arrow_shape(kind: Arrowhead, tip: Point, dir: Vec2, len: f64, tol: f64) -> BezPath {
    let n = Vec2::new(-dir.y, dir.x);
    match kind {
        Arrowhead::None => BezPath::new(),
        Arrowhead::Triangle => polygon(vec![tip, tip - dir * len + n * (len * 0.5), tip - dir * len - n * (len * 0.5)]),
        Arrowhead::Diamond => {
            let c = tip - dir * (len * 0.5);
            polygon(vec![tip, c + n * (len * 0.35), tip - dir * len, c - n * (len * 0.35)])
        }
        Arrowhead::Circle => Circle::new(tip - dir * (len * 0.5), len * 0.5).to_path(tol),
    }
}

/// Builds the fillable outline of `path` stroked with `spec` (Req 12.2, 12.3).
pub fn stroke_outline(path: &BezPath, spec: &StrokeSpec, tol: f64) -> StrokeGeometry {
    let mut g = StrokeGeometry::default();
    if !(spec.width.is_finite() && spec.width > 0.0 && spec.miter_limit.is_finite() && path.is_finite()) {
        return g;
    }
    let half = spec.width * 0.5;
    let subs = split_subpaths(path);
    let holes = hole_flags(&subs);
    let style = kurbo_style(spec);
    for (s, hole) in subs.iter().zip(holes) {
        let closed = is_closed(s);
        let centre = match (closed, spec.align) {
            (true, StrokeAlign::Inside) => offset_contour(s, if hole { half } else { -half }, spec.join, spec.miter_limit, tol),
            (true, StrokeAlign::Outside) => offset_contour(s, if hole { -half } else { half }, spec.join, spec.miter_limit, tol),
            _ => s.clone(),
        };
        if centre.elements().is_empty() {
            continue;
        }
        g.body.extend(outline_of(&centre, &style, tol).elements().iter().copied());
        if !closed {
            for (kind, at_end) in [(spec.start, false), (spec.end, true)] {
                if kind == Arrowhead::None {
                    continue;
                }
                if let Some((tip, dir)) = end_frame(s, at_end) {
                    g.heads.extend(arrow_shape(kind, tip, dir, spec.width * 3.0, tol).elements().iter().copied());
                }
            }
        }
    }
    g
}

/// Converts a `BezPath` to editable sub-paths. Segments with non-zero handles become
/// `Independent` anchors so the shape is preserved exactly.
pub fn bez_to_subpaths(path: &BezPath) -> Vec<SubPath> {
    fn finish(mut sp: SubPath, out: &mut Vec<SubPath>) {
        if sp.closed && sp.anchors.len() > 1 {
            let (first, last) = (sp.anchors[0], sp.anchors[sp.anchors.len() - 1]);
            if (first.pos - last.pos).hypot() < 1e-9 {
                sp.anchors[0].handle_in = last.handle_in;
                sp.anchors.pop();
            }
        }
        for a in &mut sp.anchors {
            a.mode = if a.handle_in == Vec2::ZERO && a.handle_out == Vec2::ZERO {
                AnchorMode::Corner
            } else {
                AnchorMode::Independent
            };
        }
        if sp.anchors.len() > 1 || (sp.closed && !sp.anchors.is_empty()) {
            out.push(sp);
        }
    }
    fn curve(sp: &mut SubPath, c1: Point, c2: Point, p: Point) {
        if let Some(last) = sp.anchors.last_mut() {
            last.handle_out = c1 - last.pos;
        }
        let mut a = Anchor::corner(p);
        a.handle_in = c2 - p;
        sp.anchors.push(a);
    }

    let mut out = Vec::new();
    let mut cur: Option<SubPath> = None;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                if let Some(sp) = cur.take() {
                    finish(sp, &mut out);
                }
                cur = Some(SubPath::new(vec![Anchor::corner(p)], false));
            }
            PathEl::LineTo(p) => {
                if let Some(sp) = cur.as_mut() {
                    sp.anchors.push(Anchor::corner(p));
                }
            }
            PathEl::QuadTo(c, p) => {
                if let Some(sp) = cur.as_mut() {
                    let from = sp.anchors.last().map_or(p, |a| a.pos);
                    curve(sp, from + (c - from) * (2.0 / 3.0), p + (c - p) * (2.0 / 3.0), p);
                }
            }
            PathEl::CurveTo(c1, c2, p) => {
                if let Some(sp) = cur.as_mut() {
                    curve(sp, c1, c2, p);
                }
            }
            PathEl::ClosePath => {
                if let Some(mut sp) = cur.take() {
                    sp.closed = true;
                    finish(sp, &mut out);
                }
            }
        }
    }
    if let Some(sp) = cur.take() {
        finish(sp, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Rect;

    fn square() -> BezPath {
        Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1)
    }

    fn bbox(p: &BezPath) -> Rect {
        p.bounding_box()
    }

    #[test]
    fn inside_stays_inside_and_outside_stays_outside() {
        let mut spec = StrokeSpec::new(10.0);
        spec.align = StrokeAlign::Inside;
        let inside = bbox(&stroke_outline(&square(), &spec, 0.05).body);
        assert!(inside.x0 >= -0.1 && inside.y0 >= -0.1 && inside.x1 <= 100.1 && inside.y1 <= 100.1, "{inside:?}");
        assert!(inside.width() > 99.0);
        spec.align = StrokeAlign::Outside;
        let outside = bbox(&stroke_outline(&square(), &spec, 0.05).body);
        assert!(outside.x0 <= -9.9 && outside.x1 >= 109.9, "{outside:?}");
        spec.align = StrokeAlign::Centre;
        let centre = bbox(&stroke_outline(&square(), &spec, 0.05).body);
        assert!((centre.x0 + 5.0).abs() < 0.1 && (centre.x1 - 105.0).abs() < 0.1);
    }

    #[test]
    fn offset_changes_area_and_collapses() {
        let grown = offset_path(&square(), 5.0, Join::Miter, 4.0, 0.05);
        assert!((grown.area().abs() - 110.0 * 110.0).abs() < 1.0);
        let shrunk = offset_path(&square(), -5.0, Join::Miter, 4.0, 0.05);
        assert!((shrunk.area().abs() - 90.0 * 90.0).abs() < 1.0);
        assert!(offset_path(&square(), -80.0, Join::Miter, 4.0, 0.05).elements().is_empty());
        assert!(offset_path(&square(), f64::NAN, Join::Miter, 4.0, 0.05).elements().is_empty());
    }

    #[test]
    fn dashes_split_the_stroke_and_arrows_are_added() {
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((100.0, 0.0));
        let mut spec = StrokeSpec::new(4.0);
        let solid = stroke_outline(&line, &spec, 0.05);
        spec.dashes = vec![10.0, 10.0];
        let dashed = stroke_outline(&line, &spec, 0.05);
        assert!(split_subpaths(&dashed.body).len() > split_subpaths(&solid.body).len());
        assert!(solid.heads.elements().is_empty());
        spec.end = Arrowhead::Triangle;
        spec.start = Arrowhead::Circle;
        let arrows = stroke_outline(&line, &spec, 0.05);
        let hb = bbox(&arrows.heads);
        assert!(hb.x0 < 0.0 + 1e-6 && hb.x1 > 99.9);
    }

    #[test]
    fn bez_round_trip_preserves_geometry() {
        let sp = SubPath::new(
            vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(10.0, 0.0)), Anchor::corner(Point::new(10.0, 10.0))],
            true,
        );
        let bp = crate::to_bez_path(&sp);
        let back = bez_to_subpaths(&bp);
        assert_eq!(back.len(), 1);
        assert!(back[0].closed);
        assert_eq!(back[0].anchors.len(), 3);
        assert_eq!(crate::to_bez_path(&back[0]).area(), bp.area());
        let circle = Circle::new((0.0, 0.0), 5.0).to_path(0.1);
        let c = bez_to_subpaths(&circle);
        assert_eq!(c.len(), 1);
        assert!((crate::to_bez_path(&c[0]).area() - circle.area()).abs() < 1e-9);
    }
}
