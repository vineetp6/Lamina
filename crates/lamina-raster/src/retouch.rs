//! Retouching tools (Req 32): Clone Stamp, Healing Brush, Spot Healing, Liquify, Puppet Warp,
//! Mesh Transform and Perspective Crop, plus the pluggable Inpainting hook.
//!
//! Every function takes straight-alpha RGBA8 pixels and returns a new image, so each tool is a
//! pure edit that the document layer can record as one command. Coordinates are layer pixels.
//! An optional [`Selection`] limits where an edit lands (its coverage scales the result).

use std::fmt;
use std::sync::Arc;

use crate::import::MAX_DIMENSION;
use crate::perspective::{quad_is_convex, warp_mesh, Homography, MeshWarp, Pt, MAX_WARP_SIDE};
use crate::selection::Selection;
use crate::tiled::RasterImage;

/// Largest brush radius in pixels.
pub const MAX_RADIUS: f64 = 2048.0;
/// Largest stroke, in dabs.
const MAX_DABS: usize = 200_000;
/// Largest coordinate magnitude accepted.
const MAX_COORD: f64 = 1.0e6;
/// Largest output of a perspective crop, in pixels.
const MAX_CROP_PIXELS: u64 = 64 * 1024 * 1024;

/// An invalid parameter or an operation that cannot be carried out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetouchError(pub String);

impl fmt::Display for RetouchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RetouchError {}

type Result<T> = std::result::Result<T, RetouchError>;

fn bad<T>(s: &str) -> Result<T> {
    Err(RetouchError(s.into()))
}

impl From<crate::perspective::WarpError> for RetouchError {
    fn from(e: crate::perspective::WarpError) -> Self {
        Self(e.to_string())
    }
}

impl From<crate::tiled::RasterError> for RetouchError {
    fn from(e: crate::tiled::RasterError) -> Self {
        Self(e.to_string())
    }
}

// ----- pixel helpers -------------------------------------------------------------------------

/// Premultiplied pixel: colour channels already scaled by alpha, all in 0..=255.
type Px = [f32; 4];

fn load(img: &RasterImage, x: u32, y: u32) -> Px {
    let p = img.pixel(x, y);
    let a = f32::from(p[3]);
    let k = a / 255.0;
    [f32::from(p[0]) * k, f32::from(p[1]) * k, f32::from(p[2]) * k, a]
}

fn store(p: Px) -> [u8; 4] {
    let a = p[3].clamp(0.0, 255.0);
    if a <= 0.0 {
        return [0; 4];
    }
    let k = 255.0 / a;
    let c = |v: f32| (v * k).round().clamp(0.0, 255.0) as u8;
    [c(p[0]), c(p[1]), c(p[2]), a.round() as u8]
}

fn lerp_px(a: Px, b: Px, t: f32) -> Px {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t]
}

fn put(out: &mut [u8], w: u32, x: u32, y: u32, px: [u8; 4]) {
    let i = (y as usize * w as usize + x as usize) * 4;
    out[i..i + 4].copy_from_slice(&px);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// Pixels beyond the border repeat the border pixel.
    Clamp,
    /// Pixels beyond the border are transparent.
    Clear,
}

/// Bilinear sample at the continuous position (`x`, `y`); pixel centres are at +0.5.
fn sample(img: &RasterImage, x: f64, y: f64, edge: Edge) -> Px {
    let (w, h) = (i64::from(img.width()), i64::from(img.height()));
    let (fx, fy) = (x - 0.5, y - 0.5);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = ((fx - x0) as f32, (fy - y0) as f32);
    let (ix, iy) = (x0 as i64, y0 as i64);
    let get = |px: i64, py: i64| -> Px {
        if px >= 0 && py >= 0 && px < w && py < h {
            load(img, px as u32, py as u32)
        } else if edge == Edge::Clamp {
            load(img, px.clamp(0, w - 1) as u32, py.clamp(0, h - 1) as u32)
        } else {
            [0.0; 4]
        }
    };
    let top = lerp_px(get(ix, iy), get(ix + 1, iy), tx);
    let bottom = lerp_px(get(ix, iy + 1), get(ix + 1, iy + 1), tx);
    lerp_px(top, bottom, ty)
}

fn straight_rgb(p: Px) -> [f32; 3] {
    if p[3] <= 0.0 {
        return [0.0; 3];
    }
    let k = 255.0 / p[3];
    [p[0] * k, p[1] * k, p[2] * k]
}

fn finite(p: Pt) -> bool {
    p.0.is_finite() && p.1.is_finite() && p.0.abs() <= MAX_COORD && p.1.abs() <= MAX_COORD
}

/// Blends `edited` over `base` by the selection coverage. Without a selection `edited` is used.
fn mask_blend(base: &RasterImage, edited: RasterImage, sel: Option<&Selection>) -> Result<RasterImage> {
    let Some(sel) = sel else { return Ok(edited) };
    check_selection(base, sel)?;
    let (w, h) = (base.width(), base.height());
    let mut out = edited.rgba().to_vec();
    for y in 0..h {
        for x in 0..w {
            match sel.get(x, y) {
                255 => {}
                0 => put(&mut out, w, x, y, base.pixel(x, y)),
                s => {
                    let p = lerp_px(load(base, x, y), load(&edited, x, y), f32::from(s) / 255.0);
                    put(&mut out, w, x, y, store(p));
                }
            }
        }
    }
    Ok(RasterImage::from_rgba(w, h, out)?)
}

fn check_selection(img: &RasterImage, sel: &Selection) -> Result<()> {
    if sel.width() != img.width() || sel.height() != img.height() {
        return bad("the selection does not match the layer size");
    }
    Ok(())
}

// ----- brush coverage ------------------------------------------------------------------------

/// Brush settings shared by Clone Stamp and Healing Brush.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushStroke {
    /// Stroke path in layer pixels. One point is a single dab.
    pub points: Vec<Pt>,
    pub radius: f64,
    /// 0 is fully soft, 1 has a hard edge.
    pub hardness: f64,
    pub opacity: f64,
}

fn falloff(d: f64, r: f64, hardness: f64) -> f32 {
    let t = d / r;
    if t >= 1.0 {
        0.0
    } else if t <= hardness {
        1.0
    } else {
        let u = (t - hardness) / (1.0 - hardness);
        (1.0 - u * u * (3.0 - 2.0 * u)) as f32
    }
}

