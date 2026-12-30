//! CPU reference for Smart Filters (Req 29): separable Gaussian blur, motion and radial blur,
//! Unsharp Mask, Smart Sharpen, High Pass, seeded Film Grain and Frequency Separation.
//!
//! Every function takes the source by shared reference and returns a new buffer, so the
//! filtered Node's source pixels are never modified (Req 29.4). Images are straight-alpha RGBA8
//! (`image::RgbaImage`).
//!
//! Blurs that move pixels around (Gaussian, motion, radial) work on premultiplied colour so
//! transparent pixels do not bleed black. The detail filters (Unsharp Mask, Smart Sharpen, High
//! Pass, Frequency Separation) work on the straight colour channels and pass alpha through,
//! because their result is a difference of colours, not a coverage.

use image::RgbaImage;

/// Largest blur radius or distance accepted, in pixels. Larger values are clamped.
pub const MAX_RADIUS: f32 = 250.0;

// ---------------------------------------------------------------------------------------------
// Float buffer
// ---------------------------------------------------------------------------------------------

/// Interleaved RGBA floats in `0..=1`.
#[derive(Clone)]
pub(crate) struct FBuf {
    pub w: usize,
    pub h: usize,
    pub d: Vec<f32>,
}

impl FBuf {
    fn from_image(img: &RgbaImage, premultiply: bool) -> Self {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let mut d = Vec::with_capacity(w * h * 4);
        for p in img.pixels() {
            let a = f32::from(p[3]) / 255.0;
            let k = if premultiply { a } else { 1.0 };
            d.extend_from_slice(&[f32::from(p[0]) / 255.0 * k, f32::from(p[1]) / 255.0 * k, f32::from(p[2]) / 255.0 * k, a]);
        }
        Self { w, h, d }
    }

    fn to_image(&self, premultiplied: bool) -> RgbaImage {
        let mut out = RgbaImage::new(self.w as u32, self.h as u32);
        for (px, c) in out.pixels_mut().zip(self.d.as_chunks::<4>().0.iter()) {
            let a = c[3].clamp(0.0, 1.0);
            let k = if premultiplied && a > 0.0 { 1.0 / a } else { 1.0 };
            let q = |v: f32| (v * k).clamp(0.0, 1.0).mul_add(255.0, 0.5) as u8;
            px.0 = [q(c[0]), q(c[1]), q(c[2]), (a * 255.0 + 0.5) as u8];
        }
        out
    }

    fn at(&self, x: usize, y: usize) -> &[f32] {
        let i = (y * self.w + x) * 4;
        &self.d[i..i + 4]
    }

    /// Bilinear sample with the edge pixels extended.
    fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        let x = x.clamp(0.0, (self.w - 1) as f32);
        let y = y.clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let mut out = [0.0; 4];
        for (c, o) in out.iter_mut().enumerate() {
            let top = self.at(x0, y0)[c] * (1.0 - fx) + self.at(x1, y0)[c] * fx;
            let bot = self.at(x0, y1)[c] * (1.0 - fx) + self.at(x1, y1)[c] * fx;
            *o = top * (1.0 - fy) + bot * fy;
        }
        out
    }
}

fn kernel(sigma: f32) -> Vec<f32> {
    let half = (sigma * 3.0).ceil().max(1.0) as i32;
    let mut k: Vec<f32> = (-half..=half).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = k.iter().sum();
    for v in &mut k {
        *v /= sum;
    }
    k
}

