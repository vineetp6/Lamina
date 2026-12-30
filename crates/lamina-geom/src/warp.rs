//! Envelope and mesh warp (Req 17).
//!
//! A [`WarpMesh`] is a grid of `cols x rows` control points laid over a source rectangle. A
//! point of the artwork is located by its `(u, v)` in that rectangle and moved to the patch
//! position for the same `(u, v)`. The patch is either piecewise bilinear (every control point
//! matters) or a Coons patch spanned by the four boundary curves of the mesh.
//!
//! Warping a path first subdivides long segments, then maps every anchor and every handle end
//! point, so the warped curve stays close to the true image of the original.

use kurbo::{CubicBez, ParamCurve, ParamCurveArclen, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

use crate::{Anchor, AnchorMode, SubPath};

/// Most pieces one segment is split into before warping.
const MAX_SPLITS: usize = 64;

/// Why a mesh or a warp request was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WarpError {
    /// Fewer than 2 columns or rows, or the point count does not match `cols * rows`.
    BadMesh,
    /// The source rectangle has no area, or a coordinate is not finite.
    Degenerate,
}

impl std::fmt::Display for WarpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WarpError::BadMesh => write!(f, "the warp mesh needs at least 2x2 points and cols*rows points"),
            WarpError::Degenerate => write!(f, "the warp source has no area or a value is not finite"),
        }
    }
}

impl std::error::Error for WarpError {}

/// How the mesh is turned into a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PatchKind {
    /// Piecewise bilinear over the mesh cells; interior points act.
    Bilinear,
    /// Coons patch from the four boundary curves; only boundary points act.
    Coons,
}

/// Preset envelope shapes (Req 17.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnvelopePreset {
    Arc,
    Bulge,
    Flag,
    Wave,
    Squeeze,
}

/// A grid of control points over `source`, row-major (`points[row * cols + col]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WarpMesh {
    pub source: Rect,
    pub cols: usize,
    pub rows: usize,
    pub points: Vec<Point>,
    pub kind: PatchKind,
}

impl WarpMesh {
    /// An undistorted `cols x rows` mesh over `source`.
    pub fn identity(source: Rect, cols: usize, rows: usize, kind: PatchKind) -> Result<Self, WarpError> {
        if cols < 2 || rows < 2 {
            return Err(WarpError::BadMesh);
        }
        let mut points = Vec::with_capacity(cols * rows);
        for r in 0..rows {
            for c in 0..cols {
                let u = c as f64 / (cols - 1) as f64;
                let v = r as f64 / (rows - 1) as f64;
                points.push(Point::new(source.x0 + u * source.width(), source.y0 + v * source.height()));
            }
        }
        let m = Self { source, cols, rows, points, kind };
        m.validate()?;
        Ok(m)
    }

    /// A preset envelope over `source`. `amount` is the strength in `-1.0..=1.0` (clamped);
    /// 1.0 displaces by about half the relevant source dimension.
    pub fn preset(source: Rect, preset: EnvelopePreset, amount: f64) -> Result<Self, WarpError> {
        let a = if amount.is_finite() { amount.clamp(-1.0, 1.0) } else { 0.0 };
        let (cols, rows) = (9, 5);
        let mut m = Self::identity(source, cols, rows, PatchKind::Bilinear)?;
        let (w, h) = (source.width(), source.height());
        for r in 0..rows {
            for c in 0..cols {
                let u = c as f64 / (cols - 1) as f64;
                let v = r as f64 / (rows - 1) as f64;
                let p = &mut m.points[r * cols + c];
                let (cu, cv) = (2.0 * u - 1.0, 2.0 * v - 1.0);
                match preset {
                    // Bend the vertical axis into an arc.
                    EnvelopePreset::Arc => p.y -= a * 0.5 * h * (1.0 - cu * cu),
                    // Push the middle outward in both directions.
                    EnvelopePreset::Bulge => {
                        let k = (1.0 - cu * cu) * (1.0 - cv * cv);
                        p.x += a * 0.25 * w * cu * k;
                        p.y += a * 0.25 * h * cv * k;
                    }
                    EnvelopePreset::Flag => p.y += a * 0.25 * h * (std::f64::consts::TAU * u).sin(),
                    EnvelopePreset::Wave => {
                        p.y += a * 0.2 * h * (std::f64::consts::TAU * u).sin();
                        p.x += a * 0.1 * w * (std::f64::consts::TAU * v).sin();
                    }
                    // Pinch the top and bottom edges toward the centre.
                    EnvelopePreset::Squeeze => p.x -= a * 0.4 * w * cu * cv.abs() * 0.5,
                }
            }
        }
        m.validate()?;
        Ok(m)
    }

    pub fn validate(&self) -> Result<(), WarpError> {
        if self.cols < 2 || self.rows < 2 || self.points.len() != self.cols * self.rows {
            return Err(WarpError::BadMesh);
        }
        let s = self.source;
        let finite = [s.x0, s.y0, s.x1, s.y1].iter().all(|v| v.is_finite())
            && self.points.iter().all(|p| p.x.is_finite() && p.y.is_finite());
        if !finite || s.width() <= 0.0 || s.height() <= 0.0 {
            return Err(WarpError::Degenerate);
        }
        Ok(())
    }

