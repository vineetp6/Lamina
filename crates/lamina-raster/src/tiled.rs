//! In-memory raster images and the tiled mip pyramid (Requirements 9.1, 23.4).

use crate::pyramid::{level_count, TileKey, TILE_SIZE};
use crate::store::{StoreError, TileStore};
use std::collections::BTreeSet;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RasterError {
    /// Pixel buffer length is not `width * height * 4`, or a size is zero.
    BadSize { width: u32, height: u32, len: usize },
    /// A rectangle or patch lies outside the image.
    OutOfBounds,
    /// A tile is missing from the store.
    MissingTile(TileKey),
    Store(StoreError),
}

impl fmt::Display for RasterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadSize { width, height, len } => {
                write!(f, "a {width}x{height} RGBA8 image cannot have {len} bytes")
            }
            Self::OutOfBounds => write!(f, "the region lies outside the image"),
            Self::MissingTile(k) => write!(f, "tile {}/{}/{} is missing from the store", k.level, k.x, k.y),
            Self::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RasterError {}

impl From<StoreError> for RasterError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// A straight-alpha RGBA8 image, rows top to bottom.
#[derive(Clone, PartialEq, Eq)]
pub struct RasterImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl fmt::Debug for RasterImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RasterImage({}x{})", self.width, self.height)
    }
}

impl RasterImage {
    /// Wraps pixel bytes. Both sizes must be non-zero and `rgba.len() == width * height * 4`.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, RasterError> {
        let need = u64::from(width) * u64::from(height) * 4;
        if width == 0 || height == 0 || need != rgba.len() as u64 {
            return Err(RasterError::BadSize { width, height, len: rgba.len() });
        }
        Ok(Self { width, height, rgba })
    }

    /// A fully transparent image.
    pub fn transparent(width: u32, height: u32) -> Result<Self, RasterError> {
        let n = u64::from(width) * u64::from(height) * 4;
        let n = usize::try_from(n).map_err(|_| RasterError::BadSize { width, height, len: 0 })?;
        Self::from_rgba(width, height, vec![0; n])
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }

    fn idx(&self, x: u32, y: u32) -> usize {
        (y as usize * self.width as usize + x as usize) * 4
    }

    /// The pixel at `(x, y)`. Panics when outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = self.idx(x, y);
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }

    fn in_bounds(&self, x: u32, y: u32, w: u32, h: u32) -> bool {
        w > 0 && h > 0 && u64::from(x) + u64::from(w) <= u64::from(self.width) && u64::from(y) + u64::from(h) <= u64::from(self.height)
    }

    /// Copies a region out.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Result<RasterImage, RasterError> {
        if !self.in_bounds(x, y, w, h) {
            return Err(RasterError::OutOfBounds);
        }
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for row in y..y + h {
            let s = self.idx(x, row);
            out.extend_from_slice(&self.rgba[s..s + w as usize * 4]);
        }
        RasterImage::from_rgba(w, h, out)
    }

    /// Overwrites a region with `patch` placed at `(x, y)`.
    pub fn blit(&mut self, x: u32, y: u32, patch: &RasterImage) -> Result<(), RasterError> {
        if !self.in_bounds(x, y, patch.width, patch.height) {
            return Err(RasterError::OutOfBounds);
        }
        let row_len = patch.width as usize * 4;
        for r in 0..patch.height {
            let d = self.idx(x, y + r);
            let s = patch.idx(0, r);
            self.rgba[d..d + row_len].copy_from_slice(&patch.rgba[s..s + row_len]);
        }
        Ok(())
    }

    /// One pixel of the next mip level: the alpha-weighted mean of the up to 2x2 source pixels,
    /// so transparent pixels do not darken colours.
    fn mip_pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let (mut n, mut sa, mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32, 0u32, 0u32);
        for dy in 0..2 {
            for dx in 0..2 {
                let (px, py) = (x * 2 + dx, y * 2 + dy);
                if px < self.width && py < self.height {
                    let p = self.pixel(px, py);
                    let a = u32::from(p[3]);
                    n += 1;
                    sa += a;
                    sr += u32::from(p[0]) * a;
                    sg += u32::from(p[1]) * a;
                    sb += u32::from(p[2]) * a;
                }
            }
        }
        if sa == 0 {
            return [0, 0, 0, 0];
        }
        let c = |s: u32| ((s + sa / 2) / sa) as u8;
        [c(sr), c(sg), c(sb), ((sa + n / 2) / n) as u8]
    }

    /// The next mip level, `ceil(w/2)` by `ceil(h/2)`.
    pub fn downsample(&self) -> RasterImage {
        let (w, h) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            for x in 0..w {
                out.extend_from_slice(&self.mip_pixel(x, y));
            }
        }
        RasterImage { width: w, height: h, rgba: out }
    }
}

