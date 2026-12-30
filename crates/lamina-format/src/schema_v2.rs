//! Format version 2: the extended schema, the persisted document-level entities and the
//! `v1 -> v2` migration step.
//!
//! New tables (design, "Data Models"): `entities`, `blobs`, `asset_refs`, `tiles` and
//! `snapshots`. `nodes` gains a `rev` column used by incremental save. The v1 `assets` table is
//! replaced by the blob store.

use lamina_scene::{
    Annotation, AssetTable, Breakpoints, ColorSettings, CommentThread, DocPrefs, DocumentModel, Flow, GridSettings, Guide, Interaction,
    ProtoVariable, SceneGraph, Style, StyleTable, Swatch, SymbolDef, TokenCollection,
};
use rusqlite::{params, Connection};
use serde::de::DeserializeOwned;

use crate::blobs::{self, AssetRef, Blob, TileEntry};
use crate::{corrupt, encode, Result};

/// Tables introduced by version 2, shared by fresh files and the migration.
const V2_NEW_TABLES: &str = "
CREATE TABLE entities (
    kind TEXT NOT NULL, id INTEGER NOT NULL, ord INTEGER NOT NULL,
    rev INTEGER NOT NULL DEFAULT 0, body BLOB NOT NULL,
    PRIMARY KEY (kind, id)
) WITHOUT ROWID;
CREATE TABLE blobs (
    hash TEXT PRIMARY KEY, size INTEGER NOT NULL, codec TEXT NOT NULL, data BLOB NOT NULL
) WITHOUT ROWID;
CREATE TABLE asset_refs (
    owner TEXT NOT NULL, blob_hash TEXT NOT NULL, link_path TEXT, mtime INTEGER,
    PRIMARY KEY (owner, blob_hash)
) WITHOUT ROWID;
CREATE TABLE tiles (
    blob_hash TEXT NOT NULL, level INTEGER NOT NULL, x INTEGER NOT NULL, y INTEGER NOT NULL,
    tile_hash TEXT NOT NULL,
    PRIMARY KEY (blob_hash, level, x, y)
) WITHOUT ROWID;
CREATE TABLE snapshots (
    id INTEGER PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER NOT NULL,
    parent INTEGER, root_ref INTEGER NOT NULL, nodes_ref BLOB NOT NULL
);";

/// Creates every table of a version 2 file.
pub fn create_tables(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
         CREATE TABLE nodes (id INTEGER PRIMARY KEY, parent INTEGER, sort INTEGER NOT NULL, data BLOB NOT NULL,
                             rev INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE history (seq INTEGER PRIMARY KEY, data BLOB NOT NULL);",
    )?;
    conn.execute_batch(V2_NEW_TABLES)?;
    Ok(())
}

/// Migration step `v1 -> v2`. Runs on a copy of the file inside the caller's transaction.
pub fn migrate_v1_to_v2(conn: &Connection) -> Result<()> {
    conn.execute_batch("ALTER TABLE nodes ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;")?;
    conn.execute_batch(V2_NEW_TABLES)?;
    // v1 assets become blobs keyed by BLAKE3; the old `mime` is kept as the codec.
    let old: Vec<(String, Vec<u8>)> = {
        let mut stmt = conn.prepare("SELECT mime, data FROM assets ORDER BY hash")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (mime, data) in old {
        blobs::put_blob(conn, &mime, &data)?;
    }
    conn.execute_batch("DROP TABLE assets;")?;
    conn.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('next_entity_id', '1')", [])?;
    Ok(())
}

/// The document-level entity tables of a [`DocumentModel`] (everything except the graph).
#[derive(Clone, Debug, PartialEq)]
pub struct Entities {
    pub assets: AssetTable,
    pub swatches: Vec<Swatch>,
    pub symbols: Vec<SymbolDef>,
    pub token_collections: Vec<TokenCollection>,
    pub styles: StyleTable,
    pub interactions: Vec<Interaction>,
    pub flows: Vec<Flow>,
    pub variables: Vec<ProtoVariable>,
    pub comments: Vec<CommentThread>,
    pub annotations: Vec<Annotation>,
    pub guides: Vec<Guide>,
    pub grids: GridSettings,
    pub color: ColorSettings,
    pub prefs: DocPrefs,
    pub breakpoints: Breakpoints,
    pub slices: Vec<lamina_scene::Slice>,
    /// Alpha channels (Req 25). They are not part of the scene model, so `from_model` leaves
    /// them empty and the application fills them in before saving.
    pub alpha_channels: lamina_doc::masks::ChannelTable,
    pub next_entity_id: u64,
}

impl Default for Entities {
    fn default() -> Self {
        Self::from_model(&DocumentModel::new())
    }
}

impl Entities {
    /// Copies the entity tables out of `model`.
    pub fn from_model(m: &DocumentModel) -> Self {
        Self {
            assets: m.assets.clone(),
            swatches: m.swatches.clone(),
            symbols: m.symbols.clone(),
            token_collections: m.token_collections.clone(),
            styles: m.styles.clone(),
            interactions: m.interactions.clone(),
            flows: m.flows.clone(),
            variables: m.variables.clone(),
            comments: m.comments.clone(),
            annotations: m.annotations.clone(),
            guides: m.guides.clone(),
            grids: m.grids.clone(),
            color: m.color.clone(),
            prefs: m.prefs.clone(),
            breakpoints: m.breakpoints.clone(),
            slices: m.slices.clone(),
            alpha_channels: Default::default(),
            next_entity_id: m.next_entity_id(),
        }
    }

    /// Builds a [`DocumentModel`] from these tables and `graph`.
    pub fn into_model(self, graph: SceneGraph) -> DocumentModel {
        let mut m = DocumentModel::new();
        m.graph = graph;
        m.assets = self.assets;
        m.swatches = self.swatches;
        m.symbols = self.symbols;
        m.token_collections = self.token_collections;
        m.styles = self.styles;
        m.interactions = self.interactions;
        m.flows = self.flows;
        m.variables = self.variables;
        m.comments = self.comments;
        m.annotations = self.annotations;
        m.guides = self.guides;
        m.grids = self.grids;
        m.color = self.color;
        m.prefs = self.prefs;
        m.breakpoints = self.breakpoints;
        m.slices = self.slices;
        m.set_next_entity_id(self.next_entity_id);
        m
    }
}

/// Everything a v2 file holds besides the scene graph, history and name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    pub entities: Entities,
    pub blobs: Vec<Blob>,
    pub asset_refs: Vec<AssetRef>,
    pub tiles: Vec<TileEntry>,
}