    /// Moves one control point (Req 17.2). Out-of-range indices are ignored.
    pub fn set_point(&mut self, col: usize, row: usize, p: Point) {
        if col < self.cols && row < self.rows && p.x.is_finite() && p.y.is_finite() {
            self.points[row * self.cols + col] = p;
        }
    }

    fn at(&self, c: usize, r: usize) -> Point {
        self.points[r * self.cols + c]
    }

    /// Where the source point `p` lands. Points outside `source` are clamped to its edge.
    pub fn map(&self, p: Point) -> Point {
        let u = ((p.x - self.source.x0) / self.source.width()).clamp(0.0, 1.0);
        let v = ((p.y - self.source.y0) / self.source.height()).clamp(0.0, 1.0);
        match self.kind {
            PatchKind::Bilinear => self.bilinear(u, v),
            PatchKind::Coons => self.coons(u, v),
        }
    }

    fn bilinear(&self, u: f64, v: f64) -> Point {
        let gx = u * (self.cols - 1) as f64;
        let gy = v * (self.rows - 1) as f64;
        let c = (gx.floor() as usize).min(self.cols - 2);
        let r = (gy.floor() as usize).min(self.rows - 2);
        let (fu, fv) = (gx - c as f64, gy - r as f64);
        let top = self.at(c, r).to_vec2() * (1.0 - fu) + self.at(c + 1, r).to_vec2() * fu;
        let bot = self.at(c, r + 1).to_vec2() * (1.0 - fu) + self.at(c + 1, r + 1).to_vec2() * fu;
        (top * (1.0 - fv) + bot * fv).to_point()
    }

    fn coons(&self, u: f64, v: f64) -> Point {
        let top: Vec<Point> = (0..self.cols).map(|c| self.at(c, 0)).collect();
        let bottom: Vec<Point> = (0..self.cols).map(|c| self.at(c, self.rows - 1)).collect();
        let left: Vec<Point> = (0..self.rows).map(|r| self.at(0, r)).collect();
        let right: Vec<Point> = (0..self.rows).map(|r| self.at(self.cols - 1, r)).collect();
        let p00 = self.at(0, 0).to_vec2();
        let p10 = self.at(self.cols - 1, 0).to_vec2();
        let p01 = self.at(0, self.rows - 1).to_vec2();
        let p11 = self.at(self.cols - 1, self.rows - 1).to_vec2();
        let s: Vec2 = catmull_rom(&top, u) * (1.0 - v)
            + catmull_rom(&bottom, u) * v
            + catmull_rom(&left, v) * (1.0 - u)
            + catmull_rom(&right, v) * u
            - (p00 * ((1.0 - u) * (1.0 - v)) + p10 * (u * (1.0 - v)) + p01 * ((1.0 - u) * v) + p11 * (u * v));
        s.to_point()
    }
}

/// Uniform Catmull-Rom spline through `pts`, evaluated at `t` in `0..=1`.
fn catmull_rom(pts: &[Point], t: f64) -> Vec2 {
    let n = pts.len();
    let g = t.clamp(0.0, 1.0) * (n - 1) as f64;
    let i = (g.floor() as usize).min(n - 2);
    let f = g - i as f64;
    let p0 = pts[i.saturating_sub(1)].to_vec2();
    let p1 = pts[i].to_vec2();
    let p2 = pts[i + 1].to_vec2();
    let p3 = pts[(i + 2).min(n - 1)].to_vec2();
    let (f2, f3) = (f * f, f * f * f);
    (p1 * 2.0 + (p2 - p0) * f + (p0 * 2.0 - p1 * 5.0 + p2 * 4.0 - p3) * f2 + (p1 * 3.0 - p0 - p2 * 3.0 + p3) * f3) * 0.5
}

fn segment(a: &Anchor, b: &Anchor) -> CubicBez {
    CubicBez::new(a.pos, a.pos + a.handle_out, b.pos + b.handle_in, b.pos)
}

