//! Perspective and mesh warps of a bitmap (Req 26.2).
//!
//! The source is sampled at its native resolution with bilinear filtering: every output pixel
//! is mapped back into the source through the inverse homography of the cell that contains it.
//! A quad warp is a mesh of one cell. Corner order is top-left, top-right, bottom-right,
//! bottom-left.

use std::fmt;

/// Largest output side in pixels.
pub const MAX_WARP_SIDE: u32 = 16_384;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WarpError {
    /// The source is empty or its buffer does not match its size.
    BadSource,
    /// A coordinate is not finite.
    NonFinite,
    /// The quad is degenerate or self-intersecting (not convex).
    NotConvex,
    /// The mesh has no cells or the wrong number of points.
    BadMesh,
    /// The warped result would exceed [`MAX_WARP_SIDE`].
    TooLarge,
}

impl fmt::Display for WarpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadSource => "the source bitmap is empty or malformed",
            Self::NonFinite => "a warp coordinate is not finite",
            Self::NotConvex => "the warp quad must be convex and non-degenerate",
            Self::BadMesh => "the warp mesh needs at least one cell and (cols+1)*(rows+1) points",
            Self::TooLarge => "the warped image is too large",
        })
    }
}

impl std::error::Error for WarpError {}

pub type Pt = (f64, f64);

/// A 3x3 projective transform, row-major.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Homography(pub [f64; 9]);

impl Homography {
    /// Maps a point, or `None` when it goes to infinity.
    pub fn apply(&self, (x, y): Pt) -> Option<Pt> {
        let m = &self.0;
        let w = m[6] * x + m[7] * y + m[8];
        if w.abs() < 1e-12 {
            return None;
        }
        Some(((m[0] * x + m[1] * y + m[2]) / w, (m[3] * x + m[4] * y + m[5]) / w))
    }

    pub fn inverse(&self) -> Option<Self> {
        let m = &self.0;
        let c = [
            m[4] * m[8] - m[5] * m[7],
            m[2] * m[7] - m[1] * m[8],
            m[1] * m[5] - m[2] * m[4],
            m[5] * m[6] - m[3] * m[8],
            m[0] * m[8] - m[2] * m[6],
            m[2] * m[3] - m[0] * m[5],
            m[3] * m[7] - m[4] * m[6],
            m[1] * m[6] - m[0] * m[7],
            m[0] * m[4] - m[1] * m[3],
        ];
        let det = m[0] * c[0] + m[1] * c[3] + m[2] * c[6];
        if !det.is_finite() || det.abs() < 1e-18 {
            return None;
        }
        let inv = c.map(|v| v / det);
        inv.iter().all(|v| v.is_finite()).then_some(Self(inv))
    }

    /// The homography taking the unit square (0,0), (1,0), (1,1), (0,1) onto `q`.
    pub fn unit_square_to_quad(q: [Pt; 4]) -> Option<Self> {
        let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = q;
        let dx1 = x1 - x2;
        let dx2 = x3 - x2;
        let dy1 = y1 - y2;
        let dy2 = y3 - y2;
        let sx = x0 - x1 + x2 - x3;
        let sy = y0 - y1 + y2 - y3;
        let (g, h);
        if sx.abs() < 1e-12 && sy.abs() < 1e-12 {
            g = 0.0;
            h = 0.0;
        } else {
            let det = dx1 * dy2 - dx2 * dy1;
            if det.abs() < 1e-12 {
                return None;
            }
            g = (sx * dy2 - dx2 * sy) / det;
            h = (dx1 * sy - sx * dy1) / det;
        }
        let m = [x1 - x0 + g * x1, x3 - x0 + h * x3, x0, y1 - y0 + g * y1, y3 - y0 + h * y3, y0, g, h, 1.0];
        m.iter().all(|v| v.is_finite()).then_some(Self(m))
    }
}

fn cross(o: Pt, a: Pt, b: Pt) -> f64 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

/// True when the four corners form a convex quad with non-zero area.
pub fn quad_is_convex(q: &[Pt; 4]) -> bool {
    let signs: Vec<f64> = (0..4).map(|i| cross(q[i], q[(i + 1) % 4], q[(i + 2) % 4])).collect();
    signs.iter().all(|s| *s > 1e-9) || signs.iter().all(|s| *s < -1e-9)
}

/// A straight-alpha RGBA8 result placed at an integer origin in warp space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warped {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Warped {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }
}

/// A grid of destination points, `(cols + 1) * (rows + 1)` of them, row-major. Cell `(c, r)`
/// maps the source rectangle `c/cols..(c+1)/cols` by `r/rows..(r+1)/rows`.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshWarp {
    pub cols: u32,
    pub rows: u32,
    pub points: Vec<Pt>,
}

impl MeshWarp {
    /// A one-cell mesh from four corners.
    pub fn from_quad(q: [Pt; 4]) -> Self {
        Self { cols: 1, rows: 1, points: vec![q[0], q[1], q[3], q[2]] }
    }

