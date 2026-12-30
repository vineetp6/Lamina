//! Seamless pattern layouts (Req 15): Grid, Brick by Row, Brick by Column and Hex.
//!
//! Every layout places copies of a tile on a lattice with basis vectors `a` and `b`, so the
//! generated geometry is invariant under translation by `a` or `b` (the pattern period).

use kurbo::{Affine, Point, Rect, Shape, Vec2};
use serde::{Deserialize, Serialize};

use crate::symbol::transform_subpaths;
use crate::{Anchor, SubPath};

/// Most tile copies one call may produce.
pub const MAX_COPIES: usize = 20_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PatternLayout {
    #[default]
    Grid,
    /// Every second row is shifted by half a tile width.
    BrickByRow,
    /// Every second column is shifted by half a tile height.
    BrickByColumn,
    /// Hexagonal packing: rows are half a tile apart horizontally and three quarters of a tile
    /// height apart vertically.
    Hex,
}

/// A layout and its tile cell size.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatternSpec {
    pub layout: PatternLayout,
    pub tile_w: f64,
    pub tile_h: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    /// The tile cell size is not a positive finite number.
    BadTileSize,
    /// The area or tile geometry is not finite.
    NotFinite,
    /// The request would produce more than [`MAX_COPIES`] tiles.
    TooManyCopies,
}

impl std::fmt::Display for PatternError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadTileSize => write!(f, "tile width and height must be positive finite numbers"),
            Self::NotFinite => write!(f, "pattern geometry must be finite"),
            Self::TooManyCopies => write!(f, "the pattern would need more than {MAX_COPIES} tiles"),
        }
    }
}

impl std::error::Error for PatternError {}

impl PatternSpec {
    pub fn new(layout: PatternLayout, tile_w: f64, tile_h: f64) -> Self {
        Self { layout, tile_w, tile_h }
    }

    pub fn validate(&self) -> Result<(), PatternError> {
        let ok = |v: f64| v.is_finite() && v > 1e-6;
        if ok(self.tile_w) && ok(self.tile_h) {
            Ok(())
        } else {
            Err(PatternError::BadTileSize)
        }
    }

    /// Lattice basis `(a, b)`. Tile copies sit at `i*a + j*b` for integers `i` and `j`.
    pub fn period(&self) -> (Vec2, Vec2) {
        let (w, h) = (self.tile_w, self.tile_h);
        match self.layout {
            PatternLayout::Grid => (Vec2::new(w, 0.0), Vec2::new(0.0, h)),
            PatternLayout::BrickByRow => (Vec2::new(w, 0.0), Vec2::new(w / 2.0, h)),
            PatternLayout::BrickByColumn => (Vec2::new(w, h / 2.0), Vec2::new(0.0, h)),
            PatternLayout::Hex => (Vec2::new(w, 0.0), Vec2::new(w / 2.0, 0.75 * h)),
        }
    }

    /// Outline of one hexagonal cell that fills the tile cell (pointy top).
    pub fn hex_cell(&self) -> SubPath {
        let (w, h) = (self.tile_w, self.tile_h);
        let pts = [(w / 2.0, 0.0), (w, h / 4.0), (w, 0.75 * h), (w / 2.0, h), (0.0, 0.75 * h), (0.0, h / 4.0)];
        SubPath::new(pts.iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect(), true)
    }

    /// Bounds of `tile` together with the tile cell.
    pub fn tile_bounds(&self, tile: &[SubPath]) -> Rect {
        let cell = Rect::new(0.0, 0.0, self.tile_w, self.tile_h);
        let mut path = kurbo::BezPath::new();
        for sp in tile.iter().filter(|s| !s.anchors.is_empty()) {
            path.extend(crate::to_bez_path(sp).elements().iter().copied());
        }
        if path.elements().is_empty() {
            cell
        } else {
            cell.union(path.bounding_box())
        }
    }