fn check_path(points: &[Pt], radius: f64) -> Result<()> {
    if points.is_empty() || points.len() > MAX_DABS {
        return bad("a stroke needs between 1 and 200000 points");
    }
    if !points.iter().all(|&p| finite(p)) {
        return bad("stroke points must be finite");
    }
    if !(radius.is_finite() && radius > 0.0 && radius <= MAX_RADIUS) {
        return bad("the radius must be between 0 and 2048 pixels");
    }
    Ok(())
}

/// Points spaced a fraction of the radius apart along the path.
fn dab_positions(points: &[Pt], radius: f64) -> Result<Vec<Pt>> {
    let step = (radius * 0.2).max(0.5);
    let mut out = vec![points[0]];
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let len = (b.0 - a.0).hypot(b.1 - a.1);
        let n = (len / step).ceil().max(1.0) as usize;
        if out.len() + n > MAX_DABS {
            return bad("the stroke is too long");
        }
        for i in 1..=n {
            let t = i as f64 / n as f64;
            out.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
        }
    }
    Ok(out)
}

/// Per-pixel brush coverage over the part of the image the stroke touches.
struct Coverage {
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    data: Vec<f32>,
}

impl Coverage {
    fn at(&self, x: u32, y: u32) -> f32 {
        self.data[((y - self.y0) * self.w + (x - self.x0)) as usize]
    }
}

fn coverage(img: &RasterImage, stroke: &BrushStroke, sel: Option<&Selection>) -> Result<Option<Coverage>> {
    check_path(&stroke.points, stroke.radius)?;
    if !(0.0..=1.0).contains(&stroke.hardness) || !(0.0..=1.0).contains(&stroke.opacity) {
        return bad("hardness and opacity must be between 0 and 1");
    }
    if let Some(s) = sel {
        check_selection(img, s)?;
    }
    let (iw, ih) = (f64::from(img.width()), f64::from(img.height()));
    let dabs = dab_positions(&stroke.points, stroke.radius)?;
    let r = stroke.radius;
    let fold = |f: fn(f64, f64) -> f64, init: f64, g: fn(&Pt) -> f64, pad: f64| dabs.iter().fold(init, |a, p| f(a, g(p) + pad));
    let x0 = fold(f64::min, f64::MAX, |p| p.0, -r).floor().max(0.0);
    let y0 = fold(f64::min, f64::MAX, |p| p.1, -r).floor().max(0.0);
    let x1 = fold(f64::max, f64::MIN, |p| p.0, r).ceil().min(iw);
    let y1 = fold(f64::max, f64::MIN, |p| p.1, r).ceil().min(ih);
    if x1 <= x0 || y1 <= y0 {
        return Ok(None);
    }
    let (x0, y0, w, h) = (x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32);
    let mut cov = Coverage { x0, y0, w, h, data: vec![0.0; w as usize * h as usize] };
    for d in &dabs {
        let bx0 = ((d.0 - r).floor().max(f64::from(x0))) as u32;
        let by0 = ((d.1 - r).floor().max(f64::from(y0))) as u32;
        let bx1 = ((d.0 + r).ceil().min(f64::from(x0 + w))) as u32;
        let by1 = ((d.1 + r).ceil().min(f64::from(y0 + h))) as u32;
        for y in by0..by1 {
            for x in bx0..bx1 {
                let dist = (f64::from(x) + 0.5 - d.0).hypot(f64::from(y) + 0.5 - d.1);
                let c = falloff(dist, r, stroke.hardness) * stroke.opacity as f32;
                let i = ((y - y0) * w + (x - x0)) as usize;
                if c > cov.data[i] {
                    cov.data[i] = c;
                }
            }
        }
    }
    if let Some(s) = sel {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let i = ((y - y0) * w + (x - x0)) as usize;
                cov.data[i] *= f32::from(s.get(x, y)) / 255.0;
            }
        }
    }
    Ok(Some(cov))
}

fn check_offset(offset: Pt) -> Result<()> {
    if !finite(offset) {
        return bad("the clone source must be a finite offset");
    }
    Ok(())
}

// ----- clone stamp ---------------------------------------------------------------------------

/// Clone Stamp: copies pixels from `offset` away (source = target + offset) through a soft
/// brush mask. The source is read from the unedited image, so strokes never feed back.
pub fn clone_stamp(img: &RasterImage, stroke: &BrushStroke, offset: Pt, sel: Option<&Selection>) -> Result<RasterImage> {
    check_offset(offset)?;
    let Some(cov) = coverage(img, stroke, sel)? else { return Ok(img.clone()) };
    let mut out = img.rgba().to_vec();
    for y in cov.y0..cov.y0 + cov.h {
        for x in cov.x0..cov.x0 + cov.w {
            let c = cov.at(x, y);
            if c <= 0.0 {
                continue;
            }
            let src = sample(img, f64::from(x) + 0.5 + offset.0, f64::from(y) + 0.5 + offset.1, Edge::Clear);
            put(&mut out, img.width(), x, y, store(lerp_px(load(img, x, y), src, c)));
        }
    }
    Ok(RasterImage::from_rgba(img.width(), img.height(), out)?)
}

// ----- healing -------------------------------------------------------------------------------

