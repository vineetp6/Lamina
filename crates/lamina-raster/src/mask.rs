//! 8-bit grayscale masks (Req 24.1, 24.3, 24.4, 24.5; selections of Req 25).
//!
//! A [`Mask`] is stored as 256 px tiles, so a mostly flat mask costs little. Painting changes
//! only the mask: the pixels of the layer it belongs to are never touched. 255 shows the layer,
//! 0 hides it. Refine Edge softens the mask edge with a Gaussian feather, or, with edge detail
//! on, with a guided filter that keeps thin structures such as hair.

use crate::pyramid::TILE_SIZE;
use crate::tiled::{RasterError, RasterImage};

/// Codec label under which an encoded mask is kept in the blob store.
pub const MASK_CODEC: &str = "lamina-mask8";

const MAGIC: &[u8; 4] = b"LMK1";
const T: u32 = TILE_SIZE;

/// Longest feather radius accepted, in pixels.
pub const MAX_FEATHER: f32 = 250.0;

/// A grayscale mask held as tiles. Edge tiles are only as large as the mask needs.
#[derive(Clone, PartialEq, Eq)]
pub struct Mask {
    width: u32,
    height: u32,
    tiles: Vec<Vec<u8>>,
}

impl std::fmt::Debug for Mask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mask({}x{})", self.width, self.height)
    }
}

/// Refine Edge settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RefineParams {
    /// Feather radius in pixels. `0` leaves the mask unchanged.
    pub feather: f32,
    /// Keep fine edge detail (hair) by filtering with the guide instead of blurring blindly.
    pub edge_detail: bool,
}

fn tiles_across(n: u32) -> u32 {
    n.div_ceil(T)
}

impl Mask {
    /// A mask of one value everywhere. Both sizes must be non-zero.
    pub fn new(width: u32, height: u32, value: u8) -> Result<Self, RasterError> {
        if width == 0 || height == 0 {
            return Err(RasterError::BadSize { width, height, len: 0 });
        }
        let mut tiles = Vec::new();
        for ty in 0..tiles_across(height) {
            for tx in 0..tiles_across(width) {
                tiles.push(vec![value; Self::tile_w(width, tx) as usize * Self::tile_w(height, ty) as usize]);
            }
        }
        Ok(Self { width, height, tiles })
    }

    fn tile_w(total: u32, i: u32) -> u32 {
        (total - i * T).min(T)
    }

    /// Wraps row-major bytes; `data.len()` must be `width * height`.
    pub fn from_bytes(width: u32, height: u32, data: &[u8]) -> Result<Self, RasterError> {
        if u64::from(width) * u64::from(height) != data.len() as u64 {
            return Err(RasterError::BadSize { width, height, len: data.len() });
        }
        let mut m = Self::new(width, height, 0)?;
        for y in 0..height {
            for x in 0..width {
                m.set(x, y, data[y as usize * width as usize + x as usize]);
            }
        }
        Ok(m)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    fn locate(&self, x: u32, y: u32) -> (usize, usize) {
        let (tx, ty) = (x / T, y / T);
        let tw = Self::tile_w(self.width, tx);
        (
            (ty * tiles_across(self.width) + tx) as usize,
            ((y % T) * tw + x % T) as usize,
        )
    }

    /// The value at `(x, y)`. Panics when outside the mask.
    pub fn get(&self, x: u32, y: u32) -> u8 {
        let (t, i) = self.locate(x, y);
        self.tiles[t][i]
    }

    /// Sets one value. Panics when outside the mask.
    pub fn set(&mut self, x: u32, y: u32, v: u8) {
        let (t, i) = self.locate(x, y);
        self.tiles[t][i] = v;
    }

    /// Row-major copy of every value.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.width as usize * self.height as usize);
        for y in 0..self.height {
            for x in 0..self.width {
                out.push(self.get(x, y));
            }
        }
        out
    }

    /// Coverage in `0.0..=1.0`, row-major, as the compositor's layer mask takes it.
    pub fn to_coverage(&self) -> Vec<f32> {
        self.to_bytes().into_iter().map(|v| f32::from(v) / 255.0).collect()
    }

    /// `255 - v` everywhere.
    pub fn invert(&mut self) {
        for t in &mut self.tiles {
            for v in t.iter_mut() {
                *v = 255 - *v;
            }
        }
    }