/// Separable Gaussian blur of `ch` interleaved channels. Edge pixels are extended.
pub(crate) fn blur_interleaved(src: &[f32], w: usize, h: usize, ch: usize, sigma: f32) -> Vec<f32> {
    if w == 0 || h == 0 || sigma <= 0.0 || !sigma.is_finite() {
        return src.to_vec();
    }
    let k = kernel(sigma.min(MAX_RADIUS));
    let half = (k.len() / 2) as i64;
    let mut tmp = vec![0.0f32; src.len()];
    for y in 0..h {
        for x in 0..w {
            for c in 0..ch {
                let mut acc = 0.0;
                for (i, kv) in k.iter().enumerate() {
                    let sx = (x as i64 + i as i64 - half).clamp(0, w as i64 - 1) as usize;
                    acc += kv * src[(y * w + sx) * ch + c];
                }
                tmp[(y * w + x) * ch + c] = acc;
            }
        }
    }
    let mut out = vec![0.0f32; src.len()];
    for y in 0..h {
        for x in 0..w {
            for c in 0..ch {
                let mut acc = 0.0;
                for (i, kv) in k.iter().enumerate() {
                    let sy = (y as i64 + i as i64 - half).clamp(0, h as i64 - 1) as usize;
                    acc += kv * tmp[(sy * w + x) * ch + c];
                }
                out[(y * w + x) * ch + c] = acc;
            }
        }
    }
    out
}

fn blurred(f: &FBuf, sigma: f32) -> FBuf {
    FBuf { w: f.w, h: f.h, d: blur_interleaved(&f.d, f.w, f.h, 4, sigma) }
}

fn clamp_param(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, MAX_RADIUS)
    } else {
        0.0
    }
}

// ---------------------------------------------------------------------------------------------
// Blurs
// ---------------------------------------------------------------------------------------------

/// Gaussian blur with standard deviation `radius` pixels.
pub fn gaussian_blur(src: &RgbaImage, radius: f32) -> RgbaImage {
    let r = clamp_param(radius);
    if r <= 0.0 || src.width() == 0 || src.height() == 0 {
        return src.clone();
    }
    blurred(&FBuf::from_image(src, true), r).to_image(true)
}

/// Motion blur: the average of samples along a line of `distance` pixels centred on each
/// pixel, at `angle_deg` degrees from the x axis.
pub fn motion_blur(src: &RgbaImage, angle_deg: f32, distance: f32) -> RgbaImage {
    let dist = clamp_param(distance);
    if dist <= 0.0 || src.width() == 0 || src.height() == 0 {
        return src.clone();
    }
    let f = FBuf::from_image(src, true);
    let (s, c) = angle_deg.to_radians().sin_cos();
    let n = dist.ceil() as usize + 1;
    let mut out = f.clone();
    for y in 0..f.h {
        for x in 0..f.w {
            let mut acc = [0.0f32; 4];
            for i in 0..n {
                let t = if n == 1 { 0.0 } else { (i as f32 / (n - 1) as f32 - 0.5) * dist };
                let p = f.sample(x as f32 + c * t, y as f32 + s * t);
                for (a, v) in acc.iter_mut().zip(p) {
                    *a += v;
                }
            }
            let o = (y * f.w + x) * 4;
            for (d, a) in out.d[o..o + 4].iter_mut().zip(acc) {
                *d = a / n as f32;
            }
        }
    }
    out.to_image(true)
}

/// How [`radial_blur`] smears the image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RadialMode {
    /// Rotate samples around the centre.
    #[default]
    Spin,
    /// Scale samples toward and away from the centre.
    Zoom,
}

