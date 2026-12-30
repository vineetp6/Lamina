//! Tile pyramid addressing (Requirement 9.1).

/// Tile edge length in pixels.
pub const TILE_SIZE: u32 = 256;

/// A rectangle in level-0 (full resolution) image pixels. `x1`/`y1` are exclusive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PixelRect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

/// Address of one tile at one mip level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey {
    pub level: u32,
    pub x: u32,
    pub y: u32,
}

/// Mip level for a zoom factor: `floor(log2(1/zoom))`, clamped to `0..=max_level`.
/// Non-finite or non-positive zoom maps to the coarsest level.
pub fn mip_level(zoom: f64, max_level: u32) -> u32 {
    if !zoom.is_finite() || zoom <= 0.0 {
        return max_level;
    }
    let l = (1.0 / zoom).log2().floor();
    if l <= 0.0 {
        0
    } else {
        (l as u32).min(max_level)
    }
}

/// Number of mip levels needed so the coarsest level fits in one tile.
pub fn level_count(width: u32, height: u32) -> u32 {
    let mut level = 0;
    let mut extent = u64::from(width.max(height).max(1));
    while extent > u64::from(TILE_SIZE) {
        extent = extent.div_ceil(2);
        level += 1;
    }
    level + 1
}

/// Tiles at the mip level chosen for `zoom` that intersect `rect`, clamped to the image.
/// Rows are returned in row-major order. The set covers the rect and never extends past it
/// by more than the partial tile at each edge.
pub fn visible_tiles(rect: PixelRect, zoom: f64, width: u32, height: u32) -> Vec<TileKey> {
    if width == 0 || height == 0 || rect.x1.partial_cmp(&rect.x0) != Some(std::cmp::Ordering::Greater)
        || rect.y1.partial_cmp(&rect.y0) != Some(std::cmp::Ordering::Greater) {
        return Vec::new();
    }
    let level = mip_level(zoom, level_count(width, height) - 1);
    let span = f64::from(TILE_SIZE) * f64::from(1u32 << level.min(31));
    let cols = (f64::from(width) / span).ceil() as i64;
    let rows = (f64::from(height) / span).ceil() as i64;
    let range = |lo: f64, hi: f64, n: i64| -> Option<(u32, u32)> {
        let a = (lo / span).floor().max(0.0) as i64;
        // Exclusive upper edge: a rect ending exactly on a tile boundary excludes that tile.
        let b = ((hi / span).ceil() as i64 - 1).min(n - 1);
        (a <= b).then_some((a as u32, b as u32))
    };
    let (Some((xa, xb)), Some((ya, yb))) = (range(rect.x0, rect.x1, cols), range(rect.y0, rect.y1, rows))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for y in ya..=yb {
        for x in xa..=xb {
            out.push(TileKey { level, x, y });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_level_follows_zoom() {
        assert_eq!(mip_level(1.0, 8), 0);
        assert_eq!(mip_level(2.0, 8), 0);
        assert_eq!(mip_level(0.5, 8), 1);
        assert_eq!(mip_level(0.3, 8), 1);
        assert_eq!(mip_level(0.25, 8), 2);
        assert_eq!(mip_level(0.001, 3), 3);
        assert_eq!(mip_level(0.0, 3), 3);
    }

    #[test]
    fn level_count_fits_top_in_one_tile() {
        assert_eq!(level_count(256, 100), 1);
        assert_eq!(level_count(257, 1), 2);
        assert_eq!(level_count(4096, 4096), 5);
    }

    #[test]
    fn visible_tiles_cover_rect() {
        let r = PixelRect { x0: 200.0, y0: 0.0, x1: 600.0, y1: 256.0 };
        let t = visible_tiles(r, 1.0, 1024, 1024);
        let xs: Vec<u32> = t.iter().map(|k| k.x).collect();
        assert_eq!(xs, vec![0, 1, 2]);
        assert!(t.iter().all(|k| k.y == 0 && k.level == 0));
    }

    #[test]
    fn visible_tiles_use_coarser_level_and_clamp() {
        let r = PixelRect { x0: -500.0, y0: -500.0, x1: 5000.0, y1: 5000.0 };
        let t = visible_tiles(r, 0.5, 1024, 1024);
        assert_eq!(t.len(), 4); // level 1: 512 px per tile, 2x2
        assert!(t.iter().all(|k| k.level == 1));
    }

    #[test]
    fn empty_or_outside_rect_yields_nothing() {
        let r = PixelRect { x0: 2000.0, y0: 0.0, x1: 3000.0, y1: 10.0 };
        assert!(visible_tiles(r, 1.0, 1024, 1024).is_empty());
        let r = PixelRect { x0: 5.0, y0: 5.0, x1: 5.0, y1: 9.0 };
        assert!(visible_tiles(r, 1.0, 1024, 1024).is_empty());
    }
}