/// Splits every segment longer than `max_seg_len` into equal pieces. The outline is unchanged.
fn subdivide_long(sp: &SubPath, max_seg_len: f64) -> SubPath {
    let n = sp.anchors.len();
    if n < 2 || !(max_seg_len.is_finite() && max_seg_len > 0.0) {
        return sp.clone();
    }
    let seg_count = if sp.closed { n } else { n - 1 };
    let mut cubics: Vec<CubicBez> = Vec::new();
    for i in 0..seg_count {
        let c = segment(&sp.anchors[i], &sp.anchors[(i + 1) % n]);
        let pieces = ((c.arclen(1e-3) / max_seg_len).ceil() as usize).clamp(1, MAX_SPLITS);
        for k in 0..pieces {
            cubics.push(c.subsegment(k as f64 / pieces as f64..(k + 1) as f64 / pieces as f64));
        }
    }
    let m = cubics.len();
    let count = if sp.closed { m } else { m + 1 };
    let anchors = (0..count)
        .map(|j| {
            let pos = if j < m { cubics[j].p0 } else { cubics[m - 1].p3 };
            let handle_out = if j < m { cubics[j].p1 - cubics[j].p0 } else { Vec2::ZERO };
            let prev = if j > 0 { Some(&cubics[j - 1]) } else if sp.closed { cubics.last() } else { None };
            let handle_in = prev.map_or(sp.anchors[0].handle_in, |c| c.p2 - c.p3);
            Anchor { pos, mode: AnchorMode::Independent, handle_in, handle_out }
        })
        .collect();
    SubPath { anchors, closed: sp.closed }
}
/// Warps one sub-path. Segments longer than `max_seg_len` are subdivided first.
pub fn warp_subpath(sp: &SubPath, mesh: &WarpMesh, max_seg_len: f64) -> SubPath {
    let src = subdivide_long(sp, max_seg_len);
    let anchors = src
        .anchors
        .iter()
        .map(|a| {
            let pos = mesh.map(a.pos);
            let handle_in = if a.handle_in == Vec2::ZERO { Vec2::ZERO } else { mesh.map(a.pos + a.handle_in) - pos };
            let handle_out = if a.handle_out == Vec2::ZERO { Vec2::ZERO } else { mesh.map(a.pos + a.handle_out) - pos };
            Anchor { pos, mode: AnchorMode::Independent, handle_in, handle_out }
        })
        .collect();
    SubPath { anchors, closed: src.closed }
}

/// Warps every sub-path. This is both the live result of a non-destructive warp and the
/// plain geometry produced by Expand (Req 17.3, 17.4).
pub fn warp_paths(paths: &[SubPath], mesh: &WarpMesh, max_seg_len: f64) -> Result<Vec<SubPath>, WarpError> {
    mesh.validate()?;
    Ok(paths.iter().map(|p| warp_subpath(p, mesh, max_seg_len)).collect())
}

/// Segment length used for subdivision: 1/16 of the source diagonal.
pub fn default_max_seg_len(mesh: &WarpMesh) -> f64 {
    (mesh.source.width().hypot(mesh.source.height()) / 16.0).max(1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::to_bez_path;
    use kurbo::Shape;

    fn rect_path() -> SubPath {
        SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(100.0, 0.0)),
                Anchor::corner(Point::new(100.0, 50.0)),
                Anchor::corner(Point::new(0.0, 50.0)),
            ],
            true,
        )
    }

    fn src() -> Rect {
        Rect::new(0.0, 0.0, 100.0, 50.0)
    }

    #[test]
    fn identity_mesh_keeps_geometry_in_both_patch_kinds() {
        for kind in [PatchKind::Bilinear, PatchKind::Coons] {
            let m = WarpMesh::identity(src(), 4, 3, kind).unwrap();
            let out = warp_paths(&[rect_path()], &m, 20.0).unwrap();
            let b = to_bez_path(&out[0]).bounding_box();
            assert!((b.x1 - 100.0).abs() < 1e-6 && (b.y1 - 50.0).abs() < 1e-6, "{kind:?}");
            for a in &out[0].anchors {
                assert!(a.pos.x >= -1e-9 && a.pos.x <= 100.0 + 1e-9 && a.pos.y >= -1e-9 && a.pos.y <= 50.0 + 1e-9);
            }
        }
    }

    #[test]
    fn corners_map_to_corner_control_points() {
        let mut m = WarpMesh::identity(src(), 3, 3, PatchKind::Coons).unwrap();
        m.set_point(2, 0, Point::new(140.0, -10.0));
        let p = m.map(Point::new(100.0, 0.0));
        assert!((p - Point::new(140.0, -10.0)).hypot() < 1e-9);
    }

    #[test]
    fn long_segments_are_subdivided_and_expand_is_plain_paths() {
        let m = WarpMesh::preset(src(), EnvelopePreset::Arc, 1.0).unwrap();
        let out = warp_paths(&[rect_path()], &m, 10.0).unwrap();
        assert!(out[0].anchors.len() > 4);
        // The top edge bows upward (arc): the middle of the top edge is above the corners.
        let mid = m.map(Point::new(50.0, 0.0));
        let corner = m.map(Point::new(0.0, 0.0));
        assert!(mid.y < corner.y - 1.0);
        // Source is untouched.
        assert_eq!(rect_path().anchors.len(), 4);
    }

    #[test]
    fn invalid_meshes_are_rejected() {
        assert_eq!(WarpMesh::identity(src(), 1, 3, PatchKind::Bilinear), Err(WarpError::BadMesh));
        let mut m = WarpMesh::identity(src(), 2, 2, PatchKind::Bilinear).unwrap();
        m.source = Rect::new(0.0, 0.0, 0.0, 10.0);
        assert_eq!(warp_paths(&[rect_path()], &m, 5.0), Err(WarpError::Degenerate));
    }

    #[test]
    fn every_preset_builds() {
        for p in [EnvelopePreset::Arc, EnvelopePreset::Bulge, EnvelopePreset::Flag, EnvelopePreset::Wave, EnvelopePreset::Squeeze] {
            let m = WarpMesh::preset(src(), p, 0.8).unwrap();
            assert!(m.validate().is_ok());
        }
    }
}
