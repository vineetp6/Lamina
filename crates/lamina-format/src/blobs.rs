//! Content-addressed blob store, asset references and the tile table (format v2).
//!
//! A blob is keyed by the lowercase hex BLAKE3 digest of its bytes, so adding the same content
//! twice stores one copy (Req 8.1, 8.2). Image tiles are blobs too; the `tiles` table maps
//! `(image blob, level, x, y)` to the blob holding that tile.

use lamina_scene::BlobRef;
use rusqlite::{params, Connection, OptionalExtension};

use crate::{corrupt, Result};

/// Codec label for bytes stored as they are.
pub const CODEC_RAW: &str = "raw";

/// Hex BLAKE3 digest of `data`, as a [`BlobRef`].
pub fn hash_bytes(data: &[u8]) -> BlobRef {
    BlobRef(blake3::hash(data).to_hex().to_string())
}

/// A blob held in memory before it is written to, or after it is read from, a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    pub codec: String,
    pub data: Vec<u8>,
}

impl Blob {
    pub fn new(codec: impl Into<String>, data: Vec<u8>) -> Self {
        Self { codec: codec.into(), data }
    }

    pub fn hash(&self) -> BlobRef {
        hash_bytes(&self.data)
    }
}

/// A link from an owner (a node or entity, written like `node:5`) to a blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetRef {
    pub owner: String,
    pub blob: BlobRef,
    pub link_path: Option<String>,
    /// Last seen modification time of the linked file, in seconds since the Unix epoch.
    pub mtime: Option<i64>,
}

/// One entry of the tile pyramid of an image blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileEntry {
    pub image: BlobRef,
    pub level: u32,
    pub x: u32,
    pub y: u32,
    pub tile: BlobRef,
}

/// Stores `data` unless an equal blob is already present. Returns its reference.
pub fn put_blob(conn: &Connection, codec: &str, data: &[u8]) -> Result<BlobRef> {
    let hash = hash_bytes(data);
    conn.execute(
        "INSERT OR IGNORE INTO blobs (hash, size, codec, data) VALUES (?1, ?2, ?3, ?4)",
        params![hash.0, data.len() as i64, codec, data],
    )?;
    Ok(hash)
}

/// Reads a blob and verifies that its bytes still match the hash.
pub fn get_blob(conn: &Connection, hash: &BlobRef) -> Result<Option<Blob>> {
    let row = conn
        .query_row("SELECT codec, data FROM blobs WHERE hash = ?1", [&hash.0], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .optional()?;
    match row {
        None => Ok(None),
        Some((codec, data)) => {
            if hash_bytes(&data) != *hash {
                return Err(corrupt(format!("blob {} does not match its hash", hash.0)));
            }
            Ok(Some(Blob { codec, data }))
        }
    }
}

/// Number of distinct blobs in the store.
pub fn blob_count(conn: &Connection) -> Result<u64> {
    let n: i64 = conn.query_row("SELECT count(*) FROM blobs", [], |r| r.get(0))?;
    Ok(n as u64)
}

/// Stores one tile of `image` (the tile bytes become a blob) and records its position.
pub fn put_tile(conn: &Connection, image: &BlobRef, level: u32, x: u32, y: u32, codec: &str, tile: &[u8]) -> Result<BlobRef> {
    let tile_hash = put_blob(conn, codec, tile)?;
    conn.execute(
        "INSERT OR REPLACE INTO tiles (blob_hash, level, x, y, tile_hash) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![image.0, level, x, y, tile_hash.0],
    )?;
    Ok(tile_hash)
}

/// Looks up the tile blob at `(level, x, y)` of `image`.
pub fn get_tile(conn: &Connection, image: &BlobRef, level: u32, x: u32, y: u32) -> Result<Option<Blob>> {
    let hash: Option<String> = conn
        .query_row(
            "SELECT tile_hash FROM tiles WHERE blob_hash = ?1 AND level = ?2 AND x = ?3 AND y = ?4",
            params![image.0, level, x, y],
            |r| r.get(0),
        )
        .optional()?;
    match hash {
        Some(h) => get_blob(conn, &BlobRef(h)),
        None => Ok(None),
    }
}

/// Records (or replaces) an asset reference.
pub fn put_asset_ref(conn: &Connection, r: &AssetRef) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO asset_refs (owner, blob_hash, link_path, mtime) VALUES (?1, ?2, ?3, ?4)",
        params![r.owner, r.blob.0, r.link_path, r.mtime],
    )?;
    Ok(())
}

