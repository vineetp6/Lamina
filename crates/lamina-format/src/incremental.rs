//! Incremental save and compaction (Req 8.3, 8.6).
//!
//! Every `nodes` and `entities` row carries a revision counter. A new row starts at 1 and a
//! changed row goes to its previous revision plus one. [`save_incremental`] compares the new
//! content with the rows already in the file, writes only the rows that differ, adds blobs that
//! are not stored yet and deletes rows that no longer exist, all in one SQLite transaction.
//! [`compact`] rewrites the whole file deterministically: revisions return to 0, free pages are
//! dropped, and the bytes depend only on the content.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use lamina_doc::Document;
use rusqlite::{params, Connection, OpenFlags};

use crate::blobs::{self, AssetRef, Blob, TileEntry};
use crate::schema_v2;
use crate::{history_rows, meta_rows, node_rows, open_extended, save_extended, Extras, FormatError, Result};
use crate::{APPLICATION_ID, FORMAT_VERSION};

/// What a save wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveStats {
    pub nodes_written: usize,
    pub nodes_deleted: usize,
    pub entities_written: usize,
    pub entities_deleted: usize,
    pub blobs_added: usize,
    /// `true` when the file did not exist or was in an older format, so everything was written.
    pub full: bool,
}

/// `true` when `path` is a Lamina file in the current format that can be updated in place.
fn updatable(path: &Path) -> bool {
    let Ok(conn) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return false;
    };
    let app: rusqlite::Result<i32> = conn.query_row("PRAGMA application_id", [], |r| r.get(0));
    let ver: rusqlite::Result<u32> = conn.query_row("PRAGMA user_version", [], |r| r.get(0));
    matches!((app, ver), (Ok(a), Ok(v)) if a == APPLICATION_ID && v == FORMAT_VERSION)
}

/// Saves `doc` and `extras` into `path`, writing only what changed since the last save.
///
/// Falls back to a full [`save_extended`] when the file is missing or not in the current
/// format. Opening the result yields the same document as opening a full save of the same
/// input. Snapshots in the file are kept.
pub fn save_incremental(doc: &Document, extras: &Extras, path: &Path) -> Result<SaveStats> {
    if !updatable(path) {
        save_extended(doc, extras, path)?;
        let nodes = doc.graph.iter().count();
        return Ok(SaveStats { nodes_written: nodes, full: true, ..SaveStats::default() });
    }
    let mut conn = Connection::open(path)?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    let tx = conn.transaction()?;
    let mut stats = SaveStats::default();

    // Nodes.
    {
        type Old = (Option<i64>, i64, i64, Vec<u8>);
        let mut old: HashMap<i64, Old> = HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT id, parent, sort, rev, data FROM nodes")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))))?;
            for row in rows {
                let (id, v) = row?;
                old.insert(id, v);
            }
        }
        let mut ins = tx.prepare("INSERT INTO nodes (id, parent, sort, rev, data) VALUES (?1, ?2, ?3, ?4, ?5)")?;
        let mut upd = tx.prepare("UPDATE nodes SET parent = ?2, sort = ?3, rev = ?4, data = ?5 WHERE id = ?1")?;
        for (id, parent, sort, data) in node_rows(&doc.graph)? {
            match old.remove(&id) {
                None => {
                    ins.execute(params![id, parent, sort, 1_i64, data])?;
                    stats.nodes_written += 1;
                }
                Some((p, s, rev, d)) => {
                    if p != parent || s != sort || d != data {
                        upd.execute(params![id, parent, sort, rev + 1, data])?;
                        stats.nodes_written += 1;
                    }
                }
            }
        }
        let mut del = tx.prepare("DELETE FROM nodes WHERE id = ?1")?;
        for id in old.keys() {
            del.execute([id])?;
            stats.nodes_deleted += 1;
        }
    }

    // Entities.
    {
        let mut old: HashMap<(String, i64), (i64, i64, Vec<u8>)> = HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT kind, id, ord, rev, body FROM entities")?;
            let rows = stmt.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?, r.get(4)?))))?;
            for row in rows {
                let (k, v) = row?;
                old.insert(k, v);
            }
        }
        let mut upsert =
            tx.prepare("INSERT OR REPLACE INTO entities (kind, id, ord, rev, body) VALUES (?1, ?2, ?3, ?4, ?5)")?;
        for (kind, id, ord, body) in schema_v2::entity_rows(&extras.entities)? {
            let rev = match old.remove(&(kind.clone(), id)) {
                None => 1,
                Some((o, rev, b)) if o != ord || b != body => rev + 1,
                Some(_) => continue,
            };
            upsert.execute(params![kind, id, ord, rev, body])?;
            stats.entities_written += 1;
        }
        let mut del = tx.prepare("DELETE FROM entities WHERE kind = ?1 AND id = ?2")?;
        for (kind, id) in old.keys() {
            del.execute(params![kind, id])?;
            stats.entities_deleted += 1;
        }
    }

    // History.
    {
        let mut old: HashMap<i64, Vec<u8>> = HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT seq, data FROM history")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for row in rows {
                let (seq, data) = row?;
                old.insert(seq, data);
            }
        }
        let new = history_rows(doc)?;
        let mut upsert = tx.prepare("INSERT OR REPLACE INTO history (seq, data) VALUES (?1, ?2)")?;
        for (seq, data) in new.iter().enumerate() {
            let seq = seq as i64;
            if old.get(&seq) != Some(data) {
                upsert.execute(params![seq, data])?;
            }
        }
        tx.execute("DELETE FROM history WHERE seq >= ?1", [new.len() as i64])?;
    }

    // Meta.
    {
        let mut old: HashMap<String, String> = HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT key, value FROM meta")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for row in rows {
                let (k, v) = row?;
                old.insert(k, v);
            }
        }
        let mut upsert = tx.prepare("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)")?;
        for (k, v) in meta_rows(doc, extras) {
            if old.get(k) != Some(&v) {
                upsert.execute(params![k, v])?;
            }
        }
    }

    // Blobs: add the missing ones. Removal is left to compaction, because snapshots may still
    // refer to blobs the live document no longer uses.
    {
        let mut sorted: Vec<(String, &Blob)> = extras.blobs.iter().map(|b| (b.hash().0, b)).collect();
        sorted.sort_by(|a, b| (&a.0, &a.1.codec).cmp(&(&b.0, &b.1.codec)));
        sorted.dedup_by(|a, b| a.0 == b.0);
        let mut ins = tx.prepare("INSERT OR IGNORE INTO blobs (hash, size, codec, data) VALUES (?1, ?2, ?3, ?4)")?;
        for (hash, b) in sorted {
            stats.blobs_added += ins.execute(params![hash, b.data.len() as i64, b.codec, b.data])?;
        }
    }

    sync_asset_refs(&tx, &extras.asset_refs)?;
    sync_tiles(&tx, &extras.tiles)?;

    tx.commit()?;
    conn.close().map_err(|(_, e)| FormatError::from(e))?;
    Ok(stats)
}