/// Content id of an image: BLAKE3 of the size and pixels, as lowercase hex.
pub fn image_id(img: &RasterImage) -> String {
    let mut h = blake3::Hasher::new();
    h.update(&img.width.to_le_bytes());
    h.update(&img.height.to_le_bytes());
    h.update(&img.rgba);
    h.finalize().to_hex().to_string()
}

/// A raster image with its full mip pyramid, cut into 256 px tiles. Tracks which tiles changed
/// since they were last persisted.
#[derive(Clone)]
pub struct TiledImage {
    levels: Vec<RasterImage>,
    dirty: BTreeSet<TileKey>,
}

/// Tile columns and rows of a level of the given pixel size.
fn grid(w: u32, h: u32) -> (u32, u32) {
    (w.div_ceil(TILE_SIZE), h.div_ceil(TILE_SIZE))
}

impl TiledImage {
    /// Builds every mip level. All tiles start out dirty.
    pub fn new(base: RasterImage) -> Self {
        let n = level_count(base.width, base.height);
        let mut levels = Vec::with_capacity(n as usize);
        levels.push(base);
        for _ in 1..n {
            let next = levels.last().map(RasterImage::downsample);
            levels.extend(next);
        }
        let mut t = Self { levels, dirty: BTreeSet::new() };
        t.dirty = t.tile_keys().into_iter().collect();
        t
    }

    pub fn width(&self) -> u32 {
        self.levels[0].width
    }

    pub fn height(&self) -> u32 {
        self.levels[0].height
    }

    pub fn level_count(&self) -> u32 {
        self.levels.len() as u32
    }

    pub fn level(&self, level: u32) -> Option<&RasterImage> {
        self.levels.get(level as usize)
    }

    /// Content id of the level-0 pixels.
    pub fn id(&self) -> String {
        image_id(&self.levels[0])
    }

    /// Every tile of every level, level by level, row-major.
    pub fn tile_keys(&self) -> Vec<TileKey> {
        let mut out = Vec::new();
        for (l, img) in self.levels.iter().enumerate() {
            let (cols, rows) = grid(img.width, img.height);
            for y in 0..rows {
                for x in 0..cols {
                    out.push(TileKey { level: l as u32, x, y });
                }
            }
        }
        out
    }

    /// Pixel rectangle `(x, y, w, h)` of a tile within its level, clipped to the level.
    pub fn tile_rect(&self, key: TileKey) -> Option<(u32, u32, u32, u32)> {
        let img = self.levels.get(key.level as usize)?;
        let (x, y) = (key.x.checked_mul(TILE_SIZE)?, key.y.checked_mul(TILE_SIZE)?);
        (x < img.width && y < img.height).then(|| (x, y, TILE_SIZE.min(img.width - x), TILE_SIZE.min(img.height - y)))
    }

    /// The pixels of one tile (edge tiles are smaller than 256 px).
    pub fn tile(&self, key: TileKey) -> Option<RasterImage> {
        let (x, y, w, h) = self.tile_rect(key)?;
        self.levels[key.level as usize].crop(x, y, w, h).ok()
    }

    /// Tiles at `level` that intersect the pixel rectangle `(x, y, w, h)` of that level.
    fn tiles_in(&self, level: usize, x: u32, y: u32, w: u32, h: u32) -> Vec<TileKey> {
        let mut out = Vec::new();
        for ty in y / TILE_SIZE..=(y + h - 1) / TILE_SIZE {
            for tx in x / TILE_SIZE..=(x + w - 1) / TILE_SIZE {
                out.push(TileKey { level: level as u32, x: tx, y: ty });
            }
        }
        out
    }