const HEAL_MAX_ITERS: usize = 1500;
const HEAL_TOLERANCE: f32 = 0.05;
const HEAL_SOR: f32 = 1.6;
const NEIGHBOURS: [(i64, i64); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

/// Solves the Poisson equation inside the brushed region: the result has the gradients of the
/// source patch and takes its boundary values from the target, so the patch keeps its texture
/// but adopts the tone and colour around it. Gauss-Seidel with over-relaxation.
fn heal_with_coverage(img: &RasterImage, cov: &Coverage, offset: Pt) -> Result<RasterImage> {
    let (w, h) = (cov.w as usize, cov.h as usize);
    let (iw, ih) = (i64::from(img.width()), i64::from(img.height()));
    let idx = |lx: i64, ly: i64| ly as usize * w + lx as usize;
    let in_box = |lx: i64, ly: i64| lx >= 0 && ly >= 0 && lx < w as i64 && ly < h as i64;
    let omega: Vec<bool> = cov.data.iter().map(|&c| c > 0.0).collect();
    let inside = |lx: i64, ly: i64| in_box(lx, ly) && omega[idx(lx, ly)];
    let global = |lx: i64, ly: i64| (i64::from(cov.x0) + lx, i64::from(cov.y0) + ly);
    let in_image = |gx: i64, gy: i64| gx >= 0 && gy >= 0 && gx < iw && gy < ih;

    // Source colours over the box plus a one pixel border (needed for gradients).
    let sw = w + 2;
    let sidx = |lx: i64, ly: i64| (ly + 1) as usize * sw + (lx + 1) as usize;
    let mut src = vec![[0f32; 3]; sw * (h + 2)];
    for ly in -1..=h as i64 {
        for lx in -1..=w as i64 {
            let (gx, gy) = global(lx, ly);
            let p = sample(img, gx as f64 + 0.5 + offset.0, gy as f64 + 0.5 + offset.1, Edge::Clamp);
            src[sidx(lx, ly)] = straight_rgb(p);
        }
    }
    let target = |gx: i64, gy: i64| -> [f32; 3] {
        let p = img.pixel(gx as u32, gy as u32);
        [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])]
    };

    // Start from the source shifted by the mean target-minus-source difference on the boundary.
    let (mut acc, mut count) = ([0f32; 3], 0f32);
    for ly in 0..h as i64 {
        for lx in 0..w as i64 {
            if !omega[idx(lx, ly)] {
                continue;
            }
            for (dx, dy) in NEIGHBOURS {
                let (nx, ny) = (lx + dx, ly + dy);
                let (gx, gy) = global(nx, ny);
                if in_image(gx, gy) && !inside(nx, ny) {
                    let (t, s) = (target(gx, gy), src[sidx(nx, ny)]);
                    for k in 0..3 {
                        acc[k] += t[k] - s[k];
                    }
                    count += 1.0;
                }
            }
        }
    }
    let shift = if count > 0.0 { [acc[0] / count, acc[1] / count, acc[2] / count] } else { [0.0; 3] };
    let mut f = vec![[0f32; 3]; w * h];
    for ly in 0..h as i64 {
        for lx in 0..w as i64 {
            let s = src[sidx(lx, ly)];
            f[idx(lx, ly)] = [s[0] + shift[0], s[1] + shift[1], s[2] + shift[2]];
        }
    }

    for _ in 0..HEAL_MAX_ITERS {
        let mut max_delta = 0f32;
        for ly in 0..h as i64 {
            for lx in 0..w as i64 {
                if !omega[idx(lx, ly)] {
                    continue;
                }
                let (mut sum, mut n) = ([0f32; 3], 0f32);
                let sp = src[sidx(lx, ly)];
                for (dx, dy) in NEIGHBOURS {
                    let (nx, ny) = (lx + dx, ly + dy);
                    let (gx, gy) = global(nx, ny);
                    if !in_image(gx, gy) {
                        continue;
                    }
                    let fq = if inside(nx, ny) { f[idx(nx, ny)] } else { target(gx, gy) };
                    let sq = src[sidx(nx, ny)];
                    for k in 0..3 {
                        sum[k] += fq[k] + sp[k] - sq[k];
                    }
                    n += 1.0;
                }
                if n == 0.0 {
                    continue;
                }
                let cur = &mut f[idx(lx, ly)];
                for k in 0..3 {
                    let new = cur[k] + HEAL_SOR * (sum[k] / n - cur[k]);
                    let new = new.clamp(0.0, 255.0);
                    max_delta = max_delta.max((new - cur[k]).abs());
                    cur[k] = new;
                }
            }
        }
        if max_delta < HEAL_TOLERANCE {
            break;
        }
    }

    let mut out = img.rgba().to_vec();
    for ly in 0..h as i64 {
        for lx in 0..w as i64 {
            if !omega[idx(lx, ly)] {
                continue;
            }
            let (gx, gy) = global(lx, ly);
            let (x, y) = (gx as u32, gy as u32);
            let (t, c, v) = (img.pixel(x, y), cov.at(x, y), f[idx(lx, ly)]);
            let mix = |k: usize| (f32::from(t[k]) + (v[k] - f32::from(t[k])) * c).round().clamp(0.0, 255.0) as u8;
            put(&mut out, img.width(), x, y, [mix(0), mix(1), mix(2), t[3]]);
        }
    }
    Ok(RasterImage::from_rgba(img.width(), img.height(), out)?)
}

/// Healing Brush: paints the source patch (target + `offset`) into the target so that its
/// texture is kept and its tone and colour match the surroundings (Req 32.2). The alpha of the
/// target is left unchanged.
pub fn healing_brush(img: &RasterImage, stroke: &BrushStroke, offset: Pt, sel: Option<&Selection>) -> Result<RasterImage> {
    check_offset(offset)?;
    let Some(cov) = coverage(img, stroke, sel)? else { return Ok(img.clone()) };
    heal_with_coverage(img, &cov, offset)
}

/// Spot Healing: heals a round spot with a source that is found automatically. Candidate
/// sources around the spot are scored by how well the ring surrounding them matches the ring
/// around the spot, and the best one is healed in.
pub fn spot_heal(img: &RasterImage, center: Pt, radius: f64, sel: Option<&Selection>) -> Result<RasterImage> {
    check_path(&[center], radius)?;
    let (iw, ih) = (f64::from(img.width()), f64::from(img.height()));
    let ring_pts: Vec<Pt> = [1.25, 1.6]
        .iter()
        .flat_map(|&k| {
            (0..24).map(move |i| {
                let a = f64::from(i) * std::f64::consts::TAU / 24.0;
                (a.cos() * radius * k, a.sin() * radius * k)
            })
        })
        .collect();
    let reach = radius * 1.6 + 1.0;
    let fits = |c: Pt| c.0 - reach >= 0.0 && c.1 - reach >= 0.0 && c.0 + reach <= iw && c.1 + reach <= ih;
    let ring_at = |c: Pt| -> Vec<[f32; 3]> {
        ring_pts.iter().map(|p| straight_rgb(sample(img, c.0 + p.0, c.1 + p.1, Edge::Clamp))).collect()
    };
    let around = ring_at(center);
    let mut best: Option<(f32, Pt)> = None;
    for dist in [2.5, 3.5, 5.0] {
        for i in 0..16 {
            let a = f64::from(i) * std::f64::consts::TAU / 16.0;
            let off = (a.cos() * radius * dist, a.sin() * radius * dist);
            let c = (center.0 + off.0, center.1 + off.1);
            if !fits(c) {
                continue;
            }
            let cost: f32 = ring_at(c)
                .iter()
                .zip(&around)
                .map(|(s, t)| (0..3).map(|k| (s[k] - t[k]).powi(2)).sum::<f32>())
                .sum();
            if best.is_none_or(|(b, _)| cost < b) {
                best = Some((cost, off));
            }
        }
    }
    let Some((_, offset)) = best else { return bad("no suitable source was found around the spot") };
    healing_brush(img, &BrushStroke { points: vec![center], radius, hardness: 0.8, opacity: 1.0 }, offset, sel)
}

