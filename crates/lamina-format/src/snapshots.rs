//! Named snapshots and branches (Req 8.4, 8.5).
//!
//! A snapshot stores the scene graph and the document entities as content-addressed blobs: one
//! blob per node and one for the entity rows. The `snapshots` row keeps the name, timestamp,
//! parent snapshot, root id and a small index of `(node id, blob hash)` pairs. Nodes that did
//! not change between two snapshots share their blobs, so a snapshot costs only what changed.
//!
//! Restoring reads a snapshot into a new in-memory [`Restored`] branch. It never writes to the
//! file, so the current state is untouched.

use std::path::Path;

use lamina_doc::{DocMeta, Document, History};
use lamina_scene::{BlobRef, Node, NodeId, SceneGraph};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use crate::blobs::{self, Blob};
use crate::schema_v2::{self, EntityRow};
use crate::{check_node, corrupt, encode, from_i64, open_extended, to_i64, Extras, FormatError, Result};
use crate::{APPLICATION_ID, FORMAT_VERSION};

const CODEC_NODE: &str = "node";
const CODEC_ENTITIES: &str = "entities";

/// `(next node id, next entity id, entity blob hash, (node id, node blob hash) pairs)`.
type State = (u64, u64, String, Vec<(u64, String)>);

/// Metadata of a stored snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotInfo {
    pub id: i64,
    pub name: String,
    /// Seconds since the Unix epoch. The only non-deterministic field of a file (Req 8.6).
    pub created_at: i64,
    /// The snapshot this one was taken after, if any.
    pub parent: Option<i64>,
}

/// A branch created by restoring a snapshot. It is a separate in-memory document; the file's
/// current state is unchanged until the caller saves the branch somewhere.
pub struct Restored {
    pub doc: Document,
    pub extras: Extras,
    pub from: SnapshotInfo,
}

type SnapshotRow = (i64, String, i64, Option<i64>, i64, Vec<u8>);

/// Snapshot rows and the blobs they reference, carried across a full rewrite of a file.
#[derive(Default)]
pub(crate) struct Carry {
    rows: Vec<SnapshotRow>,
    blobs: Vec<Blob>,
}

fn decode_state(bytes: &[u8]) -> Result<State> {
    rmp_serde::from_slice(bytes).map_err(|e| corrupt(format!("snapshot index: {e}")))
}

fn load_rows(conn: &Connection) -> Result<Vec<SnapshotRow>> {
    let mut stmt =
        conn.prepare("SELECT id, name, created_at, parent, root_ref, nodes_ref FROM snapshots ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Reads the snapshots of the file at `path`, if it is a readable v2 file. Best effort: an
/// absent, older or unreadable file yields no snapshots.
pub(crate) fn read_carry(path: &Path) -> Carry {
    let Ok(conn) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return Carry::default();
    };
    let Ok(rows) = load_rows(&conn) else {
        return Carry::default();
    };
    let mut hashes: Vec<String> = Vec::new();
    for row in &rows {
        if let Ok((_, _, entities, nodes)) = decode_state(&row.5) {
            hashes.push(entities);
            hashes.extend(nodes.into_iter().map(|n| n.1));
        }
    }
    hashes.sort();
    hashes.dedup();
    let blobs = hashes
        .into_iter()
        .filter_map(|h| blobs::get_blob(&conn, &BlobRef(h)).ok().flatten())
        .collect();
    Carry { rows, blobs }
}

/// Writes carried snapshot blobs (hash order) and rows into a freshly built file.
pub(crate) fn write_carry(conn: &Connection, carry: &Carry) -> Result<()> {
    let mut sorted: Vec<&Blob> = carry.blobs.iter().collect();
    sorted.sort_by_key(|b| b.hash().0);
    for b in sorted {
        blobs::put_blob(conn, &b.codec, &b.data)?;
    }
    for (id, name, created_at, parent, root, state) in &carry.rows {
        conn.execute(
            "INSERT INTO snapshots (id, name, created_at, parent, root_ref, nodes_ref) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, name, created_at, parent, root, state],
        )?;
    }
    Ok(())
}

fn open_v2_rw(path: &Path) -> Result<Connection> {
    if !path.exists() {
        return Err(FormatError::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "the file does not exist")));
    }
    let conn = Connection::open(path)?;
    let app_id: i32 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if app_id != APPLICATION_ID {
        return Err(corrupt("not a Lamina file"));
    }
    if version > FORMAT_VERSION {
        return Err(FormatError::UnsupportedVersion { found: version, supported: FORMAT_VERSION });
    }
    if version < FORMAT_VERSION {
        return Err(corrupt("save the document once to upgrade the file before using snapshots"));
    }
    Ok(conn)
}