/// All asset references, in primary-key order.
pub fn list_asset_refs(conn: &Connection) -> Result<Vec<AssetRef>> {
    let mut stmt = conn.prepare("SELECT owner, blob_hash, link_path, mtime FROM asset_refs ORDER BY owner, blob_hash")?;
    let rows = stmt.query_map([], |r| {
        Ok(AssetRef { owner: r.get(0)?, blob: BlobRef(r.get(1)?), link_path: r.get(2)?, mtime: r.get(3)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// All tile entries, in primary-key order.
pub fn list_tiles(conn: &Connection) -> Result<Vec<TileEntry>> {
    let mut stmt =
        conn.prepare("SELECT blob_hash, level, x, y, tile_hash FROM tiles ORDER BY blob_hash, level, x, y")?;
    let rows = stmt.query_map([], |r| {
        Ok(TileEntry { image: BlobRef(r.get(0)?), level: r.get(1)?, x: r.get(2)?, y: r.get(3)?, tile: BlobRef(r.get(4)?) })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// All blobs in hash order, each verified against its hash.
pub fn list_blobs(conn: &Connection) -> Result<Vec<Blob>> {
    let mut stmt = conn.prepare("SELECT hash, codec, data FROM blobs ORDER BY hash")?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let hash: String = row.get(0)?;
        let blob = Blob { codec: row.get(1)?, data: row.get(2)? };
        if hash_bytes(&blob.data).0 != hash {
            return Err(corrupt(format!("blob {hash} does not match its hash")));
        }
        out.push(blob);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema_v2;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        schema_v2::create_tables(&c).unwrap();
        c
    }

    #[test]
    fn same_content_is_stored_once() {
        let c = conn();
        let a = put_blob(&c, CODEC_RAW, b"hello").unwrap();
        let b = put_blob(&c, CODEC_RAW, b"hello").unwrap();
        let other = put_blob(&c, CODEC_RAW, b"world").unwrap();
        assert_eq!(a, b);
        assert_ne!(a, other);
        assert_eq!(blob_count(&c).unwrap(), 2);
        assert_eq!(get_blob(&c, &a).unwrap().unwrap().data, b"hello");
        assert_eq!(a.0.len(), 64);
    }

    #[test]
    fn tampered_blob_is_detected() {
        let c = conn();
        let h = put_blob(&c, CODEC_RAW, b"data").unwrap();
        c.execute("UPDATE blobs SET data = x'00'", []).unwrap();
        assert!(get_blob(&c, &h).is_err());
    }

    #[test]
    fn tiles_and_asset_refs_round_trip() {
        let c = conn();
        let img = put_blob(&c, "png", b"image").unwrap();
        let t = put_tile(&c, &img, 1, 2, 3, "raw", b"tile-bytes").unwrap();
        // An identical tile elsewhere shares the blob.
        put_tile(&c, &img, 0, 0, 0, "raw", b"tile-bytes").unwrap();
        assert_eq!(blob_count(&c).unwrap(), 2);
        assert_eq!(get_tile(&c, &img, 1, 2, 3).unwrap().unwrap().data, b"tile-bytes");
        assert!(get_tile(&c, &img, 9, 9, 9).unwrap().is_none());
        assert_eq!(list_tiles(&c).unwrap().len(), 2);
        assert_eq!(list_tiles(&c).unwrap()[1].tile, t);

        let r = AssetRef { owner: "node:5".into(), blob: img, link_path: Some("a.png".into()), mtime: Some(7) };
        put_asset_ref(&c, &r).unwrap();
        assert_eq!(list_asset_refs(&c).unwrap(), vec![r]);
    }
}