fn sync_asset_refs(conn: &Connection, wanted: &[AssetRef]) -> Result<()> {
    let old = blobs::list_asset_refs(conn)?;
    let keep: HashSet<(&str, &str)> = wanted.iter().map(|r| (r.owner.as_str(), r.blob.0.as_str())).collect();
    for r in &old {
        if !keep.contains(&(r.owner.as_str(), r.blob.0.as_str())) {
            conn.execute("DELETE FROM asset_refs WHERE owner = ?1 AND blob_hash = ?2", params![r.owner, r.blob.0])?;
        }
    }
    for r in wanted {
        if !old.contains(r) {
            blobs::put_asset_ref(conn, r)?;
        }
    }
    Ok(())
}

fn sync_tiles(conn: &Connection, wanted: &[TileEntry]) -> Result<()> {
    let old = blobs::list_tiles(conn)?;
    let keep: HashSet<(&str, u32, u32, u32)> = wanted.iter().map(|t| (t.image.0.as_str(), t.level, t.x, t.y)).collect();
    for t in &old {
        if !keep.contains(&(t.image.0.as_str(), t.level, t.x, t.y)) {
            conn.execute(
                "DELETE FROM tiles WHERE blob_hash = ?1 AND level = ?2 AND x = ?3 AND y = ?4",
                params![t.image.0, t.level, t.x, t.y],
            )?;
        }
    }
    for t in wanted {
        if !old.contains(t) {
            conn.execute(
                "INSERT OR REPLACE INTO tiles (blob_hash, level, x, y, tile_hash) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![t.image.0, t.level, t.x, t.y, t.tile.0],
            )?;
        }
    }
    Ok(())
}