    fn at(&self, c: u32, r: u32) -> Pt {
        self.points[(r * (self.cols + 1) + c) as usize]
    }

    fn validate(&self) -> Result<(), WarpError> {
        if self.cols == 0 || self.rows == 0 || self.cols > 256 || self.rows > 256 {
            return Err(WarpError::BadMesh);
        }
        if self.points.len() != ((self.cols + 1) * (self.rows + 1)) as usize {
            return Err(WarpError::BadMesh);
        }
        if self.points.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
            return Err(WarpError::NonFinite);
        }
        Ok(())
    }

    fn cell_quad(&self, c: u32, r: u32) -> [Pt; 4] {
        [self.at(c, r), self.at(c + 1, r), self.at(c + 1, r + 1), self.at(c, r + 1)]
    }
}

fn sample(src: &[u8], w: u32, h: u32, u: f64, v: f64) -> [u8; 4] {
    // Pixel centres sit at +0.5.
    let fx = (u - 0.5).clamp(0.0, f64::from(w - 1));
    let fy = (v - 0.5).clamp(0.0, f64::from(h - 1));
    let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - f64::from(x0), fy - f64::from(y0));
    let px = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [f64::from(src[i]), f64::from(src[i + 1]), f64::from(src[i + 2]), f64::from(src[i + 3])]
    };
    let (a, b, c, d) = (px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1));
    let wts = [(1.0 - tx) * (1.0 - ty), tx * (1.0 - ty), (1.0 - tx) * ty, tx * ty];
    let alpha: f64 = a[3] * wts[0] + b[3] * wts[1] + c[3] * wts[2] + d[3] * wts[3];
    let mut out = [0u8; 4];
    if alpha > 0.0 {
        // Weight colour by alpha so transparent texels do not bleed their colour.
        for k in 0..3 {
            let v = a[k] * a[3] * wts[0] + b[k] * b[3] * wts[1] + c[k] * c[3] * wts[2] + d[k] * d[3] * wts[3];
            out[k] = (v / alpha).round().clamp(0.0, 255.0) as u8;
        }
    }
    out[3] = alpha.round().clamp(0.0, 255.0) as u8;
    out
}

/// Warps `src` (straight-alpha RGBA8, `w` x `h`) through `mesh`. The result covers the mesh's
/// bounding box; pixels outside the mesh are transparent.
pub fn warp_mesh(src: &[u8], w: u32, h: u32, mesh: &MeshWarp) -> Result<Warped, WarpError> {
    if w == 0 || h == 0 || src.len() as u64 != u64::from(w) * u64::from(h) * 4 {
        return Err(WarpError::BadSource);
    }
    mesh.validate()?;
    let (mut minx, mut miny, mut maxx, mut maxy) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in &mesh.points {
        minx = minx.min(p.0);
        miny = miny.min(p.1);
        maxx = maxx.max(p.0);
        maxy = maxy.max(p.1);
    }
    let (ox, oy) = (minx.floor(), miny.floor());
    let (ow, oh) = ((maxx.ceil() - ox).max(1.0), (maxy.ceil() - oy).max(1.0));
    if ow > f64::from(MAX_WARP_SIDE) || oh > f64::from(MAX_WARP_SIDE) {
        return Err(WarpError::TooLarge);
    }
    let (ow, oh) = (ow as u32, oh as u32);
    let mut out = vec![0u8; (ow as usize) * (oh as usize) * 4];
    let (sw, sh) = (f64::from(w), f64::from(h));
    let (cols, rows) = (f64::from(mesh.cols), f64::from(mesh.rows));
    const EPS: f64 = 1e-6;

    for r in 0..mesh.rows {
        for c in 0..mesh.cols {
            let q = mesh.cell_quad(c, r);
            if !quad_is_convex(&q) {
                continue;
            }
            // Unit square -> cell quad, inverted to go from output back to the cell's own
            // (s, t) in 0..1.
            let Some(inv) = Homography::unit_square_to_quad(q).and_then(|m| m.inverse()) else { continue };
            let bx0 = q.iter().map(|p| p.0).fold(f64::MAX, f64::min).floor().max(ox);
            let bx1 = q.iter().map(|p| p.0).fold(f64::MIN, f64::max).ceil().min(ox + f64::from(ow));
            let by0 = q.iter().map(|p| p.1).fold(f64::MAX, f64::min).floor().max(oy);
            let by1 = q.iter().map(|p| p.1).fold(f64::MIN, f64::max).ceil().min(oy + f64::from(oh));
            let mut y = by0;
            while y < by1 {
                let mut x = bx0;
                while x < bx1 {
                    if let Some((s, t)) = inv.apply((x + 0.5, y + 0.5)) {
                        let e = EPS;
                        if (-e..=1.0 + e).contains(&s) && (-e..=1.0 + e).contains(&t) {
                            let u = (f64::from(c) + s.clamp(0.0, 1.0)) / cols * sw;
                            let v = (f64::from(r) + t.clamp(0.0, 1.0)) / rows * sh;
                            let px = sample(src, w, h, u, v);
                            let i = (((y - oy) as usize) * ow as usize + (x - ox) as usize) * 4;
                            out[i..i + 4].copy_from_slice(&px);
                        }
                    }
                    x += 1.0;
                }
                y += 1.0;
            }
        }
    }
    Ok(Warped { x: ox as i32, y: oy as i32, width: ow, height: oh, rgba: out })
}