/// Radial blur around `center` (fractions of the width and height). `amount` is the sweep in
/// degrees for [`RadialMode::Spin`] and a percentage of scale for [`RadialMode::Zoom`].
pub fn radial_blur(src: &RgbaImage, mode: RadialMode, amount: f32, center: (f32, f32)) -> RgbaImage {
    let amount = clamp_param(amount).min(100.0);
    if amount <= 0.0 || src.width() == 0 || src.height() == 0 {
        return src.clone();
    }
    let f = FBuf::from_image(src, true);
    let (cx, cy) = (center.0 * (f.w - 1) as f32, center.1 * (f.h - 1) as f32);
    let n = (amount.ceil() as usize * 2 + 1).clamp(3, 65);
    let mut out = f.clone();
    for y in 0..f.h {
        for x in 0..f.w {
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            let mut acc = [0.0f32; 4];
            for i in 0..n {
                let t = i as f32 / (n - 1) as f32 - 0.5;
                let (sx, sy) = match mode {
                    RadialMode::Spin => {
                        let (s, c) = (t * amount).to_radians().sin_cos();
                        (cx + dx * c - dy * s, cy + dx * s + dy * c)
                    }
                    RadialMode::Zoom => {
                        let k = 1.0 + t * amount / 100.0;
                        (cx + dx * k, cy + dy * k)
                    }
                };
                let p = f.sample(sx, sy);
                for (a, v) in acc.iter_mut().zip(p) {
                    *a += v;
                }
            }
            let o = (y * f.w + x) * 4;
            for (d, a) in out.d[o..o + 4].iter_mut().zip(acc) {
                *d = a / n as f32;
            }
        }
    }
    out.to_image(true)
}

// ---------------------------------------------------------------------------------------------
// Detail filters (straight colour, alpha passed through)
// ---------------------------------------------------------------------------------------------

fn detail_pass(src: &RgbaImage, radius: f32, f: impl Fn(f32, f32) -> f32) -> RgbaImage {
    let r = clamp_param(radius);
    if src.width() == 0 || src.height() == 0 {
        return src.clone();
    }
    let orig = FBuf::from_image(src, false);
    let blur = blurred(&orig, r);
    let mut out = orig.clone();
    for (o, b) in out.d.as_chunks_mut::<4>().0.iter_mut().zip(blur.d.as_chunks::<4>().0.iter()) {
        for k in 0..3 {
            o[k] = f(o[k], b[k]);
        }
    }
    out.to_image(false)
}

/// Unsharp Mask: `original + amount * (original - blurred)`. Differences smaller than
/// `threshold` (0 to 255 levels) are left alone. `amount` of 1.0 is 100%.
pub fn unsharp_mask(src: &RgbaImage, amount: f32, radius: f32, threshold: f32) -> RgbaImage {
    let t = threshold.max(0.0) / 255.0;
    let amount = if amount.is_finite() { amount.clamp(0.0, 10.0) } else { 0.0 };
    detail_pass(src, radius, move |o, b| {
        let d = o - b;
        if d.abs() < t {
            o
        } else {
            (o + amount * d).clamp(0.0, 1.0)
        }
    })
}

/// Smart Sharpen: like Unsharp Mask, but small differences are attenuated smoothly instead of
/// cut off, so noise is not boosted. `reduce_noise` is 0 (none) to 1 (strongest).
pub fn smart_sharpen(src: &RgbaImage, amount: f32, radius: f32, reduce_noise: f32) -> RgbaImage {
    let amount = if amount.is_finite() { amount.clamp(0.0, 10.0) } else { 0.0 };
    let t = reduce_noise.clamp(0.0, 1.0) * 0.1;
    detail_pass(src, radius, move |o, b| {
        let d = o - b;
        let w = if t > 0.0 { d * d / (d * d + t * t) } else { 1.0 };
        (o + amount * w * d).clamp(0.0, 1.0)
    })
}

/// High Pass: `source - blurred + 0.5`, clamped. Flat areas become mid grey.
pub fn high_pass(src: &RgbaImage, radius: f32) -> RgbaImage {
    detail_pass(src, radius, |o, b| (o - b + 0.5).clamp(0.0, 1.0))
}