    /// Replaces the region at `(x, y)` with `patch`, refreshes the affected mip levels and marks
    /// the tiles whose pixels actually changed as dirty. Returns those tiles.
    pub fn edit(&mut self, x: u32, y: u32, patch: &RasterImage) -> Result<Vec<TileKey>, RasterError> {
        if !self.levels[0].in_bounds(x, y, patch.width, patch.height) {
            return Err(RasterError::OutOfBounds);
        }
        // Region touched at each level, as (x0, y0, x1, y1) with exclusive ends.
        let mut rect = (x, y, x + patch.width, y + patch.height);
        let mut touched = Vec::new();
        for l in 0..self.levels.len() {
            let (x0, y0, x1, y1) = rect;
            let before: Vec<(TileKey, Option<RasterImage>)> =
                self.tiles_in(l, x0, y0, x1 - x0, y1 - y0).into_iter().map(|k| (k, self.tile(k))).collect();
            if l == 0 {
                self.levels[0].blit(x, y, patch)?;
            } else {
                for py in y0..y1 {
                    for px in x0..x1 {
                        let p = self.levels[l - 1].mip_pixel(px, py);
                        let i = self.levels[l].idx(px, py);
                        self.levels[l].rgba[i..i + 4].copy_from_slice(&p);
                    }
                }
            }
            for (k, old) in before {
                if self.tile(k) != old {
                    self.dirty.insert(k);
                    touched.push(k);
                }
            }
            if let Some(next) = self.levels.get(l + 1) {
                rect = (x0 / 2, y0 / 2, x1.div_ceil(2).min(next.width), y1.div_ceil(2).min(next.height));
            }
        }
        Ok(touched)
    }

