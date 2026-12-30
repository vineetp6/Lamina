//! Alpha lock (Req 23.3): brush writes to a locked Raster_Layer leave its alpha unchanged.

/// Restores the alpha channel of `after` from `before`, for straight-alpha RGBA8 pixels.
///
/// Colour channels of `after` are kept as the brush wrote them. Pixels are compared up to the
/// shorter slice; trailing partial pixels are ignored.
pub fn enforce_alpha_lock(before: &[u8], after: &mut [u8]) {
    let (before, _) = before.as_chunks::<4>();
    let (after, _) = after.as_chunks_mut::<4>();
    for (b, a) in before.iter().zip(after.iter_mut()) {
        a[3] = b[3];
    }
}

/// Alpha-locked write of one pixel: the result keeps `dst`'s alpha and takes the colour that
/// `src` (straight alpha) would produce when painted over `dst` with source-over.
pub fn alpha_locked_over(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let da = f32::from(dst[3]) / 255.0;
    if da == 0.0 {
        return dst;
    }
    let sa = f32::from(src[3]) / 255.0;
    // Source-over in a layer whose alpha is pinned at `da`: the brush covers `sa` of the pixel.
    let mut out = [0u8; 4];
    for i in 0..3 {
        let c = f32::from(src[i]) * sa + f32::from(dst[i]) * (1.0 - sa);
        out[i] = c.round().clamp(0.0, 255.0) as u8;
    }
    out[3] = dst[3];
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_is_restored_and_colour_kept() {
        let before = [10, 20, 30, 0, 1, 2, 3, 200];
        let mut after = [90, 91, 92, 255, 5, 6, 7, 17];
        enforce_alpha_lock(&before, &mut after);
        assert_eq!(after, [90, 91, 92, 0, 5, 6, 7, 200]);
    }

    #[test]
    fn locked_write_keeps_alpha_and_ignores_transparent_pixels() {
        assert_eq!(alpha_locked_over([0, 0, 0, 0], [255, 0, 0, 255]), [0, 0, 0, 0]);
        let out = alpha_locked_over([0, 0, 255, 128], [255, 0, 0, 255]);
        assert_eq!(out, [255, 0, 0, 128]);
        let half = alpha_locked_over([0, 0, 255, 128], [255, 0, 0, 0]);
        assert_eq!(half, [0, 0, 255, 128]);
    }
}