// ----- liquify -------------------------------------------------------------------------------

/// Liquify brush modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiquifyMode {
    /// Drags pixels along the stroke.
    Push,
    /// Rotates pixels around the brush centre.
    Twirl,
    /// Pulls pixels toward the brush centre.
    Pinch,
    /// Pushes pixels away from the brush centre.
    Bloat,
    /// Fades the displacement under the brush back toward the original.
    Reconstruct,
}

/// A grid of displacements. The output pixel at `p` shows the input at `p + d(p)`, with `d`
/// interpolated bilinearly between grid nodes.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplacementGrid {
    width: u32,
    height: u32,
    cell: u32,
    cols: u32,
    rows: u32,
    dx: Vec<f32>,
    dy: Vec<f32>,
    /// Pixel box that may hold non-zero displacement, as (x0, y0, x1, y1) with exclusive ends.
    bounds: Option<(u32, u32, u32, u32)>,
}

impl DisplacementGrid {
    /// A zero grid with nodes every `cell` pixels.
    pub fn new(width: u32, height: u32, cell: u32) -> Result<Self> {
        if width == 0 || height == 0 || !(1..=256).contains(&cell) {
            return bad("the displacement grid needs a non-zero size and a cell size of 1 to 256");
        }
        let (cols, rows) = (width.div_ceil(cell) + 1, height.div_ceil(cell) + 1);
        if u64::from(cols) * u64::from(rows) > 4_000_000 {
            return bad("the displacement grid is too large");
        }
        let n = cols as usize * rows as usize;
        Ok(Self { width, height, cell, cols, rows, dx: vec![0.0; n], dy: vec![0.0; n], bounds: None })
    }

    /// A grid sized for an image of the given size (at most about a million nodes).
    pub fn for_image(width: u32, height: u32) -> Result<Self> {
        let cell = ((f64::from(width) * f64::from(height) / 1.0e6).sqrt().ceil() as u32).clamp(4, 256);
        Self::new(width, height, cell)
    }

    fn node(&self, i: u32, j: u32) -> usize {
        j as usize * self.cols as usize + i as usize
    }

    /// Displacement at the pixel position (`x`, `y`).
    pub fn at(&self, x: f64, y: f64) -> (f32, f32) {
        let gx = (x / f64::from(self.cell)).clamp(0.0, f64::from(self.cols - 1));
        let gy = (y / f64::from(self.cell)).clamp(0.0, f64::from(self.rows - 1));
        let (i0, j0) = ((gx.floor() as u32).min(self.cols - 2), (gy.floor() as u32).min(self.rows - 2));
        let (tx, ty) = ((gx - f64::from(i0)) as f32, (gy - f64::from(j0)) as f32);
        let mix = |v: &[f32]| {
            let a = v[self.node(i0, j0)] + (v[self.node(i0 + 1, j0)] - v[self.node(i0, j0)]) * tx;
            let b = v[self.node(i0, j0 + 1)] + (v[self.node(i0 + 1, j0 + 1)] - v[self.node(i0, j0 + 1)]) * tx;
            a + (b - a) * ty
        };
        (mix(&self.dx), mix(&self.dy))
    }

    fn touch(&mut self, x0: f64, y0: f64, x1: f64, y1: f64) {
        let pad = f64::from(self.cell);
        let bx0 = (x0 - pad).floor().max(0.0) as u32;
        let by0 = (y0 - pad).floor().max(0.0) as u32;
        let bx1 = ((x1 + pad).ceil().min(f64::from(self.width))) as u32;
        let by1 = ((y1 + pad).ceil().min(f64::from(self.height))) as u32;
        if bx1 <= bx0 || by1 <= by0 {
            return;
        }
        self.bounds = Some(match self.bounds {
            None => (bx0, by0, bx1, by1),
            Some((a, b, c, d)) => (a.min(bx0), b.min(by0), c.max(bx1), d.max(by1)),
        });
    }

    /// Visits every node within `radius` of `center` with its offset from the centre and the
    /// brush weight (1 at the centre, 0 at the edge).
    fn for_nodes(&mut self, center: Pt, radius: f64, mut f: impl FnMut(&mut f32, &mut f32, f64, f64, f32)) {
        let cell = f64::from(self.cell);
        let i0 = ((center.0 - radius) / cell).floor().max(0.0) as u32;
        let j0 = ((center.1 - radius) / cell).floor().max(0.0) as u32;
        let i1 = (((center.0 + radius) / cell).ceil().max(0.0) as u32).min(self.cols - 1);
        let j1 = (((center.1 + radius) / cell).ceil().max(0.0) as u32).min(self.rows - 1);
        for j in j0..=j1 {
            for i in i0..=i1 {
                let (vx, vy) = (f64::from(i) * cell - center.0, f64::from(j) * cell - center.1);
                let t = vx.hypot(vy) / radius;
                if t >= 1.0 {
                    continue;
                }
                let weight = ((1.0 - t * t) * (1.0 - t * t)) as f32;
                let n = self.node(i, j);
                let (mut ax, mut ay) = (self.dx[n], self.dy[n]);
                f(&mut ax, &mut ay, vx, vy, weight);
                self.dx[n] = ax;
                self.dy[n] = ay;
            }
        }
        self.touch(center.0 - radius, center.1 - radius, center.0 + radius, center.1 + radius);
    }

    /// Drags pixels by `delta` (the brush moved by `delta`).
    pub fn push(&mut self, center: Pt, delta: Pt, radius: f64, strength: f64) {
        let (sx, sy) = (delta.0 * strength, delta.1 * strength);
        self.for_nodes(center, radius, |ax, ay, _, _, w| {
            *ax -= sx as f32 * w;
            *ay -= sy as f32 * w;
        });
    }

    /// Rotates content around `center` by up to `angle` radians (at the centre).
    pub fn twirl(&mut self, center: Pt, radius: f64, angle: f64) {
        self.for_nodes(center, radius, |ax, ay, vx, vy, w| {
            let a = -angle * f64::from(w);
            let (s, c) = a.sin_cos();
            *ax += (vx * c - vy * s - vx) as f32;
            *ay += (vx * s + vy * c - vy) as f32;
        });
    }