/// One row of the `entities` table: `(kind, id, ord, body)`.
pub(crate) type EntityRow = (String, i64, i64, Vec<u8>);

/// Encodes every entity of `e` as a table row, in primary-key order.
pub(crate) fn entity_rows(e: &Entities) -> Result<Vec<EntityRow>> {
    let mut rows: Vec<EntityRow> = Vec::new();
    macro_rules! list {
        ($kind:expr, $items:expr) => {
            for (i, v) in $items.iter().enumerate() {
                rows.push(($kind.to_string(), v.id.0 as i64, i as i64, encode(v)?));
            }
        };
    }
    list!("annotation", e.annotations);
    list!("comment", e.comments);
    list!("flow", e.flows);
    list!("slice", e.slices);
    list!("guide", e.guides);
    list!("interaction", e.interactions);
    list!("style", e.styles.styles);
    list!("swatch", e.swatches);
    list!("symbol", e.symbols);
    list!("token_collection", e.token_collections);
    list!("variable", e.variables);
    for (i, a) in e.assets.assets.iter().enumerate() {
        rows.push(("asset".to_string(), i as i64, i as i64, encode(a)?));
    }
    rows.push(("color".to_string(), 0, 0, encode(&e.color)?));
    rows.push(("grids".to_string(), 0, 0, encode(&e.grids)?));
    rows.push(("prefs".to_string(), 0, 0, encode(&e.prefs)?));
    if e.breakpoints != Breakpoints::default() {
        rows.push(("breakpoints".to_string(), 0, 0, encode(&e.breakpoints)?));
    }
    if !e.alpha_channels.channels.is_empty() {
        rows.push(("alpha_channels".to_string(), 0, 0, encode(&e.alpha_channels)?));
    }
    rows.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    Ok(rows)
}

/// Writes the entities, blobs, asset references and tiles. Rows go in primary-key order and
/// blobs in hash order, so the bytes depend only on the content.
pub fn write_extras(conn: &Connection, x: &Extras) -> Result<()> {
    {
        let mut ins = conn.prepare("INSERT INTO entities (kind, id, ord, body) VALUES (?1, ?2, ?3, ?4)")?;
        for (kind, id, ord, body) in entity_rows(&x.entities)? {
            ins.execute(params![kind, id, ord, body])?;
        }
    }
    let mut sorted: Vec<(String, &Blob)> = x.blobs.iter().map(|b| (b.hash().0, b)).collect();
    sorted.sort_by(|a, b| (&a.0, &a.1.codec).cmp(&(&b.0, &b.1.codec)));
    sorted.dedup_by(|a, b| a.0 == b.0);
    for (_, b) in sorted {
        blobs::put_blob(conn, &b.codec, &b.data)?;
    }
    for r in &x.asset_refs {
        blobs::put_asset_ref(conn, r)?;
    }
    for t in &x.tiles {
        conn.execute(
            "INSERT OR REPLACE INTO tiles (blob_hash, level, x, y, tile_hash) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![t.image.0, t.level, t.x, t.y, t.tile.0],
        )?;
    }
    Ok(())
}