/// Perspective-warps `src` onto the convex quad `corners` (TL, TR, BR, BL).
pub fn warp_quad(src: &[u8], w: u32, h: u32, corners: [Pt; 4]) -> Result<Warped, WarpError> {
    if corners.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return Err(WarpError::NonFinite);
    }
    if !quad_is_convex(&corners) {
        return Err(WarpError::NotConvex);
    }
    warp_mesh(src, w, h, &MeshWarp::from_quad(corners))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
        (0..w * h).flat_map(|_| px).collect()
    }

    #[test]
    fn identity_quad_reproduces_the_source() {
        let (w, h) = (8u32, 6u32);
        let src: Vec<u8> = (0..w * h).flat_map(|i| [(i * 3) as u8, (i * 5) as u8, 7, 255]).collect();
        let q = [(0.0, 0.0), (8.0, 0.0), (8.0, 6.0), (0.0, 6.0)];
        let out = warp_quad(&src, w, h, q).unwrap();
        assert_eq!((out.x, out.y, out.width, out.height), (0, 0, 8, 6));
        assert_eq!(out.rgba, src);
    }

    #[test]
    fn homography_maps_corners_and_inverts() {
        let q = [(10.0, 10.0), (110.0, 20.0), (90.0, 90.0), (0.0, 70.0)];
        let m = Homography::unit_square_to_quad(q).unwrap();
        for (u, c) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].iter().zip(q) {
            let p = m.apply(*u).unwrap();
            assert!((p.0 - c.0).abs() < 1e-9 && (p.1 - c.1).abs() < 1e-9);
        }
        let back = m.inverse().unwrap().apply(q[2]).unwrap();
        assert!((back.0 - 1.0).abs() < 1e-9 && (back.1 - 1.0).abs() < 1e-9);
    }

    #[test]
    fn perspective_quad_covers_inside_and_leaves_outside_clear() {
        let src = solid(16, 16, [200, 100, 50, 255]);
        let q = [(10.0, 0.0), (40.0, 5.0), (40.0, 35.0), (10.0, 40.0)];
        let out = warp_quad(&src, 16, 16, q).unwrap();
        // Centre is opaque with the source colour; the top-left of the bbox is outside.
        let c = out.pixel(out.width / 2 - 1, out.height / 2);
        assert_eq!(c, [200, 100, 50, 255]);
        assert_eq!(out.pixel(out.width - 1, 0)[3], 0);
    }

    #[test]
    fn bilinear_blends_between_texels() {
        let src = vec![0, 0, 0, 255, 255, 255, 255, 255];
        let q = [(0.0, 0.0), (8.0, 0.0), (8.0, 1.0), (0.0, 1.0)];
        let out = warp_quad(&src, 2, 1, q).unwrap();
        let mid = out.pixel(3, 0)[0];
        assert!(mid > 0 && mid < 255);
        assert!(out.pixel(4, 0)[0] >= mid);
    }

    #[test]
    fn rejects_bad_input() {
        let src = solid(2, 2, [1, 2, 3, 255]);
        let bow = [(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)];
        assert_eq!(warp_quad(&src, 2, 2, bow), Err(WarpError::NotConvex));
        assert_eq!(warp_quad(&src[..4], 2, 2, [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]), Err(WarpError::BadSource));
        assert_eq!(warp_quad(&src, 2, 2, [(f64::NAN, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]), Err(WarpError::NonFinite));
        let huge = [(0.0, 0.0), (1e6, 0.0), (1e6, 10.0), (0.0, 10.0)];
        assert_eq!(warp_quad(&src, 2, 2, huge), Err(WarpError::TooLarge));
        let m = MeshWarp { cols: 2, rows: 1, points: vec![(0.0, 0.0)] };
        assert_eq!(warp_mesh(&src, 2, 2, &m), Err(WarpError::BadMesh));
    }

    #[test]
    fn mesh_warp_maps_each_cell() {
        // Left half red, right half blue, mapped onto a 2-cell mesh of the same size.
        let src: Vec<u8> =
            (0..32u32).flat_map(|i| if i % 8 < 4 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).collect();
        let mesh = MeshWarp {
            cols: 2,
            rows: 1,
            points: vec![(0.0, 0.0), (4.0, 0.0), (8.0, 0.0), (0.0, 4.0), (4.0, 4.0), (8.0, 4.0)],
        };
        let out = warp_mesh(&src, 8, 4, &mesh).unwrap();
        assert_eq!(out.pixel(1, 1), [255, 0, 0, 255]);
        assert_eq!(out.pixel(6, 1), [0, 0, 255, 255]);
    }
}