    /// Pulls content toward `center` (`amount` > 0) or pushes it away (`amount` < 0).
    pub fn pinch(&mut self, center: Pt, radius: f64, amount: f64) {
        let k = amount.clamp(-0.95, 0.95);
        self.for_nodes(center, radius, |ax, ay, vx, vy, w| {
            *ax += (vx * k * f64::from(w)) as f32;
            *ay += (vy * k * f64::from(w)) as f32;
        });
    }

    /// Fades the displacement under the brush toward zero.
    pub fn reconstruct(&mut self, center: Pt, radius: f64, amount: f64) {
        let k = amount.clamp(0.0, 1.0) as f32;
        self.for_nodes(center, radius, |ax, ay, _, _, w| {
            *ax *= 1.0 - k * w;
            *ay *= 1.0 - k * w;
        });
    }

    /// Largest displacement magnitude of any node, in pixels.
    pub fn max_displacement(&self) -> f32 {
        self.dx.iter().zip(&self.dy).map(|(x, y)| x.hypot(*y)).fold(0.0, f32::max)
    }

    /// Resamples `img` through the grid. Pixels outside the touched box are copied unchanged.
    pub fn apply(&self, img: &RasterImage) -> Result<RasterImage> {
        if img.width() != self.width || img.height() != self.height {
            return bad("the image does not match the displacement grid");
        }
        let Some((x0, y0, x1, y1)) = self.bounds else { return Ok(img.clone()) };
        let mut out = img.rgba().to_vec();
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let (dx, dy) = self.at(px, py);
                if dx == 0.0 && dy == 0.0 {
                    continue;
                }
                let p = sample(img, px + f64::from(dx), py + f64::from(dy), Edge::Clamp);
                put(&mut out, self.width, x, y, store(p));
            }
        }
        Ok(RasterImage::from_rgba(self.width, self.height, out)?)
    }
}

/// Applies one Liquify stroke to `grid`. `strength` is 0 to 1.
pub fn liquify_stroke(grid: &mut DisplacementGrid, mode: LiquifyMode, points: &[Pt], radius: f64, strength: f64) -> Result<()> {
    check_path(points, radius)?;
    if !(0.0..=1.0).contains(&strength) {
        return bad("the strength must be between 0 and 1");
    }
    if mode == LiquifyMode::Push {
        let step = (radius * 0.25).max(1.0);
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let n = ((b.0 - a.0).hypot(b.1 - a.1) / step).ceil().max(1.0) as usize;
            if n > MAX_DABS {
                return bad("the stroke is too long");
            }
            let d = ((b.0 - a.0) / n as f64, (b.1 - a.1) / n as f64);
            for i in 0..n {
                let c = (a.0 + d.0 * (i as f64 + 0.5), a.1 + d.1 * (i as f64 + 0.5));
                grid.push(c, d, radius, strength);
            }
        }
        return Ok(());
    }
    let dabs = dab_positions(points, radius)?;
    // A press without movement keeps working for a moment.
    let repeats = if points.len() == 1 { 8 } else { 1 };
    for _ in 0..repeats {
        for &c in &dabs {
            match mode {
                LiquifyMode::Twirl => grid.twirl(c, radius, strength * 0.2),
                LiquifyMode::Pinch => grid.pinch(c, radius, strength * 0.1),
                LiquifyMode::Bloat => grid.pinch(c, radius, -strength * 0.1),
                LiquifyMode::Reconstruct => grid.reconstruct(c, radius, strength * 0.2),
                LiquifyMode::Push => {}
            }
        }
    }
    Ok(())
}

/// One Liquify stroke on a fresh grid.
pub fn liquify(img: &RasterImage, mode: LiquifyMode, points: &[Pt], radius: f64, strength: f64, sel: Option<&Selection>) -> Result<RasterImage> {
    let mut grid = DisplacementGrid::for_image(img.width(), img.height())?;
    liquify_stroke(&mut grid, mode, points, radius, strength)?;
    mask_blend(img, grid.apply(img)?, sel)
}

// ----- puppet warp and mesh transform --------------------------------------------------------

/// A Puppet Warp pin. The content at `from` ends up at `to`; pins with `from == to` hold still.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pin {
    pub from: Pt,
    pub to: Pt,
}

/// Source position for output position `v` (moving least squares, affine). Output pins `to`
/// map back to input pins `from`.
fn mls_source(pins: &[Pin], v: Pt) -> Pt {
    let (mut sw, mut qs, mut ps) = (0.0, (0.0, 0.0), (0.0, 0.0));
    let mut weights = Vec::with_capacity(pins.len());
    for pin in pins {
        let d2 = (v.0 - pin.to.0).powi(2) + (v.1 - pin.to.1).powi(2);
        if d2 < 1e-9 {
            return pin.from;
        }
        let w = 1.0 / d2;
        weights.push(w);
        sw += w;
        qs = (qs.0 + w * pin.to.0, qs.1 + w * pin.to.1);
        ps = (ps.0 + w * pin.from.0, ps.1 + w * pin.from.1);
    }
    let (qs, ps) = ((qs.0 / sw, qs.1 / sw), (ps.0 / sw, ps.1 / sw));
    // A = sum w q^T q, B = sum w q^T p, with q, p relative to the weighted centroids.
    let (mut a, mut b) = ([0.0f64; 4], [0.0f64; 4]);
    for (pin, &w) in pins.iter().zip(&weights) {
        let q = (pin.to.0 - qs.0, pin.to.1 - qs.1);
        let p = (pin.from.0 - ps.0, pin.from.1 - ps.1);
        a[0] += w * q.0 * q.0;
        a[1] += w * q.0 * q.1;
        a[3] += w * q.1 * q.1;
        b[0] += w * q.0 * p.0;
        b[1] += w * q.0 * p.1;
        b[2] += w * q.1 * p.0;
        b[3] += w * q.1 * p.1;
    }
    a[2] = a[1];
    let det = a[0] * a[3] - a[1] * a[2];
    let scale = (a[0] + a[3]).powi(2);
    let rel = (v.0 - qs.0, v.1 - qs.1);
    if scale <= 0.0 || det.abs() < 1e-9 * scale {
        // Pins are collinear or coincide: fall back to the weighted translation.
        return (rel.0 + ps.0, rel.1 + ps.1);
    }
    let inv = [a[3] / det, -a[1] / det, -a[2] / det, a[0] / det];
    let m = [
        inv[0] * b[0] + inv[1] * b[2],
        inv[0] * b[1] + inv[1] * b[3],
        inv[2] * b[0] + inv[3] * b[2],
        inv[2] * b[1] + inv[3] * b[3],
    ];
    (rel.0 * m[0] + rel.1 * m[2] + ps.0, rel.0 * m[1] + rel.1 * m[3] + ps.1)
}

