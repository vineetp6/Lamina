//! Geometry helpers for Symbols (Req 14): moving paths under an affine map and the text form
//! used to store a per-instance transform override.

use kurbo::Affine;

use crate::{Anchor, SubPath};

/// Applies `a` to every anchor and handle of `sp`.
pub fn transform_subpath(a: Affine, sp: &SubPath) -> SubPath {
    let anchors = sp
        .anchors
        .iter()
        .map(|an| {
            let p = a * an.pos;
            Anchor {
                pos: p,
                mode: an.mode,
                handle_in: a * (an.pos + an.handle_in) - p,
                handle_out: a * (an.pos + an.handle_out) - p,
            }
        })
        .collect();
    SubPath::new(anchors, sp.closed)
}

/// Applies `a` to every path in `sps`.
pub fn transform_subpaths(a: Affine, sps: &[SubPath]) -> Vec<SubPath> {
    sps.iter().map(|s| transform_subpath(a, s)).collect()
}

/// Six affine coefficients as comma separated text (round-trips exactly).
pub fn format_affine(a: Affine) -> String {
    a.as_coeffs().iter().map(|c| format!("{c:?}")).collect::<Vec<_>>().join(",")
}

/// Parses [`format_affine`] output. Returns `None` unless there are six finite numbers.
pub fn parse_affine(s: &str) -> Option<Affine> {
    let mut c = [0.0f64; 6];
    let mut parts = s.split(',');
    for slot in &mut c {
        let v: f64 = parts.next()?.trim().parse().ok()?;
        if !v.is_finite() {
            return None;
        }
        *slot = v;
    }
    parts.next().is_none().then(|| Affine::new(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Point, Vec2};

    #[test]
    fn transform_moves_positions_and_rotates_handles() {
        let mut a = Anchor::smooth(Point::new(1.0, 0.0));
        a.handle_out = Vec2::new(1.0, 0.0);
        let sp = SubPath::new(vec![a], false);
        let r = transform_subpath(Affine::translate((5.0, 0.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2), &sp);
        assert!((r.anchors[0].pos - Point::new(5.0, 1.0)).hypot() < 1e-12);
        assert!((r.anchors[0].handle_out - Vec2::new(0.0, 1.0)).hypot() < 1e-12);
    }

    #[test]
    fn affine_text_round_trips_and_rejects_garbage() {
        let a = Affine::new([1.5, 0.25, -3.0, 2.0, 0.1, 1e-9]);
        assert_eq!(parse_affine(&format_affine(a)), Some(a));
        assert_eq!(parse_affine("1,2,3"), None);
        assert_eq!(parse_affine("1,2,3,4,5,6,7"), None);
        assert_eq!(parse_affine("1,2,3,4,5,NaN"), None);
    }
}