    /// Paints a round dab centred on `(cx, cy)` (pixel centres are at `x + 0.5`). `value` is the
    /// target (255 reveals, 0 hides), `hardness` in `0..=1` is the fraction of the radius that is
    /// fully covered, and `opacity` in `0..=1` scales the dab.
    pub fn paint_dab(&mut self, cx: f32, cy: f32, radius: f32, hardness: f32, value: u8, opacity: f32) {
        if !(cx.is_finite() && cy.is_finite() && radius.is_finite()) || radius <= 0.0 {
            return;
        }
        let hardness = hardness.clamp(0.0, 1.0);
        let opacity = opacity.clamp(0.0, 1.0);
        let reach = radius + 1.0;
        let x0 = (cx - reach).floor().max(0.0) as i64;
        let y0 = (cy - reach).floor().max(0.0) as i64;
        let x1 = ((cx + reach).ceil() as i64).min(i64::from(self.width) - 1);
        let y1 = ((cy + reach).ceil() as i64).min(i64::from(self.height) - 1);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let cov = dab_coverage(d, radius, hardness);
                let a = cov * opacity;
                if a <= 0.0 {
                    continue;
                }
                let old = f32::from(self.get(x as u32, y as u32));
                let new = old + (f32::from(value) - old) * a;
                self.set(x as u32, y as u32, new.round().clamp(0.0, 255.0) as u8);
            }
        }
    }

    /// Paints a polyline stroke. Dabs a quarter radius apart share one coverage buffer that keeps
    /// the largest coverage per pixel, so `opacity` caps the stroke instead of building up where
    /// dabs overlap.
    pub fn paint_stroke(&mut self, points: &[(f32, f32)], radius: f32, hardness: f32, value: u8, opacity: f32) {
        if !(radius.is_finite() && radius > 0.0) || points.iter().any(|p| !(p.0.is_finite() && p.1.is_finite())) {
            return;
        }
        let hardness = hardness.clamp(0.0, 1.0);
        let (w, h) = (self.width as usize, self.height as usize);
        let reach = radius + 1.0;
        let minx = points.iter().map(|p| p.0).fold(f32::MAX, f32::min) - reach;
        let maxx = points.iter().map(|p| p.0).fold(f32::MIN, f32::max) + reach;
        let miny = points.iter().map(|p| p.1).fold(f32::MAX, f32::min) - reach;
        let maxy = points.iter().map(|p| p.1).fold(f32::MIN, f32::max) + reach;
        if points.is_empty() || maxx < 0.0 || maxy < 0.0 || minx > w as f32 || miny > h as f32 {
            return;
        }
        let (x0, y0) = (minx.floor().max(0.0) as usize, miny.floor().max(0.0) as usize);
        let (x1, y1) = ((maxx.ceil() as usize).min(w - 1), (maxy.ceil() as usize).min(h - 1));
        let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
        let mut cov = vec![0.0f32; bw * bh];
        let step = (radius * 0.25).max(0.5);
        let mut dab = |cx: f32, cy: f32| {
            let sx = (cx - reach).floor().max(x0 as f32) as usize;
            let ex = ((cx + reach).ceil().max(0.0) as usize).min(x1);
            let sy = (cy - reach).floor().max(y0 as f32) as usize;
            let ey = ((cy + reach).ceil().max(0.0) as usize).min(y1);
            for y in sy..=ey {
                for x in sx..=ex {
                    let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                    let c = dab_coverage(d, radius, hardness);
                    let slot = &mut cov[(y - y0) * bw + (x - x0)];
                    *slot = slot.max(c);
                }
            }
        };
        let mut prev: Option<(f32, f32)> = None;
        for &p in points {
            if let Some(q) = prev {
                let len = ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt();
                let n = (len / step).ceil().max(1.0) as u32;
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    dab(q.0 + (p.0 - q.0) * t, q.1 + (p.1 - q.1) * t);
                }
            } else {
                dab(p.0, p.1);
            }
            prev = Some(p);
        }
        let opacity = opacity.clamp(0.0, 1.0);
        for y in 0..bh {
            for x in 0..bw {
                let a = cov[y * bw + x] * opacity;
                if a > 0.0 {
                    let (px, py) = ((x + x0) as u32, (y + y0) as u32);
                    let old = f32::from(self.get(px, py));
                    self.set(px, py, (old + (f32::from(value) - old) * a).round().clamp(0.0, 255.0) as u8);
                }
            }
        }
    }
    /// Softens the edge with a Gaussian of `sigma = radius / 2`.
    pub fn feather(&self, radius: f32) -> Mask {
        if radius.is_nan() || radius <= 0.0 || !radius.is_finite() {
            return self.clone();
        }
        let radius = radius.min(MAX_FEATHER);
        let (w, h) = (self.width as usize, self.height as usize);
        let src: Vec<f32> = self.to_bytes().into_iter().map(f32::from).collect();
        let out = gaussian(&src, w, h, radius / 2.0);
        self.with_values(&out)
    }

    /// Refine Edge (Req 24.4, 24.5). Without `edge_detail` this is [`Mask::feather`]. With it the
    /// mask is smoothed by a guided filter whose guide is the luminance of `guide` (or the mask
    /// itself when there is none or its size differs), so thin structures survive the softening.
    pub fn refine_edge(&self, params: RefineParams, guide: Option<&RasterImage>) -> Mask {
        if !params.edge_detail {
            return self.feather(params.feather);
        }
        if params.feather.is_nan() || params.feather <= 0.0 || !params.feather.is_finite() {
            return self.clone();
        }
        let r = params.feather.min(MAX_FEATHER).round().max(1.0) as usize;
        let (w, h) = (self.width as usize, self.height as usize);
        let p: Vec<f32> = self.to_bytes().into_iter().map(|v| f32::from(v) / 255.0).collect();
        let i: Vec<f32> = match guide {
            Some(g) if g.width() == self.width && g.height() == self.height => g
                .rgba()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| (0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2])) / 255.0)
                .collect(),
            _ => p.clone(),
        };
        let out = guided_filter(&i, &p, w, h, r, 1e-3);
        let scaled: Vec<f32> = out.into_iter().map(|v| v * 255.0).collect();
        self.with_values(&scaled)
    }

    fn with_values(&self, v: &[f32]) -> Mask {
        let bytes: Vec<u8> = v.iter().map(|x| x.round().clamp(0.0, 255.0) as u8).collect();
        // The length always matches, so this cannot fail.
        Mask::from_bytes(self.width, self.height, &bytes).unwrap_or_else(|_| self.clone())
    }

    /// Compact encoding: a header, then per tile either one byte (flat tile) or all its values.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        for t in &self.tiles {
            let first = t[0];
            if t.iter().all(|v| *v == first) {
                out.extend_from_slice(&[0, first]);
            } else {
                out.push(1);
                out.extend_from_slice(t);
            }
        }
        out
    }

    /// Reads [`Mask::encode`] output. Returns `None` for malformed or truncated data.
    pub fn decode(bytes: &[u8]) -> Option<Mask> {
        let rest = bytes.strip_prefix(MAGIC)?;
        let width = u32::from_le_bytes(rest.get(0..4)?.try_into().ok()?);
        let height = u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?);
        // Every tile takes at least two bytes, so a header that claims more tiles than the data can hold is bad.
        let tile_count = u64::from(tiles_across(width)) * u64::from(tiles_across(height));
        if width == 0 || height == 0 || tile_count * 2 > (rest.len() as u64).saturating_sub(8) {
            return None;
        }
        let mut m = Mask::new(width, height, 0).ok()?;
        let mut pos = 8;
        for t in &mut m.tiles {
            match *rest.get(pos)? {
                0 => {
                    t.fill(*rest.get(pos + 1)?);
                    pos += 2;
                }
                1 => {
                    let n = t.len();
                    t.copy_from_slice(rest.get(pos + 1..pos + 1 + n)?);
                    pos += 1 + n;
                }
                _ => return None,
            }
        }
        (pos == rest.len()).then_some(m)
    }
}