/// Puppet Warp: moves the content under each pin to its new place and bends the rest of the
/// image smoothly with it. The displacement comes from moving least squares on a grid.
pub fn puppet_warp(img: &RasterImage, pins: &[Pin], sel: Option<&Selection>) -> Result<RasterImage> {
    if pins.is_empty() || pins.len() > 64 {
        return bad("Puppet Warp needs between 1 and 64 pins");
    }
    if !pins.iter().all(|p| finite(p.from) && finite(p.to)) {
        return bad("pin positions must be finite");
    }
    let mut grid = DisplacementGrid::for_image(img.width(), img.height())?;
    let cell = f64::from(grid.cell);
    for j in 0..grid.rows {
        for i in 0..grid.cols {
            let v = (f64::from(i) * cell, f64::from(j) * cell);
            let s = mls_source(pins, v);
            let n = grid.node(i, j);
            grid.dx[n] = (s.0 - v.0) as f32;
            grid.dy[n] = (s.1 - v.1) as f32;
        }
    }
    if grid.max_displacement() > 0.0 {
        grid.bounds = Some((0, 0, img.width(), img.height()));
    }
    mask_blend(img, grid.apply(img)?, sel)
}

/// An undistorted `cols` x `rows` mesh over a `width` x `height` image.
pub fn identity_mesh(cols: u32, rows: u32, width: u32, height: u32) -> MeshWarp {
    let mut points = Vec::with_capacity(((cols + 1) * (rows + 1)) as usize);
    for r in 0..=rows {
        for c in 0..=cols {
            points.push((f64::from(width) * f64::from(c) / f64::from(cols.max(1)), f64::from(height) * f64::from(r) / f64::from(rows.max(1))));
        }
    }
    MeshWarp { cols, rows, points }
}

/// Mesh Transform: warps the image through `mesh` (destination points of a grid laid over the
/// whole image) and keeps the layer size. Pixels the mesh does not cover become transparent.
pub fn mesh_transform(img: &RasterImage, mesh: &MeshWarp, sel: Option<&Selection>) -> Result<RasterImage> {
    if mesh.points.iter().any(|&p| !finite(p)) {
        return bad("mesh points must be finite");
    }
    let warped = warp_mesh(img.rgba(), img.width(), img.height(), mesh)?;
    let (w, h) = (img.width(), img.height());
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for wy in 0..warped.height {
        let y = i64::from(warped.y) + i64::from(wy);
        if y < 0 || y >= i64::from(h) {
            continue;
        }
        for wx in 0..warped.width {
            let x = i64::from(warped.x) + i64::from(wx);
            if x >= 0 && x < i64::from(w) {
                put(&mut out, w, x as u32, y as u32, warped.pixel(wx, wy));
            }
        }
    }
    mask_blend(img, RasterImage::from_rgba(w, h, out)?, sel)
}

// ----- perspective crop ----------------------------------------------------------------------

/// Output size of a perspective crop: the longer of each pair of opposite sides.
pub fn crop_size(quad: &[Pt; 4]) -> (u32, u32) {
    let d = |a: Pt, b: Pt| (a.0 - b.0).hypot(a.1 - b.1);
    let w = d(quad[0], quad[1]).max(d(quad[3], quad[2])).round().max(1.0);
    let h = d(quad[0], quad[3]).max(d(quad[1], quad[2])).round().max(1.0);
    // Both are finite and bounded by the quad coordinates.
    (w.min(f64::from(u32::MAX)) as u32, h.min(f64::from(u32::MAX)) as u32)
}

/// Homography from the output rectangle `0..w` x `0..h` to the source quad (TL, TR, BR, BL),
/// so the output corners land exactly on the quad corners (Req 32.3).
pub fn crop_homography(quad: [Pt; 4], w: u32, h: u32) -> Option<Homography> {
    let m = Homography::unit_square_to_quad(quad)?.0;
    let (w, h) = (f64::from(w), f64::from(h));
    Some(Homography([m[0] / w, m[1] / h, m[2], m[3] / w, m[4] / h, m[5], m[6] / w, m[7] / h, m[8]]))
}

/// Perspective Crop: rectifies the convex quad (TL, TR, BR, BL, in layer pixels) into an
/// upright image.
pub fn perspective_crop(img: &RasterImage, quad: [Pt; 4]) -> Result<RasterImage> {
    if !quad.iter().all(|&p| finite(p)) {
        return bad("quad corners must be finite");
    }
    if !quad_is_convex(&quad) {
        return bad("the crop quad must be convex and have an area");
    }
    let (ow, oh) = crop_size(&quad);
    if ow > MAX_WARP_SIDE || oh > MAX_WARP_SIDE || u64::from(ow) * u64::from(oh) > MAX_CROP_PIXELS {
        return bad("the cropped image would be too large");
    }
    let Some(hm) = crop_homography(quad, ow, oh) else { return bad("the crop quad is degenerate") };
    let (iw, ih) = (f64::from(img.width()), f64::from(img.height()));
    let mut out = vec![0u8; ow as usize * oh as usize * 4];
    for y in 0..oh {
        for x in 0..ow {
            let Some((sx, sy)) = hm.apply((f64::from(x) + 0.5, f64::from(y) + 0.5)) else { continue };
            if sx < 0.0 || sy < 0.0 || sx > iw || sy > ih {
                continue;
            }
            put(&mut out, ow, x, y, store(sample(img, sx, sy, Edge::Clamp)));
        }
    }
    Ok(RasterImage::from_rgba(ow, oh, out)?)
}

// ----- inpainting hook -----------------------------------------------------------------------

/// What to tell the user when no provider is configured (Req 32.5).
pub const INPAINT_HINT: &str = "Inpainting is off because no provider is configured. Implement the \
`Inpainter` trait of lamina-raster (retouch module) with a local model and register it with \
`AppCore::register_inpainter` at startup. Lamina never contacts a cloud service for this.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InpaintError {
    /// No provider is registered.
    NotConfigured,
    /// The image or mask is unusable.
    BadInput(String),
    /// The provider failed.
    Failed(String),
}