/// Stores the state of `doc` and `extras.entities` in the file at `path` under `name`, in one
/// transaction. Only the snapshot row and blobs that are not yet present are written.
pub fn create_snapshot(
    path: &Path,
    doc: &Document,
    extras: &Extras,
    name: &str,
    created_at: i64,
    parent: Option<i64>,
) -> Result<SnapshotInfo> {
    let mut conn = open_v2_rw(path)?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    let tx = conn.transaction()?;
    if let Some(p) = parent {
        let known: Option<i64> = tx.query_row("SELECT id FROM snapshots WHERE id = ?1", [p], |r| r.get(0)).optional()?;
        if known.is_none() {
            return Err(corrupt(format!("parent snapshot {p} does not exist")));
        }
    }
    let mut nodes = Vec::new();
    for (id, _, _, data) in crate::node_rows(&doc.graph)? {
        let hash = blobs::put_blob(&tx, CODEC_NODE, &data)?;
        nodes.push((from_i64(id), hash.0));
    }
    let entities = blobs::put_blob(&tx, CODEC_ENTITIES, &encode(&schema_v2::entity_rows(&extras.entities)?)?)?;
    let state: State = (doc.graph.next_id(), extras.entities.next_entity_id, entities.0, nodes);
    tx.execute(
        "INSERT INTO snapshots (name, created_at, parent, root_ref, nodes_ref) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![name, created_at, parent, to_i64(doc.graph.root().0), encode(&state)?],
    )?;
    let id = tx.last_insert_rowid();
    tx.commit()?;
    conn.close().map_err(|(_, e)| FormatError::from(e))?;
    Ok(SnapshotInfo { id, name: name.to_string(), created_at, parent })
}

/// Lists the snapshots of the file at `path`, oldest first.
pub fn list_snapshots(path: &Path) -> Result<Vec<SnapshotInfo>> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(load_rows(&conn)?
        .into_iter()
        .map(|(id, name, created_at, parent, _, _)| SnapshotInfo { id, name, created_at, parent })
        .collect())
}

/// Loads snapshot `id` as a new branch. The file is only read, so its current state is kept.
/// The branch has an empty undo history and the file's current blobs, asset references and tiles.
pub fn restore_snapshot(path: &Path, id: i64) -> Result<Restored> {
    let (current, extras) = open_extended(path)?;
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let row = load_rows(&conn)?
        .into_iter()
        .find(|r| r.0 == id)
        .ok_or_else(|| corrupt(format!("snapshot {id} does not exist")))?;
    let (snap_id, name, created_at, parent, root, state) = row;
    let (next_id, next_entity_id, entities_hash, node_refs) = decode_state(&state)?;

    let fetch = |hash: &str, what: &str| -> Result<Vec<u8>> {
        blobs::get_blob(&conn, &BlobRef(hash.to_string()))?
            .map(|b| b.data)
            .ok_or_else(|| corrupt(format!("snapshot {snap_id} is missing its {what} blob")))
    };
    let mut nodes = Vec::with_capacity(node_refs.len());
    for (nid, hash) in &node_refs {
        let node: Node = rmp_serde::from_slice(&fetch(hash, "node")?)
            .map_err(|e| corrupt(format!("snapshot node {nid}: {e}")))?;
        if node.id.0 != *nid {
            return Err(corrupt(format!("snapshot node {nid} has a mismatched id")));
        }
        check_node(&node)?;
        nodes.push(node);
    }
    let graph = SceneGraph::from_parts(nodes, NodeId(from_i64(root)), next_id).map_err(corrupt)?;
    let rows: Vec<EntityRow> = rmp_serde::from_slice(&fetch(&entities_hash, "entities")?)
        .map_err(|e| corrupt(format!("snapshot entities: {e}")))?;
    let entities = schema_v2::entities_from_rows(&rows, next_entity_id)?;

    let doc = Document {
        graph,
        history: History::from_parts(Vec::new(), Vec::new()),
        meta: DocMeta { name: current.meta.name.clone() },
    };
    let extras = Extras { entities, ..extras };
    Ok(Restored { doc, extras, from: SnapshotInfo { id: snap_id, name, created_at, parent } })
}