/// Rewrites the file at `path` from scratch. Revisions reset to 0 and unused pages are
/// dropped. Snapshots and every stored blob are kept. Compacting the same content twice
/// produces identical bytes.
pub fn compact(path: &Path) -> Result<()> {
    let (doc, extras) = open_extended(path)?;
    save_extended(&doc, &extras, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{create_snapshot, list_snapshots, open, restore_snapshot, save};
    use lamina_doc::{InsertNode, SetVisibility};
    use lamina_scene::kurbo::Size;
    use lamina_scene::Node;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_file(tag: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("lamina-incr-{}-{tag}-{n}.lamina", std::process::id()))
    }

    fn cleanup(p: &Path) {
        let _ = fs::remove_file(p);
    }

    fn doc_with(n: usize) -> Document {
        let mut d = Document::new();
        d.meta.name = "Incr".into();
        let root = d.graph.root();
        for i in 0..n {
            d.execute(Box::new(InsertNode::new(root, i, Node::artboard(format!("A{i}"), Size::new(10.0, 10.0)))))
                .unwrap();
        }
        d
    }

    fn revs(path: &Path) -> Vec<(i64, i64)> {
        let c = Connection::open(path).unwrap();
        let mut s = c.prepare("SELECT id, rev FROM nodes ORDER BY id").unwrap();
        let v = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        v
    }

    #[test]
    fn incremental_save_writes_only_changed_rows_and_matches_full_save() {
        let (inc, full) = (temp_file("inc"), temp_file("full"));
        let mut d = doc_with(5);
        let x = Extras::default();
        assert!(save_incremental(&d, &x, &inc).unwrap().full);

        let victim = d.graph.get(d.graph.root()).unwrap().children[2];
        d.execute(Box::new(SetVisibility::new(victim, false))).unwrap();
        let s = save_incremental(&d, &x, &inc).unwrap();
        assert_eq!((s.nodes_written, s.nodes_deleted, s.full), (1, 0, false));
        assert_eq!(revs(&inc).iter().filter(|r| r.1 == 1).count(), 1);

        // Nothing changed: nothing written.
        let s = save_incremental(&d, &x, &inc).unwrap();
        assert_eq!((s.nodes_written, s.entities_written, s.blobs_added), (0, 0, 0));

        // Deleting and adding rows works, and history shrinks when the document is undone.
        d.undo().unwrap();
        d.execute(Box::new(InsertNode::new(d.graph.root(), 0, Node::artboard("New", Size::new(1.0, 1.0))))).unwrap();
        save_incremental(&d, &x, &inc).unwrap();

        save_extended(&d, &x, &full).unwrap();
        let (a, b) = (open(&inc).unwrap(), open(&full).unwrap());
        cleanup(&inc);
        cleanup(&full);
        assert_eq!(a.graph, b.graph);
        assert_eq!(a.history.done().len(), b.history.done().len());
        assert_eq!(a.history.undone().len(), b.history.undone().len());
    }

    #[test]
    fn compaction_is_deterministic_and_resets_revisions() {
        let path = temp_file("compact");
        let mut d = doc_with(3);
        let x = Extras::default();
        save_incremental(&d, &x, &path).unwrap();
        let first = d.graph.get(d.graph.root()).unwrap().children[0];
        d.execute(Box::new(SetVisibility::new(first, false))).unwrap();
        save_incremental(&d, &x, &path).unwrap();
        assert!(revs(&path).iter().any(|r| r.1 > 0));

        compact(&path).unwrap();
        let once = fs::read(&path).unwrap();
        assert!(revs(&path).iter().all(|r| r.1 == 0));
        compact(&path).unwrap();
        let twice = fs::read(&path).unwrap();

        let reference = temp_file("compact-ref");
        save(&d, &reference).unwrap();
        let expected = fs::read(&reference).unwrap();
        cleanup(&path);
        cleanup(&reference);
        assert_eq!(once, twice);
        assert_eq!(once, expected);
    }

    #[test]
    fn snapshots_restore_as_a_branch_and_leave_the_current_state_alone() {
        let path = temp_file("snap");
        let mut d = doc_with(3);
        let mut x = Extras::default();
        x.entities.next_entity_id = 7;
        save_extended(&d, &x, &path).unwrap();
        let s1 = create_snapshot(&path, &d, &x, "v1", 100, None).unwrap();
        let stored = d.graph.clone();

        let first = d.graph.get(d.graph.root()).unwrap().children[0];
        d.execute(Box::new(SetVisibility::new(first, false))).unwrap();
        save_incremental(&d, &x, &path).unwrap();
        let s2 = create_snapshot(&path, &d, &x, "v2", 200, Some(s1.id)).unwrap();
        assert!(create_snapshot(&path, &d, &x, "bad", 1, Some(99)).is_err());

        // A full save and a compaction keep the snapshots.
        save_extended(&d, &x, &path).unwrap();
        compact(&path).unwrap();
        let list = list_snapshots(&path).unwrap();
        assert_eq!(list, vec![s1.clone(), s2.clone()]);
        assert_eq!(list[1].parent, Some(s1.id));

        let before = fs::read(&path).unwrap();
        let branch = restore_snapshot(&path, s1.id).unwrap();
        let after = fs::read(&path).unwrap();
        let current = open(&path).unwrap();
        cleanup(&path);

        assert_eq!(before, after);
        assert_eq!(branch.doc.graph, stored);
        assert_eq!(branch.extras.entities.next_entity_id, 7);
        assert_eq!(branch.from, s1);
        assert_eq!(current.graph, d.graph);
        assert_ne!(current.graph, stored);
    }
}