impl fmt::Display for InpaintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConfigured => f.write_str(INPAINT_HINT),
            Self::BadInput(s) => write!(f, "inpainting input is invalid: {s}"),
            Self::Failed(s) => write!(f, "inpainting failed: {s}"),
        }
    }
}

impl std::error::Error for InpaintError {}

/// Fills the masked area of an image (object removal, canvas extension). Providers run
/// locally; the mask is non-zero where content must be generated.
pub trait Inpainter: Send + Sync {
    /// A short name for the provider list.
    fn name(&self) -> &str;
    fn fill(&self, image: &RasterImage, mask: &Selection) -> std::result::Result<RasterImage, InpaintError>;
}

/// The default: no provider, every request fails with [`InpaintError::NotConfigured`].
#[derive(Clone, Copy, Debug, Default)]
pub struct NoInpainter;

impl Inpainter for NoInpainter {
    fn name(&self) -> &str {
        "none"
    }

    fn fill(&self, _image: &RasterImage, _mask: &Selection) -> std::result::Result<RasterImage, InpaintError> {
        Err(InpaintError::NotConfigured)
    }
}

/// The locally registered providers. The first one registered is active until another is chosen.
#[derive(Default)]
pub struct InpaintRegistry {
    providers: Vec<Arc<dyn Inpainter>>,
    active: Option<usize>,
}

impl InpaintRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a provider. It becomes active when none is.
    pub fn register(&mut self, provider: Arc<dyn Inpainter>) {
        self.providers.push(provider);
        self.active.get_or_insert(self.providers.len() - 1);
    }

    /// Makes the provider called `name` active. Returns false when there is none.
    pub fn set_active(&mut self, name: &str) -> bool {
        match self.providers.iter().position(|p| p.name() == name) {
            Some(i) => {
                self.active = Some(i);
                true
            }
            None => false,
        }
    }

    pub fn is_available(&self) -> bool {
        self.active.is_some()
    }

    /// Name of the active provider.
    pub fn active_name(&self) -> Option<&str> {
        self.active.map(|i| self.providers[i].name())
    }

    pub fn provider_names(&self) -> Vec<String> {
        self.providers.iter().map(|p| p.name().to_string()).collect()
    }

    /// Fills the masked area with the active provider. Pixels outside the mask are kept.
    pub fn fill(&self, image: &RasterImage, mask: &Selection) -> std::result::Result<RasterImage, InpaintError> {
        if mask.width() != image.width() || mask.height() != image.height() {
            return Err(InpaintError::BadInput("the mask does not match the image size".into()));
        }
        if mask.is_empty() {
            return Err(InpaintError::BadInput("the mask is empty".into()));
        }
        let provider: &dyn Inpainter = match self.active {
            Some(i) => self.providers[i].as_ref(),
            None => &NoInpainter,
        };
        let filled = provider.fill(image, mask)?;
        if filled.width() != image.width() || filled.height() != image.height() {
            return Err(InpaintError::Failed("the provider returned an image of the wrong size".into()));
        }
        mask_blend(image, filled, Some(mask)).map_err(|e| InpaintError::Failed(e.0))
    }
}