fn decode_kind<T: DeserializeOwned>(rows: &[EntityRow], kind: &str) -> Result<Vec<T>> {
    let mut sel: Vec<&EntityRow> = rows.iter().filter(|r| r.0 == kind).collect();
    sel.sort_by_key(|r| (r.2, r.1));
    sel.into_iter()
        .map(|r| rmp_serde::from_slice(&r.3).map_err(|e| corrupt(format!("{kind} {}: {e}", r.1))))
        .collect()
}

fn decode_singleton<T: DeserializeOwned + Default>(rows: &[EntityRow], kind: &str) -> Result<T> {
    Ok(decode_kind::<T>(rows, kind)?.into_iter().next().unwrap_or_default())
}

/// Decodes the entity tables from raw rows.
pub(crate) fn entities_from_rows(rows: &[EntityRow], next_entity_id: u64) -> Result<Entities> {
    Ok(Entities {
        assets: AssetTable { assets: decode_kind(rows, "asset")? },
        swatches: decode_kind(rows, "swatch")?,
        symbols: decode_kind(rows, "symbol")?,
        token_collections: decode_kind(rows, "token_collection")?,
        styles: StyleTable { styles: decode_kind::<Style>(rows, "style")? },
        interactions: decode_kind(rows, "interaction")?,
        flows: decode_kind(rows, "flow")?,
        variables: decode_kind(rows, "variable")?,
        comments: decode_kind(rows, "comment")?,
        annotations: decode_kind(rows, "annotation")?,
        guides: decode_kind(rows, "guide")?,
        grids: decode_singleton(rows, "grids")?,
        color: decode_singleton(rows, "color")?,
        prefs: decode_singleton(rows, "prefs")?,
        breakpoints: decode_singleton(rows, "breakpoints")?,
        slices: decode_kind(rows, "slice")?,
        alpha_channels: decode_singleton(rows, "alpha_channels")?,
        next_entity_id,
    })
}

/// Reads every row of the `entities` table.
pub(crate) fn load_entity_rows(conn: &Connection) -> Result<Vec<EntityRow>> {
    let mut stmt = conn.prepare("SELECT kind, id, ord, body FROM entities ORDER BY kind, id")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Reads the extras of a v2 file. Verifies blob hashes and that every reference resolves.
pub fn read_extras(conn: &Connection, next_entity_id: u64) -> Result<Extras> {
    let entities = entities_from_rows(&load_entity_rows(conn)?, next_entity_id)?;
    let dangling: i64 = conn.query_row(
        "SELECT (SELECT count(*) FROM asset_refs WHERE blob_hash NOT IN (SELECT hash FROM blobs))
              + (SELECT count(*) FROM tiles WHERE blob_hash NOT IN (SELECT hash FROM blobs)
                                              OR tile_hash NOT IN (SELECT hash FROM blobs))",
        [],
        |r| r.get(0),
    )?;
    if dangling != 0 {
        return Err(corrupt("a tile or asset reference points at a missing blob"));
    }
    Ok(Extras {
        entities,
        blobs: blobs::list_blobs(conn)?,
        asset_refs: blobs::list_asset_refs(conn)?,
        tiles: blobs::list_tiles(conn)?,
    })
}

#[cfg(test)]
mod breakpoint_tests {
    use super::*;
    use lamina_scene::Breakpoint;

    #[test]
    fn breakpoints_persist_and_default_when_absent() {
        let mut e = Entities::default();
        assert!(!entity_rows(&e).expect("rows").iter().any(|r| r.0 == "breakpoints"));
        e.breakpoints = Breakpoints { list: vec![Breakpoint { name: "Watch".into(), width: 200.0 }] };
        let rows = entity_rows(&e).expect("rows");
        let back = entities_from_rows(&rows, 1).expect("decode");
        assert_eq!(back.breakpoints, e.breakpoints);
        assert_eq!(entities_from_rows(&[], 1).expect("decode").breakpoints, Breakpoints::default());
    }
}

#[cfg(test)]
mod slice_tests {
    use super::*;
    use lamina_scene::{Slice, SliceFormat, SliceId, SliceOutput, SliceScale, SliceSource};

    #[test]
    fn slices_persist_and_keep_the_id_allocator_ahead() {
        let mut e = Entities::default();
        assert!(!entity_rows(&e).expect("rows").iter().any(|r| r.0 == "slice"));
        e.slices = vec![Slice {
            id: SliceId(41),
            name: "icon".into(),
            source: SliceSource::Rect { x: 1.0, y: 2.0, width: 30.0, height: 40.0 },
            outputs: vec![SliceOutput { scale: SliceScale::Dpi(144.0), format: SliceFormat::Jpg { quality: 80 }, suffix: "@2x".into() }],
        }];
        let rows = entity_rows(&e).expect("rows");
        let back = entities_from_rows(&rows, 1).expect("decode");
        assert_eq!(back.slices, e.slices);
        assert!(back.into_model(lamina_scene::SceneGraph::new()).next_entity_id() > 41);
    }
}