/// splitmix64 finaliser: a well-mixed hash of one word.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Film Grain: monochrome noise from a seeded hash, so the same `seed` always gives the same
/// output. `amount` is the peak strength (0 to 1), `size` the grain cell edge in pixels.
pub fn film_grain(src: &RgbaImage, amount: f32, size: f32, seed: u64) -> RgbaImage {
    let amount = if amount.is_finite() { amount.clamp(0.0, 1.0) } else { 0.0 };
    let cell = if size.is_finite() { size.clamp(1.0, 64.0) as u32 } else { 1 };
    let mut out = src.clone();
    for (x, y, p) in out.enumerate_pixels_mut() {
        let key = (u64::from(y / cell) << 32) | u64::from(x / cell);
        let n = (mix(key ^ mix(seed)) >> 40) as f32 / 16_777_215.0 * 2.0 - 1.0;
        let d = n * amount;
        for c in p.0.iter_mut().take(3) {
            *c = (f32::from(*c) / 255.0 + d).clamp(0.0, 1.0).mul_add(255.0, 0.5) as u8;
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Frequency Separation
// ---------------------------------------------------------------------------------------------

/// Splits `src` into a low-frequency and a high-frequency layer (Req 29.3).
///
/// `low` is `gaussian(src, radius)` on the colour channels. `high` is the detail
/// `(src - low) / 2 + 0.5`, which stays in range for any input (the plain `src - low + 0.5` of
/// High Pass clips when the detail exceeds 0.5). Alpha is copied to both layers.
/// [`recombine_frequency`], and a Linear Light blend of `high` over `low`
/// (`low + 2 * (high - 0.5)`), give back `src` to within 1/255 per channel.
pub fn frequency_separation(src: &RgbaImage, radius: f32) -> (RgbaImage, RgbaImage) {
    let orig = FBuf::from_image(src, false);
    let mut low = src.clone();
    if src.width() > 0 && src.height() > 0 {
        let blur = blurred(&orig, clamp_param(radius));
        for (p, b) in low.pixels_mut().zip(blur.d.as_chunks::<4>().0.iter()) {
            for k in 0..3 {
                p[k] = (b[k].clamp(0.0, 1.0)).mul_add(255.0, 0.5) as u8;
            }
        }
    }
    let mut high = src.clone();
    for ((h, l), s) in high.pixels_mut().zip(low.pixels()).zip(src.pixels()) {
        for k in 0..3 {
            let d = (f32::from(s[k]) - f32::from(l[k])) / 255.0;
            h[k] = (d * 0.5 + 0.5).clamp(0.0, 1.0).mul_add(255.0, 0.5) as u8;
        }
    }
    (low, high)
}

/// Linear Light recombination of a [`frequency_separation`] pair. Alpha comes from `low`.
/// The images must be the same size; otherwise `low` is returned unchanged.
pub fn recombine_frequency(low: &RgbaImage, high: &RgbaImage) -> RgbaImage {
    if low.dimensions() != high.dimensions() {
        return low.clone();
    }
    let mut out = low.clone();
    for ((o, l), h) in out.pixels_mut().zip(low.pixels()).zip(high.pixels()) {
        for k in 0..3 {
            let v = f32::from(l[k]) + 2.0 * (f32::from(h[k]) - 127.5);
            o[k] = v.clamp(0.0, 255.0).round() as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(w: u32, h: u32, seed: u64) -> RgbaImage {
        let mut img = RgbaImage::new(w, h);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let m = mix(seed ^ (u64::from(y) << 32 | u64::from(x)));
            p.0 = [m as u8, (m >> 8) as u8, (m >> 16) as u8, 255];
        }
        img
    }

    fn flat(w: u32, h: u32, c: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba(c))
    }

    #[test]
    fn blurs_keep_flat_colour_and_do_not_touch_the_source() {
        let src = flat(12, 9, [200, 100, 50, 255]);
        let keep = src.clone();
        for out in [
            gaussian_blur(&src, 2.0),
            motion_blur(&src, 30.0, 6.0),
            radial_blur(&src, RadialMode::Spin, 10.0, (0.5, 0.5)),
            radial_blur(&src, RadialMode::Zoom, 10.0, (0.5, 0.5)),
        ] {
            assert_eq!(out.dimensions(), src.dimensions());
            for (a, b) in out.pixels().zip(src.pixels()) {
                for k in 0..4 {
                    assert!(a[k].abs_diff(b[k]) <= 1);
                }
            }
        }
        assert_eq!(src, keep);
    }

    #[test]
    fn gaussian_spreads_a_point_symmetrically() {
        let mut src = flat(15, 15, [0, 0, 0, 255]);
        src.put_pixel(7, 7, image::Rgba([255, 255, 255, 255]));
        let out = gaussian_blur(&src, 1.5);
        assert!(out.get_pixel(7, 7)[0] < 255 && out.get_pixel(7, 7)[0] > out.get_pixel(8, 7)[0]);
        assert_eq!(out.get_pixel(6, 7), out.get_pixel(8, 7));
        assert_eq!(out.get_pixel(7, 6), out.get_pixel(7, 8));
    }

    #[test]
    fn transparent_pixels_do_not_bleed_black() {
        let mut src = RgbaImage::new(9, 1);
        src.put_pixel(4, 0, image::Rgba([255, 0, 0, 255]));
        let out = gaussian_blur(&src, 1.0);
        assert_eq!(out.get_pixel(5, 0)[0], 255, "colour stays pure red where alpha > 0");
        assert!(out.get_pixel(5, 0)[3] > 0);
    }

    #[test]
    fn high_pass_of_flat_is_mid_grey_and_unsharp_keeps_flat() {
        let src = flat(8, 8, [10, 200, 90, 255]);
        let hp = high_pass(&src, 2.0);
        assert!(hp.pixels().all(|p| p.0[..3].iter().all(|c| c.abs_diff(128) <= 1) && p[3] == 255));
        assert_eq!(unsharp_mask(&src, 2.0, 2.0, 0.0), src);
        assert_eq!(smart_sharpen(&src, 2.0, 2.0, 0.5), src);
    }

    #[test]
    fn unsharp_increases_edge_contrast_and_threshold_blocks_it() {
        let mut src = flat(10, 4, [100, 100, 100, 255]);
        for y in 0..4 {
            for x in 5..10 {
                src.put_pixel(x, y, image::Rgba([150, 150, 150, 255]));
            }
        }
        let sharp = unsharp_mask(&src, 1.0, 1.5, 0.0);
        assert!(sharp.get_pixel(5, 1)[0] > 150 && sharp.get_pixel(4, 1)[0] < 100);
        assert_eq!(unsharp_mask(&src, 1.0, 1.5, 250.0), src);
    }

    #[test]
    fn film_grain_is_deterministic_per_seed() {
        let src = flat(16, 16, [128, 128, 128, 255]);
        let a = film_grain(&src, 0.2, 2.0, 7);
        assert_eq!(a, film_grain(&src, 0.2, 2.0, 7));
        assert_ne!(a, film_grain(&src, 0.2, 2.0, 8));
        assert_ne!(a, src);
        assert_eq!(film_grain(&src, 0.0, 2.0, 7), src);
    }

    #[test]
    fn frequency_separation_recombines_within_one_level() {
        for (seed, radius) in [(1, 0.0), (2, 1.0), (3, 4.0), (4, 12.0)] {
            let src = noise(24, 17, seed);
            let (low, high) = frequency_separation(&src, radius);
            let back = recombine_frequency(&low, &high);
            for (a, b) in src.pixels().zip(back.pixels()) {
                for k in 0..4 {
                    assert!(a[k].abs_diff(b[k]) <= 1, "{a:?} vs {b:?}");
                }
            }
        }
    }

    #[test]
    fn frequency_separation_leaves_the_source_alone() {
        let src = noise(10, 10, 9);
        let keep = src.clone();
        let _ = frequency_separation(&src, 3.0);
        let _ = high_pass(&src, 3.0);
        let _ = film_grain(&src, 0.5, 1.0, 1);
        assert_eq!(src, keep);
    }
}
