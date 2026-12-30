//! Adapters that let the headless `lamina-raster` engine keep its tiles in the blob store
//! (Req 9.1, 23.4). Each tile is a content-addressed blob, so identical tiles share one blob,
//! and `put_tile` of an edited tile adds one blob without touching the others.

use lamina_raster::{StoreError, TileKey, TileStore};
use lamina_scene::BlobRef;
use rusqlite::{params, Connection};

use crate::blobs::{self, Blob, TileEntry};
use crate::{schema_v2, Result};

/// Codec label of raw RGBA8 tile bytes.
pub const CODEC_RGBA8_TILE: &str = "raster/rgba8";

fn err(e: crate::FormatError) -> StoreError {
    StoreError(e.to_string())
}

/// [`TileStore`] over a borrowed connection to a document file (or any database with the v2
/// tables).
pub struct ConnTileStore<'a>(pub &'a Connection);

impl TileStore for ConnTileStore<'_> {
    fn put_tile(&self, image: &str, key: TileKey, rgba: &[u8]) -> std::result::Result<String, StoreError> {
        blobs::put_tile(self.0, &BlobRef(image.to_string()), key.level, key.x, key.y, CODEC_RGBA8_TILE, rgba)
            .map(|h| h.0)
            .map_err(err)
    }

    fn get_tile(&self, image: &str, key: TileKey) -> std::result::Result<Option<Vec<u8>>, StoreError> {
        blobs::get_tile(self.0, &BlobRef(image.to_string()), key.level, key.x, key.y)
            .map(|b| b.map(|b| b.data))
            .map_err(err)
    }
}

/// An in-memory blob store for a document being edited. It holds the tiles of imported rasters
/// until the document is saved, when they are written as [`crate::Extras`] blobs and tiles.
pub struct MemBlobStore {
    conn: Connection,
}

impl MemBlobStore {
    pub fn new() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        schema_v2::create_tables(&conn)?;
        Ok(Self { conn })
    }

    /// Replaces the contents with the blobs and tile entries read from a file.
    pub fn load(&mut self, blob_list: &[Blob], tiles: &[TileEntry]) -> Result<()> {
        self.conn.execute_batch("DELETE FROM tiles; DELETE FROM blobs;")?;
        for b in blob_list {
            blobs::put_blob(&self.conn, &b.codec, &b.data)?;
        }
        for t in tiles {
            self.conn.execute(
                "INSERT OR REPLACE INTO tiles (blob_hash, level, x, y, tile_hash) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![t.image.0, t.level, t.x, t.y, t.tile.0],
            )?;
        }
        Ok(())
    }

    /// Every blob and tile entry, ready for `Extras`.
    pub fn export(&self) -> Result<(Vec<Blob>, Vec<TileEntry>)> {
        Ok((blobs::list_blobs(&self.conn)?, blobs::list_tiles(&self.conn)?))
    }

    /// Stores a whole blob (such as the original image file) and returns its reference. Tiles of
    /// an image are filed under that reference, which the file format requires to be a blob.
    pub fn put_blob(&self, codec: &str, data: &[u8]) -> Result<BlobRef> {
        blobs::put_blob(&self.conn, codec, data)
    }

    pub fn blob_count(&self) -> Result<u64> {
        blobs::blob_count(&self.conn)
    }

    /// The bytes of a stored blob, or None when it is absent.
    pub fn get_blob_data(&self, hash: &BlobRef) -> Result<Option<Vec<u8>>> {
        Ok(blobs::get_blob(&self.conn, hash)?.map(|b| b.data))
    }
}

impl TileStore for MemBlobStore {
    fn put_tile(&self, image: &str, key: TileKey, rgba: &[u8]) -> std::result::Result<String, StoreError> {
        ConnTileStore(&self.conn).put_tile(image, key, rgba)
    }

    fn get_tile(&self, image: &str, key: TileKey) -> std::result::Result<Option<Vec<u8>>, StoreError> {
        ConnTileStore(&self.conn).get_tile(image, key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_raster::{RasterImage, TiledImage};

    #[test]
    fn tiles_round_trip_through_the_blob_store_and_export() {
        let flat = RasterImage::from_rgba(512, 300, [3u8, 4, 5, 255].repeat(512 * 300)).unwrap();
        let mut t = TiledImage::new(flat);
        let store = MemBlobStore::new().unwrap();
        let id = store.put_blob("image/png", b"original file").unwrap().0;
        t.persist(&store, &id).unwrap();
        // Level 0: 256x256 (x2, shared), 256x44 (x2, shared); level 1: 256x150 and the
        // 1x1-tile top. Identical tiles are one blob each.
        let count = store.blob_count().unwrap();
        assert!(count < t.tile_keys().len() as u64, "{count} blobs for {} tiles", t.tile_keys().len());

        let (blobs, tiles) = store.export().unwrap();
        assert_eq!(tiles.len(), t.tile_keys().len());
        let mut fresh = MemBlobStore::new().unwrap();
        fresh.load(&blobs, &tiles).unwrap();
        let back = TiledImage::load(&fresh, &id, 512, 300).unwrap();
        assert_eq!(back.level(0), t.level(0));
        assert_eq!(back.level(1), t.level(1));
    }
}