/// Grows the canvas by the given margins. Returns the larger image (new area transparent) and a
/// mask that is 255 over the new area, ready for [`InpaintRegistry::fill`].
pub fn extend_canvas(img: &RasterImage, left: u32, top: u32, right: u32, bottom: u32) -> Result<(RasterImage, Selection)> {
    let w = u64::from(img.width()) + u64::from(left) + u64::from(right);
    let h = u64::from(img.height()) + u64::from(top) + u64::from(bottom);
    if left + top + right + bottom == 0 {
        return bad("choose how far to extend the canvas");
    }
    if w > u64::from(MAX_DIMENSION) || h > u64::from(MAX_DIMENSION) {
        return bad("the extended canvas would be too large");
    }
    let (w, h) = (w as u32, h as u32);
    let mut big = RasterImage::transparent(w, h)?;
    big.blit(left, top, img)?;
    let mut mask = vec![255u8; w as usize * h as usize];
    for y in top..top + img.height() {
        let row = y as usize * w as usize;
        mask[row + left as usize..row + (left + img.width()) as usize].fill(0);
    }
    let sel = Selection::from_mask(w, h, mask).map_err(|e| RetouchError(e.to_string()))?;
    Ok((big, sel))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 4]) -> RasterImage {
        RasterImage::from_rgba(w, h, (0..w * h).flat_map(|_| c).collect()).unwrap()
    }

    fn dab(c: Pt, radius: f64) -> BrushStroke {
        BrushStroke { points: vec![c], radius, hardness: 1.0, opacity: 1.0 }
    }

    #[test]
    fn clone_copies_from_the_offset_and_leaves_the_rest() {
        let mut px = vec![0u8; 40 * 20 * 4];
        for y in 0..20u32 {
            for x in 0..40u32 {
                let i = ((y * 40 + x) * 4) as usize;
                let c = if x >= 20 { [200, 10, 10, 255] } else { [10, 10, 200, 255] };
                px[i..i + 4].copy_from_slice(&c);
            }
        }
        let img = RasterImage::from_rgba(40, 20, px).unwrap();
        let out = clone_stamp(&img, &dab((10.0, 10.0), 4.0), (20.0, 0.0), None).unwrap();
        assert_eq!(out.pixel(10, 10), [200, 10, 10, 255]);
        assert_eq!(out.pixel(2, 2), img.pixel(2, 2));
        assert_eq!(out.pixel(30, 10), img.pixel(30, 10));
    }

    #[test]
    fn healing_keeps_texture_but_adopts_the_target_tone() {
        // Dark target on the left, bright textured source on the right.
        let mut px = vec![0u8; 60 * 30 * 4];
        for y in 0..30u32 {
            for x in 0..60u32 {
                let i = ((y * 60 + x) * 4) as usize;
                let v = if x < 30 { 80 } else if (x + y) % 2 == 0 { 190 } else { 210 };
                px[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let img = RasterImage::from_rgba(60, 30, px).unwrap();
        let out = healing_brush(&img, &dab((15.0, 15.0), 8.0), (30.0, 0.0), None).unwrap();
        let vals: Vec<f32> = (12..=18).flat_map(|x| (12..=18).map(move |y| (x, y))).map(|(x, y)| f32::from(out.pixel(x, y)[0])).collect();
        let mean = vals.iter().sum::<f32>() / vals.len() as f32;
        assert!((mean - 80.0).abs() < 8.0, "mean {mean}");
        assert!(vals.iter().any(|v| (v - mean).abs() > 3.0), "texture was lost");
        assert_eq!(out.pixel(55, 5), img.pixel(55, 5));
    }

    #[test]
    fn spot_healing_finds_its_own_source() {
        let mut img = solid(80, 80, [120, 120, 120, 255]);
        let mut px = img.rgba().to_vec();
        for y in 38..43u32 {
            for x in 38..43u32 {
                put(&mut px, 80, x, y, [255, 0, 0, 255]);
            }
        }
        img = RasterImage::from_rgba(80, 80, px).unwrap();
        let out = spot_heal(&img, (40.5, 40.5), 6.0, None).unwrap();
        assert!(out.pixel(40, 40)[0].abs_diff(120) < 10 && out.pixel(40, 40)[1].abs_diff(120) < 10);
    }

    #[test]
    fn liquify_push_moves_content_along_the_stroke() {
        let mut px = vec![255u8; 60 * 20 * 4];
        for y in 0..20u32 {
            for x in 0..60u32 {
                let v = if x < 30 { 0 } else { 255 };
                put(&mut px, 60, x, y, [v, v, v, 255]);
            }
        }
        let img = RasterImage::from_rgba(60, 20, px).unwrap();
        let out = liquify(&img, LiquifyMode::Push, &[(20.0, 10.0), (40.0, 10.0)], 12.0, 1.0, None).unwrap();
        // The dark side was dragged to the right across the old edge.
        assert!(out.pixel(33, 10)[0] < img.pixel(33, 10)[0]);
        assert_eq!(out.pixel(58, 2), img.pixel(58, 2));
        let same = liquify(&img, LiquifyMode::Reconstruct, &[(20.0, 10.0)], 12.0, 1.0, None).unwrap();
        assert_eq!(same, img);
    }

    #[test]
    fn puppet_with_resting_pins_is_a_no_op_and_a_moved_pin_moves_content() {
        let mut px = vec![255u8; 50 * 50 * 4];
        put(&mut px, 50, 20, 20, [0, 0, 0, 255]);
        let img = RasterImage::from_rgba(50, 50, px).unwrap();
        let rest = [Pin { from: (5.0, 5.0), to: (5.0, 5.0) }, Pin { from: (45.0, 45.0), to: (45.0, 45.0) }];
        assert_eq!(puppet_warp(&img, &rest, None).unwrap(), img);
        let moved = [rest[0], rest[1], Pin { from: (20.5, 20.5), to: (30.5, 20.5) }];
        let out = puppet_warp(&img, &moved, None).unwrap();
        assert!(out.pixel(30, 20)[0] < 200, "dark pixel should arrive near the pin target");
        assert_eq!(out.pixel(5, 5), img.pixel(5, 5));
    }

    #[test]
    fn identity_mesh_transform_keeps_the_image() {
        let img = solid(16, 16, [9, 8, 7, 255]);
        let out = mesh_transform(&img, &identity_mesh(2, 2, 16, 16), None).unwrap();
        assert_eq!(out.pixel(8, 8), [9, 8, 7, 255]);
        assert_eq!((out.width(), out.height()), (16, 16));
    }

    #[test]
    fn perspective_crop_maps_output_corners_to_quad_corners() {
        let quad = [(10.0, 12.0), (70.0, 8.0), (66.0, 50.0), (6.0, 44.0)];
        let (w, h) = crop_size(&quad);
        let hm = crop_homography(quad, w, h).unwrap();
        for (out, want) in [(0.0, 0.0), (f64::from(w), 0.0), (f64::from(w), f64::from(h)), (0.0, f64::from(h))].into_iter().zip(quad) {
            let got = hm.apply(out).unwrap();
            assert!((got.0 - want.0).abs() < 1e-6 && (got.1 - want.1).abs() < 1e-6, "{got:?} vs {want:?}");
        }
        let img = solid(80, 60, [30, 60, 90, 255]);
        let out = perspective_crop(&img, quad).unwrap();
        assert_eq!((out.width(), out.height()), (w, h));
        assert_eq!(out.pixel(w / 2, h / 2), [30, 60, 90, 255]);
        assert!(perspective_crop(&img, [(0.0, 0.0), (5.0, 5.0), (10.0, 0.0), (5.0, 2.0)]).is_err());
    }

    struct Gray;
    impl Inpainter for Gray {
        fn name(&self) -> &str {
            "gray"
        }
        fn fill(&self, image: &RasterImage, _mask: &Selection) -> std::result::Result<RasterImage, InpaintError> {
            Ok(solid(image.width(), image.height(), [128, 128, 128, 255]))
        }
    }

    #[test]
    fn inpainting_is_off_without_a_provider_and_keeps_unmasked_pixels_with_one() {
        let img = solid(10, 10, [1, 2, 3, 255]);
        let (big, mask) = extend_canvas(&img, 2, 0, 0, 3).unwrap();
        assert_eq!((big.width(), big.height()), (12, 13));
        let mut reg = InpaintRegistry::new();
        assert!(!reg.is_available());
        assert_eq!(reg.fill(&big, &mask), Err(InpaintError::NotConfigured));
        assert!(InpaintError::NotConfigured.to_string().contains("register"));
        reg.register(Arc::new(Gray));
        assert_eq!(reg.active_name(), Some("gray"));
        let out = reg.fill(&big, &mask).unwrap();
        assert_eq!(out.pixel(0, 0), [128, 128, 128, 255]);
        assert_eq!(out.pixel(5, 5), [1, 2, 3, 255]);
        assert!(reg.fill(&big, &Selection::empty(12, 13)).is_err());
    }

    #[test]
    fn bad_parameters_are_rejected() {
        let img = solid(8, 8, [0, 0, 0, 255]);
        assert!(clone_stamp(&img, &dab((1.0, 1.0), 0.0), (1.0, 1.0), None).is_err());
        assert!(clone_stamp(&img, &dab((f64::NAN, 1.0), 2.0), (1.0, 1.0), None).is_err());
        assert!(healing_brush(&img, &dab((1.0, 1.0), 2.0), (f64::INFINITY, 0.0), None).is_err());
        assert!(puppet_warp(&img, &[], None).is_err());
        assert!(liquify(&img, LiquifyMode::Push, &[(1.0, 1.0)], 2.0, 2.0, None).is_err());
    }
}
