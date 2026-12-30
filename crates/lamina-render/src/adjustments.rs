//! Adjustment Layers in the compositor (Req 27.2, 27.3).
//!
//! # GPU status
//!
//! Vello has no hook for custom fragment passes, so the WGSL path (1D/3D textures and
//! uniforms from the design) is not wired up. Instead the CPU reference in
//! `lamina_raster::adjust` runs over the tiles that are visible, which is the same set the
//! raster layer drawer already requests ([`RasterTiles`](crate::RasterTiles)). Tiles are
//! 256 px, so a parameter change re-runs at most the visible tiles. [`adjust_tiles`] is the
//! entry point `RasterTiles::draw` calls before upload.
//!
//! # Where adjustments apply
//!
//! `SceneBuilder` collects the visible Adjustment siblings that sit above a node in its parent
//! and passes them, bottom to top, to every raster layer drawn in that subtree. The hash of
//! that stack is part of the tile cache key, so editing parameters re-bakes only tiles that
//! are drawn again. A raster layer mask on the adjustment node is read through
//! `RasterTileSource::mask_tile` and passed as the mask of [`adjust_tile`]; vector content is not adjusted.
//! A future GPU pass must match this output; the CPU result is the golden reference.

use lamina_raster::adjust::{apply_adjustment, AdjustError, Px};
use lamina_scene::AdjustmentKind;

use crate::TilePixels;

/// Applies `kind` to one RGBA8 tile. `mask` holds one coverage byte per pixel (255 fully
/// visible, 0 hidden), or `None` for the whole tile. Fails, leaving the tile unchanged, on
/// invalid parameters or a mask of the wrong length.
pub fn adjust_tile(kind: &AdjustmentKind, tile: &mut TilePixels, mask: Option<&[u8]>) -> Result<(), AdjustError> {
    let n = (tile.width as usize) * (tile.height as usize);
    if tile.rgba.len() != n * 4 {
        return Err(AdjustError::MaskSize { pixels: n, mask: tile.rgba.len() / 4 });
    }
    let mask_f: Option<Vec<f32>> = mask.map(|m| m.iter().map(|&v| f32::from(v) / 255.0).collect());
    let mut px: Vec<Px> = tile
        .rgba
        .as_chunks::<4>().0.iter()
        .map(|c| [f32::from(c[0]) / 255.0, f32::from(c[1]) / 255.0, f32::from(c[2]) / 255.0, f32::from(c[3]) / 255.0])
        .collect();
    apply_adjustment(kind, &mut px, mask_f.as_deref())?;
    for (dst, p) in tile.rgba.as_chunks_mut::<4>().0.iter_mut().zip(&px) {
        for k in 0..3 {
            dst[k] = (p[k] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
    Ok(())
}

/// Applies `kind` to every tile in `tiles`, each with its own optional mask. Stops at the
/// first error; tiles processed before it stay adjusted.
pub fn adjust_tiles<'a>(
    kind: &AdjustmentKind,
    tiles: impl IntoIterator<Item = (&'a mut TilePixels, Option<&'a [u8]>)>,
) -> Result<usize, AdjustError> {
    let mut done = 0;
    for (tile, mask) in tiles {
        adjust_tile(kind, tile, mask)?;
        done += 1;
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile() -> TilePixels {
        TilePixels { width: 2, height: 2, rgba: vec![10, 20, 30, 255, 200, 100, 50, 128, 0, 0, 0, 255, 255, 255, 255, 0] }
    }

    #[test]
    fn invert_respects_mask_and_alpha() {
        let src = tile();
        let mut t = tile();
        adjust_tile(&AdjustmentKind::Invert, &mut t, Some(&[255, 0, 255, 0])).unwrap();
        assert_eq!(&t.rgba[0..4], &[245, 235, 225, 255]);
        assert_eq!(&t.rgba[4..8], &src.rgba[4..8]);
        assert_eq!(&t.rgba[8..12], &[255, 255, 255, 255]);
        assert_eq!(&t.rgba[12..16], &src.rgba[12..16]);
    }

    #[test]
    fn identity_keeps_bytes() {
        let src = tile();
        let mut t = tile();
        adjust_tile(&AdjustmentKind::default_for("levels").unwrap(), &mut t, None).unwrap();
        assert_eq!(t.rgba, src.rgba);
    }
}