/// Coverage of a dab at distance `d` from its centre: 1 inside `radius * hardness`, a linear
/// falloff to 0 at `radius`.
fn dab_coverage(d: f32, radius: f32, hardness: f32) -> f32 {
    if d >= radius {
        0.0
    } else if d <= radius * hardness {
        1.0
    } else {
        (radius - d) / (radius * (1.0 - hardness)).max(1e-6)
    }
}

/// Separable Gaussian with replicated edges.
fn gaussian(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let half = (sigma * 3.0).ceil().max(1.0) as isize;
    let mut k: Vec<f32> = (-half..=half).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= sum);
    let mut tmp = vec![0.0; src.len()];
    for y in 0..h {
        for x in 0..w {
            let mut a = 0.0;
            for (j, kv) in k.iter().enumerate() {
                let xx = (x as isize + j as isize - half).clamp(0, w as isize - 1) as usize;
                a += kv * src[y * w + xx];
            }
            tmp[y * w + x] = a;
        }
    }
    let mut out = vec![0.0; src.len()];
    for y in 0..h {
        for x in 0..w {
            let mut a = 0.0;
            for (j, kv) in k.iter().enumerate() {
                let yy = (y as isize + j as isize - half).clamp(0, h as isize - 1) as usize;
                a += kv * tmp[yy * w + x];
            }
            out[y * w + x] = a;
        }
    }
    out
}

/// Mean over a `(2r+1)` window, shrunk at the borders, via running sums.
fn box_mean(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f64> {
    let mut rows = vec![0.0f64; src.len()];
    for y in 0..h {
        let mut pre = vec![0.0f64; w + 1];
        for x in 0..w {
            pre[x + 1] = pre[x] + f64::from(src[y * w + x]);
        }
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r + 1).min(w));
            rows[y * w + x] = (pre[b] - pre[a]) / (b - a) as f64;
        }
    }
    let mut out = vec![0.0f64; src.len()];
    for x in 0..w {
        let mut pre = vec![0.0f64; h + 1];
        for y in 0..h {
            pre[y + 1] = pre[y] + rows[y * w + x];
        }
        for y in 0..h {
            let (a, b) = (y.saturating_sub(r), (y + r + 1).min(h));
            out[y * w + x] = (pre[b] - pre[a]) / (b - a) as f64;
        }
    }
    out
}

