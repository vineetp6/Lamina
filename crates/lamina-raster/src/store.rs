//! Tile storage seam (Requirements 9.1, 23.4). `lamina-raster` stays headless, so it only
//! knows this trait. `lamina-format` implements it over the blob store, where each tile is a
//! content-addressed blob: identical tiles share one blob and an edit writes only the tiles
//! that changed.

use crate::pyramid::TileKey;
use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

/// A storage failure, as text. Adapters convert their own error into this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError(pub String);

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tile store error: {}", self.0)
    }
}

impl std::error::Error for StoreError {}

/// Persists the RGBA8 pixels of tiles, addressed by image id and tile key.
pub trait TileStore {
    /// Stores one tile. Returns the content hash of the stored tile bytes.
    fn put_tile(&self, image: &str, key: TileKey, rgba: &[u8]) -> Result<String, StoreError>;
    /// Reads one tile, or `None` when it was never stored.
    fn get_tile(&self, image: &str, key: TileKey) -> Result<Option<Vec<u8>>, StoreError>;
}

/// In-memory [`TileStore`] with content-addressed deduplication. Used by tests and as a
/// reference for the semantics adapters must keep.
#[derive(Default)]
pub struct MemTileStore {
    inner: Mutex<MemInner>,
}

#[derive(Default)]
struct MemInner {
    blobs: HashMap<String, Vec<u8>>,
    index: HashMap<(String, TileKey), String>,
    writes: usize,
}

impl MemTileStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of distinct tile blobs.
    pub fn blob_count(&self) -> usize {
        self.inner.lock().map_or(0, |i| i.blobs.len())
    }

    /// Number of `put_tile` calls so far.
    pub fn write_count(&self) -> usize {
        self.inner.lock().map_or(0, |i| i.writes)
    }
}

impl TileStore for MemTileStore {
    fn put_tile(&self, image: &str, key: TileKey, rgba: &[u8]) -> Result<String, StoreError> {
        let hash = blake3::hash(rgba).to_hex().to_string();
        let mut i = self.inner.lock().map_err(|_| StoreError("store lock poisoned".into()))?;
        i.writes += 1;
        i.blobs.entry(hash.clone()).or_insert_with(|| rgba.to_vec());
        i.index.insert((image.to_string(), key), hash.clone());
        Ok(hash)
    }

    fn get_tile(&self, image: &str, key: TileKey) -> Result<Option<Vec<u8>>, StoreError> {
        let i = self.inner.lock().map_err(|_| StoreError("store lock poisoned".into()))?;
        Ok(i.index.get(&(image.to_string(), key)).and_then(|h| i.blobs.get(h)).cloned())
    }
}
