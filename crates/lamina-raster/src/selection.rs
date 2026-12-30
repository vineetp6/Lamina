//! Pixel selections (Req 30): an 8-bit mask with set algebra and feathering, and the algorithms
//! behind Marquee, Lasso, Polygonal Lasso, Magnetic Lasso, Magic Wand, Colour Range, Luminance
//! Range and Quick Mask. Everything works on straight-alpha RGBA8 slices and has no GPU or UI
//! dependencies. Coordinates are pixels of the image the selection belongs to.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use lamina_color::{delta_e76, rgb_to_lab, Rgb};

/// How a new selection combines with the current one (Shift adds, Alt subtracts).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelectOp {
    #[default]
    Replace,
    Add,
    Subtract,
    Intersect,
}

/// Errors from building a selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectionError {
    /// The pixel buffer does not match `width * height * 4`.
    BadBuffer,
    /// A seed or anchor lies outside the image.
    OutOfBounds,
    /// The two selections have different sizes.
    SizeMismatch,
}

impl std::fmt::Display for SelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::BadBuffer => "pixel buffer does not match the image size",
            Self::OutOfBounds => "point is outside the image",
            Self::SizeMismatch => "selections have different sizes",
        })
    }
}

impl std::error::Error for SelectionError {}

/// An 8-bit selection mask: 0 is unselected, 255 fully selected, values between are partial
/// (feathered) coverage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl Selection {
    /// An empty selection.
    pub fn empty(width: u32, height: u32) -> Self {
        Self { width, height, data: vec![0; width as usize * height as usize] }
    }

    /// Everything selected.
    pub fn full(width: u32, height: u32) -> Self {
        Self { width, height, data: vec![255; width as usize * height as usize] }
    }

    /// Wraps a mask buffer of `width * height` bytes.
    pub fn from_mask(width: u32, height: u32, data: Vec<u8>) -> Result<Self, SelectionError> {
        if data.len() == width as usize * height as usize {
            Ok(Self { width, height, data })
        } else {
            Err(SelectionError::BadBuffer)
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn into_data(self) -> Vec<u8> {
        self.data
    }

    /// Coverage of a pixel; 0 outside the image.
    pub fn get(&self, x: u32, y: u32) -> u8 {
        if x < self.width && y < self.height {
            self.data[y as usize * self.width as usize + x as usize]
        } else {
            0
        }
    }

    pub fn is_empty(&self) -> bool {
        self.data.iter().all(|&v| v == 0)
    }

    fn idx(&self, x: u32, y: u32) -> usize {
        y as usize * self.width as usize + x as usize
    }

    fn zip(&self, other: &Selection, f: impl Fn(u8, u8) -> u8) -> Result<Selection, SelectionError> {
        if (self.width, self.height) != (other.width, other.height) {
            return Err(SelectionError::SizeMismatch);
        }
        let data = self.data.iter().zip(&other.data).map(|(&a, &b)| f(a, b)).collect();
        Ok(Selection { width: self.width, height: self.height, data })
    }

    /// Union: the larger coverage of the two.
    pub fn add(&self, other: &Selection) -> Result<Selection, SelectionError> {
        self.zip(other, u8::max)
    }

    /// Difference: this selection with `other` removed.
    pub fn subtract(&self, other: &Selection) -> Result<Selection, SelectionError> {
        self.zip(other, |a, b| {
            let v = u32::from(a) * u32::from(255 - b) + 127;
            u8::try_from(v / 255).unwrap_or(255)
        })
    }

    /// Intersection: the smaller coverage of the two.
    pub fn intersect(&self, other: &Selection) -> Result<Selection, SelectionError> {
        self.zip(other, u8::min)
    }

    /// Swaps selected and unselected.
    pub fn invert(&self) -> Selection {
        Selection { width: self.width, height: self.height, data: self.data.iter().map(|&v| 255 - v).collect() }
    }

    /// Combines `other` into this selection with `op`.
    pub fn combine(&self, other: &Selection, op: SelectOp) -> Result<Selection, SelectionError> {
        match op {
            SelectOp::Replace => {
                if (self.width, self.height) == (other.width, other.height) {
                    Ok(other.clone())
                } else {
                    Err(SelectionError::SizeMismatch)
                }
            }
            SelectOp::Add => self.add(other),
            SelectOp::Subtract => self.subtract(other),
            SelectOp::Intersect => self.intersect(other),
        }
    }

    /// Softens the edge with three box blurs (close to a Gaussian) of the given radius in pixels.
    pub fn feather(&self, radius: u32) -> Selection {
        if radius == 0 || self.data.is_empty() {
            return self.clone();
        }
        let (w, h) = (self.width as usize, self.height as usize);
        let mut cur: Vec<f32> = self.data.iter().map(|&v| f32::from(v)).collect();
        let mut tmp = vec![0.0f32; cur.len()];
        let r = radius as usize;
        for _ in 0..3 {
            for y in 0..h {
                box_blur_line(&cur[y * w..(y + 1) * w], &mut tmp[y * w..(y + 1) * w], r);
            }
            let mut col_in = vec![0.0f32; h];
            let mut col_out = vec![0.0f32; h];
            for x in 0..w {
                for y in 0..h {
                    col_in[y] = tmp[y * w + x];
                }
                box_blur_line(&col_in, &mut col_out, r);
                for y in 0..h {
                    cur[y * w + x] = col_out[y];
                }
            }
        }
        // Rounded and clamped to the byte range, so the cast cannot truncate.
        let data = cur.iter().map(|&v| v.round().clamp(0.0, 255.0) as u8).collect();
        Selection { width: self.width, height: self.height, data }
    }

    /// Selected pixels as a binary test (coverage of at least one half).
    pub fn is_selected(&self, x: u32, y: u32) -> bool {
        self.get(x, y) >= 128
    }

    /// Bounding box `(x, y, w, h)` of pixels with any coverage.
    pub fn bounds(&self) -> Option<(u32, u32, u32, u32)> {
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        for y in 0..self.height {
            for x in 0..self.width {
                if self.data[self.idx(x, y)] > 0 {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        (x0 != u32::MAX).then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1))
    }
}

/// Edge-clamped box blur of one line.
fn box_blur_line(src: &[f32], dst: &mut [f32], radius: usize) {
    let n = src.len();
    if n == 0 {
        return;
    }
    let window = (2 * radius + 1) as f32;
    let at = |i: isize| -> f32 { src[i.clamp(0, n as isize - 1) as usize] };
    let r = radius as isize;
    let mut sum: f32 = (-r..=r).map(at).sum();
    for (i, d) in dst.iter_mut().enumerate().take(n) {
        *d = sum / window;
        let i = i as isize;
        sum += at(i + r + 1) - at(i - r);
    }
}

// ----- shapes -----------------------------------------------------------------------------

/// Rectangular Marquee between two corners (any order). Pixels whose centre is inside are
/// selected. Corners are clamped to the image.
pub fn marquee_rect(width: u32, height: u32, a: (f64, f64), b: (f64, f64)) -> Selection {
    let mut s = Selection::empty(width, height);
    let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
    let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
    for y in 0..height {
        let cy = f64::from(y) + 0.5;
        if cy < y0 || cy > y1 {
            continue;
        }
        for x in 0..width {
            let cx = f64::from(x) + 0.5;
            if cx >= x0 && cx <= x1 {
                let i = s.idx(x, y);
                s.data[i] = 255;
            }
        }
    }
    s
}

/// Elliptical Marquee inscribed in the box between two corners.
pub fn marquee_ellipse(width: u32, height: u32, a: (f64, f64), b: (f64, f64)) -> Selection {
    let mut s = Selection::empty(width, height);
    let (rx, ry) = ((a.0 - b.0).abs() / 2.0, (a.1 - b.1).abs() / 2.0);
    if rx <= 0.0 || ry <= 0.0 {
        return s;
    }
    let (cx, cy) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    for y in 0..height {
        for x in 0..width {
            let dx = (f64::from(x) + 0.5 - cx) / rx;
            let dy = (f64::from(y) + 0.5 - cy) / ry;
            if dx * dx + dy * dy <= 1.0 {
                let i = s.idx(x, y);
                s.data[i] = 255;
            }
        }
    }
    s
}

/// Fills a closed polygon with the even-odd rule, sampling pixel centres. This backs the Lasso
/// (freehand points), the Polygonal Lasso (clicked vertices) and the closed Magnetic Lasso path.
pub fn lasso(width: u32, height: u32, points: &[(f64, f64)]) -> Selection {
    let mut s = Selection::empty(width, height);
    if points.len() < 3 {
        return s;
    }
    let mut xs: Vec<f64> = Vec::new();
    for y in 0..height {
        let cy = f64::from(y) + 0.5;
        xs.clear();
        for i in 0..points.len() {
            let (p, q) = (points[i], points[(i + 1) % points.len()]);
            // Half-open in y so a vertex on the scanline is counted once.
            if (p.1 <= cy) != (q.1 <= cy) {
                xs.push(p.0 + (cy - p.1) / (q.1 - p.1) * (q.0 - p.0));
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0.iter() {
            for x in 0..width {
                let cx = f64::from(x) + 0.5;
                if cx >= pair[0] && cx < pair[1] {
                    let i = s.idx(x, y);
                    s.data[i] = 255;
                }
            }
        }
    }
    s
}

/// Polygonal Lasso: the same fill as [`lasso`] over clicked vertices.
pub fn polygonal_lasso(width: u32, height: u32, vertices: &[(f64, f64)]) -> Selection {
    lasso(width, height, vertices)
}

// ----- magnetic lasso ---------------------------------------------------------------------

fn check_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<(), SelectionError> {
    if rgba.len() == width as usize * height as usize * 4 {
        Ok(())
    } else {
        Err(SelectionError::BadBuffer)
    }
}

fn luma(p: &[u8]) -> f32 {
    0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])
}

/// Traversal cost per pixel for the Magnetic Lasso: low on strong edges (Sobel gradient of the
/// luminance), high on flat areas. Costs are in `1..=256`.
pub fn edge_cost_map(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u16>, SelectionError> {
    check_rgba(width, height, rgba)?;
    let (w, h) = (width as usize, height as usize);
    let l = |x: isize, y: isize| -> f32 {
        let x = x.clamp(0, w as isize - 1) as usize;
        let y = y.clamp(0, h as isize - 1) as usize;
        luma(&rgba[(y * w + x) * 4..])
    };
    let mut cost = vec![256u16; w * h];
    for y in 0..h {
        for x in 0..w {
            let (xi, yi) = (x as isize, y as isize);
            let gx = l(xi + 1, yi - 1) + 2.0 * l(xi + 1, yi) + l(xi + 1, yi + 1)
                - l(xi - 1, yi - 1)
                - 2.0 * l(xi - 1, yi)
                - l(xi - 1, yi + 1);
            let gy = l(xi - 1, yi + 1) + 2.0 * l(xi, yi + 1) + l(xi + 1, yi + 1)
                - l(xi - 1, yi - 1)
                - 2.0 * l(xi, yi - 1)
                - l(xi + 1, yi - 1);
            // Largest Sobel magnitude is about 1442 for 8-bit input.
            let g = (gx * gx + gy * gy).sqrt().min(1442.0) / 1442.0;
            // Stronger edges are cheaper; the truncation to an integer cost is intended.
            cost[y * w + x] = 1 + ((1.0 - g.sqrt()) * 255.0) as u16;
        }
    }
    Ok(cost)
}

/// Cheapest 8-connected path from `from` to `to` over a cost map (Dijkstra). The search stays
/// inside the two points' bounding box grown by `margin` pixels. Returns the pixels in order,
/// both ends included.
pub fn live_wire(
    cost: &[u16],
    width: u32,
    height: u32,
    from: (u32, u32),
    to: (u32, u32),
    margin: u32,
) -> Result<Vec<(u32, u32)>, SelectionError> {
    if cost.len() != width as usize * height as usize {
        return Err(SelectionError::BadBuffer);
    }
    if from.0 >= width || from.1 >= height || to.0 >= width || to.1 >= height {
        return Err(SelectionError::OutOfBounds);
    }
    let x0 = from.0.min(to.0).saturating_sub(margin);
    let y0 = from.1.min(to.1).saturating_sub(margin);
    let x1 = (from.0.max(to.0) + margin).min(width - 1);
    let y1 = (from.1.max(to.1) + margin).min(height - 1);
    let (bw, bh) = ((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize);
    let local = |p: (u32, u32)| (p.1 - y0) as usize * bw + (p.0 - x0) as usize;
    let mut dist = vec![u32::MAX; bw * bh];
    let mut prev = vec![usize::MAX; bw * bh];
    let mut heap = BinaryHeap::new();
    let (start, goal) = (local(from), local(to));
    dist[start] = 0;
    heap.push(Reverse((0u32, start)));
    while let Some(Reverse((d, i))) = heap.pop() {
        if d > dist[i] {
            continue;
        }
        if i == goal {
            break;
        }
        let (cx, cy) = ((i % bw) as isize, (i / bw) as isize);
        for dy in -1isize..=1 {
            for dx in -1isize..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (cx + dx, cy + dy);
                if nx < 0 || ny < 0 || nx >= bw as isize || ny >= bh as isize {
                    continue;
                }
                let n = ny as usize * bw + nx as usize;
                let gi = (y0 as usize + ny as usize) * width as usize + x0 as usize + nx as usize;
                // Diagonal steps are about 1.4 times longer.
                let step = u32::from(cost[gi]) * if dx != 0 && dy != 0 { 7 } else { 5 };
                let nd = d + step;
                if nd < dist[n] {
                    dist[n] = nd;
                    prev[n] = i;
                    heap.push(Reverse((nd, n)));
                }
            }
        }
    }
    let mut path = Vec::new();
    let mut i = goal;
    while i != usize::MAX {
        // Local indices are inside the bounding box, so they fit in `u32`.
        path.push((x0 + (i % bw) as u32, y0 + (i / bw) as u32));
        i = prev[i];
    }
    path.reverse();
    Ok(path)
}

/// Magnetic Lasso: snaps the segments between consecutive anchors to image edges and fills the
/// closed outline. Needs at least three anchors.
pub fn magnetic_lasso(
    width: u32,
    height: u32,
    rgba: &[u8],
    anchors: &[(u32, u32)],
) -> Result<Selection, SelectionError> {
    let cost = edge_cost_map(width, height, rgba)?;
    let mut outline: Vec<(f64, f64)> = Vec::new();
    for i in 0..anchors.len() {
        let (a, b) = (anchors[i], anchors[(i + 1) % anchors.len()]);
        for (x, y) in live_wire(&cost, width, height, a, b, 16)? {
            outline.push((f64::from(x) + 0.5, f64::from(y) + 0.5));
        }
    }
    Ok(lasso(width, height, &outline))
}

// ----- colour based -----------------------------------------------------------------------

fn within(seed: &[u8], p: &[u8], tolerance: u8) -> bool {
    seed.iter().zip(p).all(|(&a, &b)| a.abs_diff(b) <= tolerance)
}

/// Magic Wand: selects the pixels connected (4-neighbourhood) to the seed whose every channel
/// (R, G, B, A) differs from the seed pixel by at most `tolerance`. Only contiguous pixels are
/// selected.
pub fn magic_wand(
    width: u32,
    height: u32,
    rgba: &[u8],
    seed: (u32, u32),
    tolerance: u8,
) -> Result<Selection, SelectionError> {
    check_rgba(width, height, rgba)?;
    if seed.0 >= width || seed.1 >= height {
        return Err(SelectionError::OutOfBounds);
    }
    let w = width as usize;
    let px = |i: usize| &rgba[i * 4..i * 4 + 4];
    let start = seed.1 as usize * w + seed.0 as usize;
    let seed_px = [rgba[start * 4], rgba[start * 4 + 1], rgba[start * 4 + 2], rgba[start * 4 + 3]];
    let mut s = Selection::empty(width, height);
    let mut stack = vec![start];
    s.data[start] = 255;
    while let Some(i) = stack.pop() {
        let (x, y) = (i % w, i / w);
        let mut visit = |n: usize| {
            if s.data[n] == 0 && within(&seed_px, px(n), tolerance) {
                s.data[n] = 255;
                stack.push(n);
            }
        };
        if x > 0 {
            visit(i - 1);
        }
        if x + 1 < w {
            visit(i + 1);
        }
        if y > 0 {
            visit(i - w);
        }
        if y + 1 < height as usize {
            visit(i + w);
        }
    }
    Ok(s)
}

fn lab_of(p: &[u8]) -> lamina_color::space::Lab {
    rgb_to_lab(Rgb { r: f64::from(p[0]) / 255.0, g: f64::from(p[1]) / 255.0, b: f64::from(p[2]) / 255.0 })
}

/// Colour Range: selects every pixel (contiguous or not) whose CIELAB distance (dE76) to
/// `sample` is at most `fuzziness`. Transparent pixels are never selected.
pub fn color_range(
    width: u32,
    height: u32,
    rgba: &[u8],
    sample: [u8; 3],
    fuzziness: f64,
) -> Result<Selection, SelectionError> {
    check_rgba(width, height, rgba)?;
    let target = lab_of(&sample);
    let data = rgba
        .as_chunks::<4>().0.iter()
        .map(|p| if p[3] > 0 && delta_e76(target, lab_of(p)) <= fuzziness { 255 } else { 0 })
        .collect();
    Ok(Selection { width, height, data })
}

/// Luminance Range: selects pixels whose luminance (Rec. 709 on the encoded values) lies in
/// `lo..=hi`. Transparent pixels are never selected.
pub fn luminance_range(width: u32, height: u32, rgba: &[u8], lo: u8, hi: u8) -> Result<Selection, SelectionError> {
    check_rgba(width, height, rgba)?;
    let data = rgba
        .as_chunks::<4>().0.iter()
        .map(|p| {
            // `luma` stays within 0..=255, so rounding to a byte cannot overflow.
            let l = luma(p).round() as u8;
            if p[3] > 0 && l >= lo && l <= hi {
                255
            } else {
                0
            }
        })
        .collect();
    Ok(Selection { width, height, data })
}

// ----- quick mask -------------------------------------------------------------------------

/// Quick Mask overlay for a selection: RGBA pixels of `color` whose alpha is `color[3]` where
/// the pixel is unselected and fades to 0 where it is selected (Req 30.3).
pub fn quick_mask_overlay(sel: &Selection, color: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(sel.data.len() * 4);
    for &v in &sel.data {
        let a = (u32::from(255 - v) * u32::from(color[3]) + 127) / 255;
        out.extend_from_slice(&[color[0], color[1], color[2], u8::try_from(a).unwrap_or(255)]);
    }
    out
}

/// Converts a Quick Mask overlay back to a selection. `max_alpha` is the overlay's alpha over
/// fully unselected pixels (`color[3]` given to [`quick_mask_overlay`]).
pub fn selection_from_quick_mask(
    width: u32,
    height: u32,
    overlay: &[u8],
    max_alpha: u8,
) -> Result<Selection, SelectionError> {
    check_rgba(width, height, overlay)?;
    if max_alpha == 0 {
        return Ok(Selection::full(width, height));
    }
    let data = overlay
        .as_chunks::<4>().0.iter()
        .map(|p| {
            let unsel = (u32::from(p[3]) * 255 + u32::from(max_alpha) / 2) / u32::from(max_alpha);
            255 - u8::try_from(unsel.min(255)).unwrap_or(255)
        })
        .collect();
    Ok(Selection { width, height, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
        (0..w * h).flat_map(|_| px).collect()
    }

    #[test]
    fn algebra_matches_set_operations() {
        let a = marquee_rect(10, 10, (0.0, 0.0), (6.0, 10.0));
        let b = marquee_rect(10, 10, (4.0, 0.0), (10.0, 10.0));
        let u = a.add(&b).unwrap();
        let d = a.subtract(&b).unwrap();
        let i = a.intersect(&b).unwrap();
        for x in 0..10 {
            let (ina, inb) = (a.get(x, 3) > 0, b.get(x, 3) > 0);
            assert_eq!(u.get(x, 3) > 0, ina || inb);
            assert_eq!(d.get(x, 3) > 0, ina && !inb);
            assert_eq!(i.get(x, 3) > 0, ina && inb);
        }
        assert_eq!(a.invert().invert(), a);
        assert!(a.add(&Selection::empty(2, 2)).is_err());
    }

    #[test]
    fn marquee_shapes_cover_expected_pixels() {
        let r = marquee_rect(8, 8, (6.0, 5.0), (2.0, 1.0));
        assert_eq!((r.get(2, 1), r.get(5, 4), r.get(6, 4), r.get(1, 1)), (255, 255, 0, 0));
        let e = marquee_ellipse(20, 20, (0.0, 0.0), (20.0, 20.0));
        assert_eq!((e.get(10, 10), e.get(0, 0)), (255, 0));
    }

    #[test]
    fn lasso_fills_a_triangle() {
        let s = lasso(10, 10, &[(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)]);
        assert_eq!((s.get(1, 1), s.get(8, 8)), (255, 0));
        assert!(lasso(10, 10, &[(0.0, 0.0), (5.0, 5.0)]).is_empty());
    }

    #[test]
    fn feather_softens_edges_and_keeps_interior() {
        let s = marquee_rect(21, 21, (5.0, 5.0), (16.0, 16.0)).feather(1);
        assert_eq!(s.get(10, 10), 255);
        let edge = s.get(5, 10);
        assert!(edge > 0 && edge < 255);
        assert_eq!(s.get(0, 0), 0);
    }

    #[test]
    fn wand_is_contiguous_and_tolerance_bound() {
        // Left and right halves are the same red, separated by a blue column.
        let (w, h) = (7u32, 3u32);
        let mut img = solid(w, h, [200, 0, 0, 255]);
        for y in 0..h {
            let i = (y * w + 3) as usize * 4;
            img[i..i + 4].copy_from_slice(&[0, 0, 200, 255]);
        }
        let s = magic_wand(w, h, &img, (0, 0), 10).unwrap();
        assert_eq!((s.get(2, 1), s.get(3, 1), s.get(5, 1)), (255, 0, 0));
        // Slightly different red joins within tolerance only.
        img[4..8].copy_from_slice(&[205, 0, 0, 255]);
        assert_eq!(magic_wand(w, h, &img, (0, 0), 10).unwrap().get(1, 0), 255);
        assert_eq!(magic_wand(w, h, &img, (0, 0), 2).unwrap().get(1, 0), 0);
        assert!(magic_wand(w, h, &img, (9, 0), 2).is_err());
    }

    #[test]
    fn colour_and_luminance_range_pick_by_value() {
        let mut img = solid(4, 1, [255, 0, 0, 255]);
        img[8..12].copy_from_slice(&[10, 10, 10, 255]);
        let c = color_range(4, 1, &img, [255, 0, 0], 5.0).unwrap();
        assert_eq!((c.get(0, 0), c.get(2, 0)), (255, 0));
        let l = luminance_range(4, 1, &img, 0, 30).unwrap();
        assert_eq!((l.get(0, 0), l.get(2, 0)), (0, 255));
    }

    #[test]
    fn magnetic_lasso_follows_an_edge() {
        // A bright square on black; anchors placed slightly off its corners.
        let (w, h) = (40u32, 40u32);
        let mut img = solid(w, h, [0, 0, 0, 255]);
        for y in 10..30 {
            for x in 10..30 {
                let i = (y * w + x) as usize * 4;
                img[i..i + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
        let s = magnetic_lasso(w, h, &img, &[(10, 10), (29, 10), (29, 29), (10, 29)]).unwrap();
        assert_eq!(s.get(20, 20), 255);
        assert_eq!(s.get(5, 5), 0);
        assert!(magnetic_lasso(w, h, &img, &[(10, 10), (90, 10), (29, 29)]).is_err());
    }

    #[test]
    fn quick_mask_round_trips() {
        let s = marquee_rect(6, 6, (1.0, 1.0), (4.0, 5.0));
        let overlay = quick_mask_overlay(&s, [255, 0, 0, 128]);
        assert_eq!(overlay[3], 128); // unselected corner
        assert_eq!(overlay[(6 + 1) * 4 + 3], 0); // selected pixel
        assert_eq!(selection_from_quick_mask(6, 6, &overlay, 128).unwrap(), s);
    }
}
