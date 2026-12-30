//! Boolean path operations (Req 10.1).
//!
//! Curves are flattened to [`FLATTEN_TOLERANCE`], combined as polygons with `i_overlay`, and the
//! resulting contours are refit to cubics within [`FIT_TOLERANCE`] so they stay editable.

use i_overlay::core::fill_rule::FillRule as OverlayFill;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use kurbo::{PathEl, Point};
use serde::{Deserialize, Serialize};

use crate::fit::{fit_polyline, DEFAULT_CORNER_ANGLE};
use crate::{to_bez_path, SubPath};

/// Curve flattening tolerance in document units.
pub const FLATTEN_TOLERANCE: f64 = 0.01;
/// Maximum deviation of the refit cubics from the polygon result.
pub const FIT_TOLERANCE: f64 = 0.05;
/// Result contours with a smaller absolute area are discarded as slivers.
const MIN_AREA: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoolOp {
    /// All operands merged.
    Union,
    /// The first operand minus all others.
    Subtract,
    /// The region covered by every operand.
    Intersect,
    /// The region covered by an odd number of operands.
    Exclude,
    /// Split into every distinct face of the arrangement.
    Divide,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

type Contour = Vec<[f64; 2]>;
/// One output shape: an outer contour followed by its holes.
type Shape = Vec<Contour>;

fn overlay_fill(rule: FillRule) -> OverlayFill {
    match rule {
        FillRule::NonZero => OverlayFill::NonZero,
        FillRule::EvenOdd => OverlayFill::EvenOdd,
    }
}

/// Flatten sub-paths to closed polygons (open sub-paths are closed for filling).
pub fn flatten(paths: &[SubPath]) -> Vec<Vec<Point>> {
    let mut out = Vec::new();
    for sp in paths {
        let bp = to_bez_path(sp);
        let mut cur: Vec<Point> = Vec::new();
        let mut finish = |cur: &mut Vec<Point>| {
            if cur.len() > 1 && cur.first() == cur.last() {
                cur.pop();
            }
            if cur.len() >= 3 {
                out.push(std::mem::take(cur));
            } else {
                cur.clear();
            }
        };
        kurbo::flatten(bp.elements().iter().copied(), FLATTEN_TOLERANCE, |el| match el {
            PathEl::MoveTo(p) => {
                finish(&mut cur);
                cur.push(p);
            }
            PathEl::LineTo(p) => cur.push(p),
            PathEl::ClosePath => finish(&mut cur),
            _ => {}
        });
        finish(&mut cur);
    }
    out
}

fn to_contours(paths: &[SubPath]) -> Vec<Contour> {
    flatten(paths)
        .into_iter()
        .filter(|c| c.iter().all(|p| p.x.is_finite() && p.y.is_finite()))
        .map(|c| c.into_iter().map(|p| [p.x, p.y]).collect())
        .collect()
}

fn shapes_to_contours(shapes: &[Shape]) -> Vec<Contour> {
    shapes.iter().flat_map(|s| s.iter().cloned()).collect()
}

fn area(c: &Contour) -> f64 {
    let n = c.len();
    (0..n)
        .map(|i| {
            let (a, b) = (c[i], c[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

fn run(subj: &[Contour], clip: &[Contour], rule: OverlayRule, fill: OverlayFill) -> Vec<Shape> {
    if subj.is_empty() && clip.is_empty() {
        return Vec::new();
    }
    let out: Vec<Shape> = subj.to_vec().overlay(&clip.to_vec(), rule, fill);
    out.into_iter()
        .filter(|s| s.first().is_some_and(|outer| area(outer).abs() >= MIN_AREA))
        .collect()
}

/// Combine flattened operands. Returns one entry per output shape.
fn combine(operands: &[Vec<Contour>], op: BoolOp, rule: FillRule) -> Vec<Shape> {
    let fill = overlay_fill(rule);
    let Some((first, rest)) = operands.split_first() else {
        return Vec::new();
    };
    // Normalise the first operand so every later step sees simple, consistently wound input.
    let mut acc = run(first, &[], OverlayRule::Union, fill);
    let normalised = |shapes: &[Shape]| shapes_to_contours(shapes);
    match op {
        BoolOp::Union | BoolOp::Subtract | BoolOp::Intersect | BoolOp::Exclude => {
            let r = match op {
                BoolOp::Union => OverlayRule::Union,
                BoolOp::Subtract => OverlayRule::Difference,
                BoolOp::Intersect => OverlayRule::Intersect,
                _ => OverlayRule::Xor,
            };
            for o in rest {
                // `acc` is simple output (outer CCW, holes CW), so non-zero is always right for it;
                // the operand uses the caller's rule, which needs a single call. Pre-normalise it.
                let o = shapes_to_contours(&run(o, &[], OverlayRule::Union, fill));
                acc = run(&normalised(&acc), &o, r, OverlayFill::NonZero);
            }
            acc
        }
        BoolOp::Divide => {
            let mut faces: Vec<Vec<Shape>> = Vec::new();
            if !acc.is_empty() {
                faces.push(acc);
            }
            for o in rest {
                let o = shapes_to_contours(&run(o, &[], OverlayRule::Union, fill));
                let mut next: Vec<Vec<Shape>> = Vec::new();
                let mut remaining = o.clone();
                for f in &faces {
                    let fc = normalised(f);
                    let inter = run(&fc, &o, OverlayRule::Intersect, OverlayFill::NonZero);
                    let diff = run(&fc, &o, OverlayRule::Difference, OverlayFill::NonZero);
                    for part in [inter, diff] {
                        if !part.is_empty() {
                            next.push(part);
                        }
                    }
                    remaining = shapes_to_contours(&run(&remaining, &fc, OverlayRule::Difference, OverlayFill::NonZero));
                }
                let rest_shapes = run(&remaining, &[], OverlayRule::Union, OverlayFill::NonZero);
                if !rest_shapes.is_empty() {
                    next.push(rest_shapes);
                }
                faces = next;
            }
            faces.into_iter().flatten().collect()
        }
    }
}

fn shape_to_subpaths(shape: &Shape) -> Vec<SubPath> {
    shape
        .iter()
        .map(|c| {
            let pts: Vec<Point> = c.iter().map(|p| Point::new(p[0], p[1])).collect();
            fit_polyline(&pts, true, FIT_TOLERANCE, DEFAULT_CORNER_ANGLE)
        })
        .filter(|sp| sp.anchors.len() >= 2)
        .collect()
}

/// Boolean of any number of operands, one entry per resulting shape (outer path then holes).
/// An empty vector means the result is empty. Operand 0 is the base for `Subtract`.
pub fn boolean_shapes(operands: &[Vec<SubPath>], op: BoolOp, rule: FillRule) -> Vec<Vec<SubPath>> {
    let flat: Vec<Vec<Contour>> = operands.iter().map(|o| to_contours(o)).collect();
    if flat.iter().any(|f| f.is_empty()) && op == BoolOp::Intersect {
        return Vec::new();
    }
    combine(&flat, op, rule)
        .iter()
        .map(shape_to_subpaths)
        .filter(|s| !s.is_empty())
        .collect()
}

/// Boolean of two operand sets (design signature). For `Divide` all faces are concatenated.
pub fn boolean(a: &[SubPath], b: &[SubPath], op: BoolOp, rule: FillRule) -> Vec<SubPath> {
    boolean_shapes(&[a.to_vec(), b.to_vec()], op, rule).into_iter().flatten().collect()
}

/// Boolean of many operands with all shapes concatenated into one sub-path list.
pub fn boolean_many(operands: &[Vec<SubPath>], op: BoolOp, rule: FillRule) -> Vec<SubPath> {
    boolean_shapes(operands, op, rule).into_iter().flatten().collect()
}

/// Absolute filled area of `paths` after flattening, using `rule`.
pub fn filled_area(paths: &[SubPath], rule: FillRule) -> f64 {
    let c = to_contours(paths);
    run(&c, &[], OverlayRule::Union, overlay_fill(rule))
        .iter()
        .map(|s| s.iter().enumerate().map(|(i, c)| if i == 0 { area(c).abs() } else { -area(c).abs() }).sum::<f64>())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;
    use kurbo::Rect;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<SubPath> {
        vec![primitives::rectangle(Rect::new(x0, y0, x1, y1))]
    }

    fn a(p: &[SubPath]) -> f64 {
        filled_area(p, FillRule::NonZero)
    }

    #[test]
    fn rect_operations_have_expected_areas() {
        let (r1, r2) = (rect(0.0, 0.0, 10.0, 10.0), rect(5.0, 5.0, 15.0, 15.0));
        let g = |op| a(&boolean(&r1, &r2, op, FillRule::NonZero));
        assert!((g(BoolOp::Union) - 175.0).abs() < 1e-6);
        assert!((g(BoolOp::Intersect) - 25.0).abs() < 1e-6);
        assert!((g(BoolOp::Subtract) - 75.0).abs() < 1e-6);
        assert!((g(BoolOp::Exclude) - 150.0).abs() < 1e-6);
        let faces = boolean_shapes(&[r1, r2], BoolOp::Divide, FillRule::NonZero);
        assert_eq!(faces.len(), 3);
        assert!((faces.iter().map(|f| a(f)).sum::<f64>() - 175.0).abs() < 1e-6);
    }

    #[test]
    fn disjoint_intersect_is_empty_and_hole_is_kept() {
        let r1 = rect(0.0, 0.0, 10.0, 10.0);
        assert!(boolean(&r1, &rect(20.0, 20.0, 30.0, 30.0), BoolOp::Intersect, FillRule::NonZero).is_empty());
        let holed = boolean(&r1, &rect(2.0, 2.0, 4.0, 4.0), BoolOp::Subtract, FillRule::NonZero);
        assert_eq!(holed.len(), 2);
        assert!((a(&holed) - 96.0).abs() < 1e-6);
    }

    #[test]
    fn curved_operands_round_trip_within_tolerance() {
        let c1 = vec![primitives::ellipse(Rect::new(0.0, 0.0, 20.0, 20.0))];
        let c2 = vec![primitives::ellipse(Rect::new(10.0, 0.0, 30.0, 20.0))];
        let u = boolean(&c1, &c2, BoolOp::Union, FillRule::NonZero);
        let i = boolean(&c1, &c2, BoolOp::Intersect, FillRule::NonZero);
        let expect = a(&c1) + a(&c2) - a(&i);
        assert!((a(&u) - expect).abs() / expect < 0.01);
        assert!(u.iter().map(|s| s.anchors.len()).sum::<usize>() < 30);
    }

    #[test]
    fn many_operands_subtract_and_union() {
        let ops = vec![rect(0.0, 0.0, 10.0, 10.0), rect(0.0, 0.0, 5.0, 10.0), rect(5.0, 0.0, 10.0, 5.0)];
        assert!((a(&boolean_many(&ops, BoolOp::Subtract, FillRule::NonZero)) - 25.0).abs() < 1e-6);
        assert!((a(&boolean_many(&ops, BoolOp::Union, FillRule::NonZero)) - 100.0).abs() < 1e-6);
        assert!(boolean_many(&[], BoolOp::Union, FillRule::NonZero).is_empty());
    }
}