    /// Tiles changed since the last persist.
    pub fn dirty(&self) -> impl Iterator<Item = TileKey> + '_ {
        self.dirty.iter().copied()
    }

    /// Writes only the dirty tiles and clears the dirty set. Returns how many were written.
    /// `image` is the id the tiles are filed under (see [`TiledImage::id`]).
    pub fn persist(&mut self, store: &dyn TileStore, image: &str) -> Result<usize, RasterError> {
        let keys: Vec<TileKey> = self.dirty.iter().copied().collect();
        for k in &keys {
            if let Some(t) = self.tile(*k) {
                store.put_tile(image, *k, t.rgba())?;
            }
            self.dirty.remove(k);
        }
        Ok(keys.len())
    }

    /// Reads a whole image back from the store.
    pub fn load(store: &dyn TileStore, image: &str, width: u32, height: u32) -> Result<Self, RasterError> {
        let n = level_count(width, height);
        let (mut w, mut h) = (width, height);
        let mut levels = Vec::with_capacity(n as usize);
        for level in 0..n {
            let mut img = RasterImage::transparent(w, h)?;
            let (cols, rows) = grid(w, h);
            for y in 0..rows {
                for x in 0..cols {
                    let key = TileKey { level, x, y };
                    let (tw, th) = (TILE_SIZE.min(w - x * TILE_SIZE), TILE_SIZE.min(h - y * TILE_SIZE));
                    let bytes = store.get_tile(image, key)?.ok_or(RasterError::MissingTile(key))?;
                    let tile = RasterImage::from_rgba(tw, th, bytes)?;
                    img.blit(x * TILE_SIZE, y * TILE_SIZE, &tile)?;
                }
            }
            levels.push(img);
            (w, h) = (w.div_ceil(2), h.div_ceil(2));
        }
        Ok(Self { levels, dirty: BTreeSet::new() })
    }

    /// Reads one tile from the store without loading the image. `width`/`height` are the
    /// level-0 size from the layer's tile metadata.
    pub fn load_tile(store: &dyn TileStore, image: &str, width: u32, height: u32, key: TileKey) -> Result<Option<RasterImage>, RasterError> {
        let (mut w, mut h) = (width, height);
        for _ in 0..key.level {
            (w, h) = (w.div_ceil(2), h.div_ceil(2));
        }
        let (Some(x), Some(y)) = (key.x.checked_mul(TILE_SIZE), key.y.checked_mul(TILE_SIZE)) else { return Ok(None) };
        if key.level >= level_count(width, height) || x >= w || y >= h {
            return Ok(None);
        }
        let Some(bytes) = store.get_tile(image, key)? else { return Ok(None) };
        Ok(Some(RasterImage::from_rgba(TILE_SIZE.min(w - x), TILE_SIZE.min(h - y), bytes)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemTileStore;

    fn gradient(w: u32, h: u32) -> RasterImage {
        let px = (0..w * h).flat_map(|i| [(i % 256) as u8, ((i / w) % 256) as u8, (i % 7) as u8, 255]).collect();
        RasterImage::from_rgba(w, h, px).unwrap()
    }

    #[test]
    fn mip_levels_halve_until_one_tile() {
        let t = TiledImage::new(gradient(600, 300));
        assert_eq!(t.level_count(), 3);
        assert_eq!((t.level(1).unwrap().width(), t.level(1).unwrap().height()), (300, 150));
        assert_eq!((t.level(2).unwrap().width(), t.level(2).unwrap().height()), (150, 75));
        // 600x300 -> 3x2 tiles, then 2x1, then 1x1.
        assert_eq!(t.tile_keys().len(), 6 + 2 + 1);
        assert_eq!(t.tile(TileKey { level: 0, x: 2, y: 1 }).unwrap().width(), 88);
        assert!(t.tile(TileKey { level: 0, x: 3, y: 0 }).is_none());
    }

    #[test]
    fn downsample_weights_by_alpha() {
        let px = vec![255, 0, 0, 255, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let d = RasterImage::from_rgba(2, 2, px).unwrap().downsample();
        assert_eq!(d.pixel(0, 0), [255, 0, 0, 64]);
    }

    #[test]
    fn persist_load_round_trip_and_identical_tiles_share_a_blob() {
        let flat = RasterImage::from_rgba(512, 512, [9u8, 8, 7, 255].repeat(512 * 512)).unwrap();
        let mut t = TiledImage::new(flat);
        let store = MemTileStore::new();
        let id = t.id();
        let n = t.persist(&store, &id).unwrap();
        assert_eq!(n, t.tile_keys().len());
        // 4 identical level-0 tiles share one blob; level 1 is one different tile of the same
        // colour but 256x256 as well, so it dedups too.
        assert_eq!(store.blob_count(), 1);
        let back = TiledImage::load(&store, &id, 512, 512).unwrap();
        assert_eq!(back.level(0), t.level(0));
        assert_eq!(back.level(1), t.level(1));
    }

    #[test]
    fn edit_writes_only_changed_tiles() {
        let mut t = TiledImage::new(gradient(600, 600));
        let store = MemTileStore::new();
        let id = t.id();
        t.persist(&store, &id).unwrap();
        assert_eq!(t.dirty().count(), 0);
        let writes = store.write_count();
        let patch = RasterImage::from_rgba(2, 2, [1u8, 2, 3, 255].repeat(4)).unwrap();
        let changed = t.edit(300, 10, &patch).unwrap();
        // One level-0 tile (1,0) and its ancestors at levels 1 and 2.
        assert_eq!(changed[0], TileKey { level: 0, x: 1, y: 0 });
        assert!(changed.len() <= 3);
        let n = t.persist(&store, &id).unwrap();
        assert_eq!(n, changed.len());
        assert_eq!(store.write_count(), writes + n);
        let back = TiledImage::load(&store, &id, 600, 600).unwrap();
        assert_eq!(back.level(0), t.level(0));
        assert_eq!(back.level(2), t.level(2));
        // Editing with identical pixels changes nothing.
        let same = t.level(0).unwrap().crop(300, 10, 2, 2).unwrap();
        assert!(t.edit(300, 10, &same).unwrap().is_empty());
        assert!(t.edit(599, 599, &patch).is_err());
    }

    #[test]
    fn bad_sizes_are_rejected() {
        assert!(RasterImage::from_rgba(2, 2, vec![0; 15]).is_err());
        assert!(RasterImage::from_rgba(0, 2, vec![]).is_err());
        let store = MemTileStore::new();
        assert!(matches!(TiledImage::load(&store, "x", 4, 4), Err(RasterError::MissingTile(_))));
    }
}