/// Guided filter (He, Sun, Tang) of `p` with guide `i`, both in `0..=1`.
fn guided_filter(i: &[f32], p: &[f32], w: usize, h: usize, r: usize, eps: f64) -> Vec<f32> {
    let f = |v: &[f64]| -> Vec<f32> { v.iter().map(|x| *x as f32).collect() };
    let mean_i = box_mean(i, w, h, r);
    let mean_p = box_mean(p, w, h, r);
    let ii: Vec<f32> = i.iter().map(|v| v * v).collect();
    let ip: Vec<f32> = i.iter().zip(p).map(|(a, b)| a * b).collect();
    let corr_i = box_mean(&ii, w, h, r);
    let corr_ip = box_mean(&ip, w, h, r);
    let n = i.len();
    let mut a = vec![0.0f64; n];
    let mut b = vec![0.0f64; n];
    for k in 0..n {
        let var = corr_i[k] - mean_i[k] * mean_i[k];
        let cov = corr_ip[k] - mean_i[k] * mean_p[k];
        a[k] = cov / (var + eps);
        b[k] = mean_p[k] - a[k] * mean_i[k];
    }
    let mean_a = box_mean(&f(&a), w, h, r);
    let mean_b = box_mean(&f(&b), w, h, r);
    (0..n).map(|k| ((mean_a[k] * f64::from(i[k]) + mean_b[k]) as f32).clamp(0.0, 1.0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paint_changes_only_the_mask_and_tiles_span_the_edges() {
        let mut m = Mask::new(300, 20, 255).unwrap();
        m.paint_dab(255.5, 10.0, 6.0, 1.0, 0, 1.0);
        assert_eq!(m.get(255, 10), 0);
        assert_eq!(m.get(259, 10), 0, "dab crosses the tile border at x = 256");
        assert_eq!(m.get(290, 10), 255);
        let before = m.to_bytes();
        m.paint_dab(-50.0, 5.0, 4.0, 0.5, 0, 1.0);
        assert_eq!(m.to_bytes(), before, "an off-mask dab changes nothing");
    }

    #[test]
    fn stroke_paints_a_continuous_line_and_opacity_scales_it() {
        let mut m = Mask::new(64, 16, 0).unwrap();
        m.paint_stroke(&[(4.0, 8.0), (60.0, 8.0)], 2.0, 1.0, 255, 0.5);
        assert!((120..=135).contains(&m.get(30, 8)));
        assert_eq!(m.get(30, 0), 0);
    }

    #[test]
    fn encode_decode_round_trips_and_rejects_bad_data() {
        let mut m = Mask::new(300, 270, 7).unwrap();
        m.paint_dab(100.0, 100.0, 30.0, 0.3, 200, 0.8);
        let bytes = m.encode();
        assert_eq!(Mask::decode(&bytes), Some(m));
        assert!(Mask::decode(&bytes[..bytes.len() - 1]).is_none());
        assert!(Mask::decode(b"nope").is_none());
        assert!(Mask::decode(&[bytes.as_slice(), &[0]].concat()).is_none());
    }

    fn square_mask() -> Mask {
        let mut m = Mask::new(40, 40, 0).unwrap();
        for y in 10..30 {
            for x in 10..30 {
                m.set(x, y, 255);
            }
        }
        m
    }

    #[test]
    fn feather_softens_the_edge_by_the_radius() {
        let m = square_mask();
        let f = m.feather(6.0);
        assert_eq!(f.get(20, 20), 255);
        assert_eq!(f.get(0, 0), 0);
        let across: Vec<u8> = (4..=16).map(|x| f.get(x, 20)).collect();
        assert!(across.windows(2).all(|w| w[0] <= w[1]));
        assert!(f.get(9, 20) > 0 && f.get(9, 20) < 255);
        assert_eq!(m.feather(0.0), m);
    }

    #[test]
    fn edge_detail_keeps_a_thin_line_that_plain_feather_washes_out() {
        let mut m = Mask::new(40, 40, 0).unwrap();
        for y in 0..40 {
            m.set(20, y, 255);
        }
        let plain = m.refine_edge(RefineParams { feather: 4.0, edge_detail: false }, None);
        let hair = m.refine_edge(RefineParams { feather: 4.0, edge_detail: true }, None);
        assert!(hair.get(20, 20) > plain.get(20, 20) + 60, "hair {} plain {}", hair.get(20, 20), plain.get(20, 20));
    }
}