    /// Offsets of every lattice copy whose bounds (`tile_bounds`) touch `area`, in a stable
    /// order (by `i`, then `j`).
    pub fn offsets_in(&self, area: Rect, tile_bounds: Rect) -> Result<Vec<Vec2>, PatternError> {
        self.validate()?;
        if !(area.is_finite() && tile_bounds.is_finite()) {
            return Err(PatternError::NotFinite);
        }
        let (a, b) = self.period();
        // Offsets p for which tile_bounds + p touches area.
        let reach = Rect::new(
            area.x0 - tile_bounds.x1,
            area.y0 - tile_bounds.y1,
            area.x1 - tile_bounds.x0,
            area.y1 - tile_bounds.y0,
        );
        let det = a.x * b.y - a.y * b.x;
        let to_lattice = |p: Point| ((p.x * b.y - p.y * b.x) / det, (a.x * p.y - a.y * p.x) / det);
        let corners = [
            Point::new(reach.x0, reach.y0),
            Point::new(reach.x1, reach.y0),
            Point::new(reach.x0, reach.y1),
            Point::new(reach.x1, reach.y1),
        ];
        let (mut i0, mut i1, mut j0, mut j1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for c in corners {
            let (i, j) = to_lattice(c);
            i0 = i0.min(i);
            i1 = i1.max(i);
            j0 = j0.min(j);
            j1 = j1.max(j);
        }
        let (i0, i1, j0, j1) = ((i0 - 1e-9).ceil(), (i1 + 1e-9).floor(), (j0 - 1e-9).ceil(), (j1 + 1e-9).floor());
        if i1 < i0 || j1 < j0 {
            return Ok(Vec::new());
        }
        let span = (i1 - i0 + 1.0) * (j1 - j0 + 1.0);
        if !span.is_finite() || span > (MAX_COPIES * 4) as f64 {
            return Err(PatternError::TooManyCopies);
        }
        let mut out = Vec::new();
        let eps = 1e-9 * (1.0 + self.tile_w.max(self.tile_h));
        let mut i = i0;
        while i <= i1 {
            let mut j = j0;
            while j <= j1 {
                let p = a * i + b * j;
                if p.x >= reach.x0 - eps && p.x <= reach.x1 + eps && p.y >= reach.y0 - eps && p.y <= reach.y1 + eps {
                    out.push(p);
                    if out.len() > MAX_COPIES {
                        return Err(PatternError::TooManyCopies);
                    }
                }
                j += 1.0;
            }
            i += 1.0;
        }
        Ok(out)
    }
}

/// Copies of `tile` placed on the lattice so that they cover `area`.
pub fn pattern_geometry(tile: &[SubPath], spec: &PatternSpec, area: Rect) -> Result<Vec<SubPath>, PatternError> {
    let bounds = spec.tile_bounds(tile);
    if !bounds.is_finite() {
        return Err(PatternError::NotFinite);
    }
    let offsets = spec.offsets_in(area, bounds)?;
    let mut out = Vec::with_capacity(offsets.len() * tile.len());
    for o in offsets {
        out.extend(transform_subpaths(Affine::translate(o), tile));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot() -> Vec<SubPath> {
        let pts = [(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 3.0)];
        vec![SubPath::new(pts.iter().map(|(x, y)| Anchor::corner(Point::new(*x, *y))).collect(), true)]
    }

    #[test]
    fn grid_places_one_copy_per_cell() {
        let spec = PatternSpec::new(PatternLayout::Grid, 10.0, 10.0);
        let g = pattern_geometry(&dot(), &spec, Rect::new(0.5, 0.5, 29.5, 19.5)).unwrap();
        assert_eq!(g.len(), 6);
        assert!(g.iter().any(|s| s.anchors[0].pos == Point::new(21.0, 11.0)));
    }

    #[test]
    fn brick_rows_are_offset_by_half_a_tile() {
        let spec = PatternSpec::new(PatternLayout::BrickByRow, 10.0, 5.0);
        let offs = spec.offsets_in(Rect::new(0.0, 0.0, 40.0, 12.0), Rect::new(0.0, 0.0, 10.0, 5.0)).unwrap();
        assert!(offs.iter().any(|o| (o.x - 5.0).abs() < 1e-9 && (o.y - 5.0).abs() < 1e-9));
        assert!(!offs.iter().any(|o| (o.y - 5.0).abs() < 1e-9 && o.x.rem_euclid(10.0) < 1e-9));
        let col = PatternSpec::new(PatternLayout::BrickByColumn, 5.0, 10.0);
        let offs = col.offsets_in(Rect::new(0.0, 0.0, 12.0, 40.0), Rect::new(0.0, 0.0, 5.0, 10.0)).unwrap();
        assert!(offs.iter().any(|o| (o.x - 5.0).abs() < 1e-9 && (o.y - 5.0).abs() < 1e-9));
    }

    #[test]
    fn hex_rows_are_three_quarters_apart() {
        let spec = PatternSpec::new(PatternLayout::Hex, 8.0, 8.0);
        let (a, b) = spec.period();
        assert_eq!((a, b), (Vec2::new(8.0, 0.0), Vec2::new(4.0, 6.0)));
        assert_eq!(spec.hex_cell().anchors.len(), 6);
    }

    #[test]
    fn bad_sizes_and_huge_areas_are_rejected() {
        let bad = PatternSpec::new(PatternLayout::Grid, 0.0, 5.0);
        assert_eq!(pattern_geometry(&dot(), &bad, Rect::new(0.0, 0.0, 9.0, 9.0)), Err(PatternError::BadTileSize));
        let spec = PatternSpec::new(PatternLayout::Grid, 1.0, 1.0);
        assert_eq!(
            pattern_geometry(&dot(), &spec, Rect::new(0.0, 0.0, 1e6, 1e6)),
            Err(PatternError::TooManyCopies)
        );
        assert_eq!(
            pattern_geometry(&dot(), &spec, Rect::new(0.0, 0.0, f64::NAN, 1.0)),
            Err(PatternError::NotFinite)
        );
    }

    #[test]
    fn copies_over_a_shifted_area_are_shifted_by_the_period() {
        for layout in [PatternLayout::Grid, PatternLayout::BrickByRow, PatternLayout::BrickByColumn, PatternLayout::Hex] {
            let spec = PatternSpec::new(layout, 7.0, 5.0);
            let (a, b) = spec.period();
            let shift = a * 2.0 - b * 3.0;
            let area = Rect::new(-25.5, -25.5, 60.5, 45.5);
            let bounds = Rect::new(0.0, 0.0, 7.0, 5.0);
            let base = spec.offsets_in(area, bounds).unwrap();
            let moved = spec.offsets_in(area + shift, bounds).unwrap();
            assert_eq!(base.len(), moved.len());
            for p in &base {
                assert!(moved.iter().any(|m| (*m - (*p + shift)).hypot() < 1e-6));
            }
        }
    }
}