//! lamina-format: the `.lamina` container (a SQLite database).
//!
//! Schema (design, "lamina-format"): `meta`, `nodes`, `assets` and `history` tables.
//! Saving is deterministic (rows are written in id order, no timestamps, fixed page size) and
//! atomic (temp file in the destination folder, `fsync`, rename). Opening checks the format
//! version and the SQLite integrity before decoding anything.

pub mod migrations;
pub mod recovery;

pub use recovery::{
    discard_recovery, find_recovery, recovery_path, write_recovery, Autosave, AUTOSAVE_INTERVAL,
};

use std::fmt;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use lamina_doc::{deserialize_command, Command, CommandRecord, DocMeta, Document, History};
use lamina_scene::{Node, NodeId, NodeKind, SceneGraph};
use rusqlite::{params, Connection, OpenFlags};

/// Format version written by this build.
pub const FORMAT_VERSION: u32 = 1;
/// SQLite `application_id` of a Lamina file: the bytes `LAMN`.
pub const APPLICATION_ID: i32 = 0x4C41_4D4E;
/// Fixed SQLite page size, so the byte layout does not depend on the platform default.
const PAGE_SIZE: u32 = 4096;

/// Failure to save or open a `.lamina` file.
#[derive(Debug)]
pub enum FormatError {
    /// A filesystem operation failed.
    Io(std::io::Error),
    /// The file is not a valid Lamina document (bad SQLite, failed integrity check,
    /// undecodable or structurally invalid contents).
    Corrupt(String),
    /// The file was written by a newer version of Lamina.
    UnsupportedVersion { found: u32, supported: u32 },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::Io(e) => write!(f, "i/o error: {e}"),
            FormatError::Corrupt(s) => write!(f, "the file is corrupt: {s}"),
            FormatError::UnsupportedVersion { found, supported } => write!(
                f,
                "the file uses format version {found}, but this version of Lamina supports up to {supported}"
            ),
        }
    }
}

impl std::error::Error for FormatError {}

impl From<std::io::Error> for FormatError {
    fn from(e: std::io::Error) -> Self {
        FormatError::Io(e)
    }
}

impl From<rusqlite::Error> for FormatError {
    fn from(e: rusqlite::Error) -> Self {
        FormatError::Corrupt(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, FormatError>;

fn corrupt(s: impl Into<String>) -> FormatError {
    FormatError::Corrupt(s.into())
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".tmp");
    path.with_file_name(name)
}

/// Remove `path` and any SQLite sidecar files that may sit next to it.
fn remove_with_sidecars(path: &Path) {
    let _ = fs::remove_file(path);
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        let _ = fs::remove_file(PathBuf::from(name));
    }
}

/// Saves `doc` to `path`.
///
/// The database is built in `<path>.tmp`, synced, then renamed over `path`. On failure the
/// temp file is removed and an existing file at `path` is left untouched.
pub fn save(doc: &Document, path: &Path) -> Result<()> {
    let tmp = temp_path(path);
    remove_with_sidecars(&tmp);
    let result = write_database(doc, &tmp).and_then(|()| {
        // Flush the finished file to disk before it becomes visible under its final name.
        OpenOptions::new().write(true).open(&tmp)?.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(())
    });
    if result.is_err() {
        remove_with_sidecars(&tmp);
    }
    result
}

fn encode<T: serde::Serialize>(value: &T) -> Result<Vec<u8>> {
    rmp_serde::to_vec(value).map_err(|e| corrupt(format!("cannot encode: {e}")))
}

fn write_database(doc: &Document, tmp: &Path) -> Result<()> {
    let mut conn = Connection::open(tmp)?;
    // Pragmas that fix the physical layout must run before the first table exists.
    conn.pragma_update(None, "page_size", PAGE_SIZE)?;
    conn.pragma_update(None, "journal_mode", "DELETE")?;
    conn.pragma_update(None, "application_id", APPLICATION_ID)?;
    conn.pragma_update(None, "user_version", FORMAT_VERSION)?;
    conn.pragma_update(None, "synchronous", "FULL")?;

    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
         CREATE TABLE nodes (id INTEGER PRIMARY KEY, parent INTEGER, sort INTEGER NOT NULL, data BLOB NOT NULL);
         CREATE TABLE assets (hash TEXT PRIMARY KEY, mime TEXT NOT NULL, data BLOB NOT NULL) WITHOUT ROWID;
         CREATE TABLE history (seq INTEGER PRIMARY KEY, data BLOB NOT NULL);",
    )?;

    let graph = &doc.graph;
    let done = doc.history.done();
    let undone = doc.history.undone();
    {
        let mut ins = tx.prepare("INSERT INTO nodes (id, parent, sort, data) VALUES (?1, ?2, ?3, ?4)")?;
        // `SceneGraph::iter` yields Nodes in id order.
        for n in graph.iter() {
            let sort = match n.parent.and_then(|p| graph.get(p)) {
                Some(p) => p.children.iter().position(|c| *c == n.id).unwrap_or(0),
                None => 0,
            };
            let parent = n.parent.map(|p| to_i64(p.0));
            ins.execute(params![to_i64(n.id.0), parent, sort as i64, encode(n)?])?;
        }

        // Applied commands oldest first, then undone commands in redo order.
        let mut ins = tx.prepare("INSERT INTO history (seq, data) VALUES (?1, ?2)")?;
        let records = done.iter().chain(undone.iter().rev()).map(|c| c.serialize());
        for (seq, rec) in records.enumerate() {
            ins.execute(params![seq as i64, encode(&rec)?])?;
        }
    }
    {
        let mut ins = tx.prepare("INSERT INTO meta (key, value) VALUES (?1, ?2)")?;
        let rows: [(&str, String); 7] = [
            ("app_version", env!("CARGO_PKG_VERSION").to_string()),
            ("doc_name", doc.meta.name.clone()),
            ("format_version", FORMAT_VERSION.to_string()),
            ("history_pos", done.len().to_string()),
            ("next_id", graph.next_id().to_string()),
            ("root_id", graph.root().0.to_string()),
            ("history_len", (done.len() + undone.len()).to_string()),
        ];
        for (k, v) in rows {
            ins.execute(params![k, v])?;
        }
    }
    tx.commit()?;
    conn.close().map_err(|(_, e)| FormatError::from(e))?;
    Ok(())
}

fn to_i64(v: u64) -> i64 {
    // Ids are allocated from zero upward, so they fit; the cast keeps the bits regardless.
    v as i64
}

fn from_i64(v: i64) -> u64 {
    v as u64
}

/// Opens a `.lamina` file.
///
/// Returns [`FormatError::UnsupportedVersion`] for files from a newer version and
/// [`FormatError::Corrupt`] for anything that is not a well-formed document. Never returns a
/// document that fails scene-graph validation.
pub fn open(path: &Path) -> Result<Document> {
    read_document(path, false)
}

/// Copies an older file next to `path`, runs the migration chain on the copy and reads it.
/// The original file is never modified.
fn open_migrated(path: &Path, from: u32) -> Result<Document> {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".migrate");
    let tmp = path.with_file_name(name);
    remove_with_sidecars(&tmp);
    let result = fs::copy(path, &tmp).map_err(FormatError::from).and_then(|_| {
        let mut conn = Connection::open(&tmp)?;
        migrations::migrate(&mut conn, from)?;
        conn.close().map_err(|(_, e)| FormatError::from(e))?;
        read_document(&tmp, true)
    });
    remove_with_sidecars(&tmp);
    result
}

fn read_document(path: &Path, migrated: bool) -> Result<Document> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;

    let app_id: i32 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    if app_id != APPLICATION_ID {
        return Err(corrupt("not a Lamina file"));
    }
    let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(corrupt(format!("integrity check failed: {check}")));
    }

    let meta_str = |key: &str| -> Result<String> {
        conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get::<_, String>(0))
            .map_err(|_| corrupt(format!("missing meta entry '{key}'")))
    };
    let meta_u64 = |key: &str| -> Result<u64> {
        meta_str(key)?.parse::<u64>().map_err(|_| corrupt(format!("invalid meta entry '{key}'")))
    };

    let version = u32::try_from(meta_u64("format_version")?).map_err(|_| corrupt("invalid format version"))?;
    if version > FORMAT_VERSION {
        return Err(FormatError::UnsupportedVersion { found: version, supported: FORMAT_VERSION });
    }
    if version < 1 {
        return Err(corrupt("invalid format version"));
    }
    if version < FORMAT_VERSION && !migrated {
        drop(conn);
        return open_migrated(path, version);
    }

    let root = NodeId(meta_u64("root_id")?);
    let next_id = meta_u64("next_id")?;
    let history_pos = usize::try_from(meta_u64("history_pos")?).map_err(|_| corrupt("invalid history position"))?;
    let name = meta_str("doc_name")?;

    let mut nodes = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT id, data FROM nodes ORDER BY id")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let data: Vec<u8> = row.get(1)?;
            let node: Node = rmp_serde::from_slice(&data).map_err(|e| corrupt(format!("node {id}: {e}")))?;
            if node.id.0 != from_i64(id) {
                return Err(corrupt(format!("node {id} has a mismatched id")));
            }
            check_node(&node)?;
            nodes.push(node);
        }
    }
    let graph = SceneGraph::from_parts(nodes, root, next_id).map_err(corrupt)?;

    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT seq, data FROM history ORDER BY seq")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(0)?;
            let data: Vec<u8> = row.get(1)?;
            if usize::try_from(seq).ok() != Some(commands.len()) {
                return Err(corrupt("history sequence has gaps"));
            }
            let rec: CommandRecord =
                rmp_serde::from_slice(&data).map_err(|e| corrupt(format!("history {seq}: {e}")))?;
            commands.push(deserialize_command(&rec).map_err(|e| corrupt(format!("history {seq}: {e}")))?);
        }
    }
    if history_pos > commands.len() {
        return Err(corrupt("history position is beyond the history"));
    }
    // Stored order after `history_pos` is redo order; `History` keeps the last element first.
    let mut undone = commands.split_off(history_pos);
    undone.reverse();
    let history = History::from_parts(commands, undone);

    Ok(Document { graph, history, meta: DocMeta { name } })
}

/// Rejects non-finite numbers (NaN or infinity) in a decoded Node.
fn check_node(n: &Node) -> Result<()> {
    let finite = |v: f64| v.is_finite();
    if !n.transform.as_coeffs().iter().copied().all(finite) {
        return Err(corrupt(format!("node {} has a non-finite transform", n.id.0)));
    }
    let ok = match &n.kind {
        NodeKind::Artboard { size } => finite(size.width) && finite(size.height),
        NodeKind::Group => true,
        NodeKind::VectorPath { subpaths, fill, stroke } => {
            let geometry = subpaths.iter().flat_map(|s| s.anchors.iter()).all(|a| {
                [a.pos.x, a.pos.y, a.handle_in.x, a.handle_in.y, a.handle_out.x, a.handle_out.y]
                    .into_iter()
                    .all(finite)
            });
            let colour = |c: &lamina_scene::Rgba| [c.r, c.g, c.b, c.a].into_iter().all(f32::is_finite);
            let fill_ok = fill.as_ref().is_none_or(|f| colour(&f.color));
            let stroke_ok = stroke
                .as_ref()
                .is_none_or(|s| colour(&s.color) && finite(s.width) && finite(s.miter_limit));
            geometry && fill_ok && stroke_ok
        }
    };
    if ok {
        Ok(())
    } else {
        Err(corrupt(format!("node {} contains a non-finite number", n.id.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lamina_doc::{InsertNode, SetTransform, SetVisibility};
    use lamina_scene::kurbo::{Affine, Point, Size, Vec2};
    use lamina_scene::lamina_geom::Anchor;
    use lamina_scene::lamina_geom::SubPath;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_file(tag: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("lamina-format-{}-{tag}-{n}.lamina", std::process::id()))
    }

    fn sample_doc() -> Document {
        let mut d = Document::new();
        d.meta.name = "Sample".into();
        let root = d.graph.root();
        d.execute(Box::new(InsertNode::new(root, 0, Node::artboard("A", Size::new(100.0, 80.0))))).unwrap();
        let ab = d.graph.get(root).unwrap().children[0];
        let sp = SubPath::new(
            vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(10.0, 5.0))],
            false,
        );
        d.execute(Box::new(InsertNode::new(ab, 0, Node::vector_path("p", vec![sp])))).unwrap();
        let p = d.graph.get(ab).unwrap().children[0];
        d.execute(Box::new(SetTransform::new(p, Affine::translate(Vec2::new(3.0, 4.0))))).unwrap();
        d.execute(Box::new(SetVisibility::new(p, false))).unwrap();
        d.undo().unwrap();
        d
    }

    fn cleanup(p: &Path) {
        remove_with_sidecars(p);
    }

    #[test]
    fn round_trip_preserves_graph_history_and_meta() {
        let path = temp_file("rt");
        let mut d = sample_doc();
        save(&d, &path).unwrap();
        let mut o = open(&path).unwrap();
        cleanup(&path);
        assert_eq!(o.graph, d.graph);
        assert_eq!(o.meta, d.meta);
        assert_eq!(o.history.done().len(), d.history.done().len());
        assert_eq!(o.history.undone().len(), d.history.undone().len());
        // The restored history replays identically.
        assert!(o.redo().unwrap() && d.redo().unwrap());
        assert_eq!(o.graph, d.graph);
        while d.undo().unwrap() {
            assert!(o.undo().unwrap());
            assert_eq!(o.graph, d.graph);
        }
        assert!(!o.undo().unwrap());
    }

    #[test]
    fn saving_is_deterministic() {
        let (p1, p2, p3) = (temp_file("d1"), temp_file("d2"), temp_file("d3"));
        let d = sample_doc();
        save(&d, &p1).unwrap();
        save(&d, &p2).unwrap();
        let reopened = open(&p1).unwrap();
        save(&reopened, &p3).unwrap();
        let (b1, b2, b3) = (fs::read(&p1).unwrap(), fs::read(&p2).unwrap(), fs::read(&p3).unwrap());
        for p in [&p1, &p2, &p3] {
            cleanup(p);
        }
        assert_eq!(b1, b2);
        assert_eq!(b1, b3);
    }

    #[test]
    fn save_overwrites_and_leaves_no_temp_file() {
        let path = temp_file("ow");
        save(&Document::new(), &path).unwrap();
        save(&sample_doc(), &path).unwrap();
        assert!(!temp_path(&path).exists());
        assert_eq!(open(&path).unwrap().meta.name, "Sample");
        cleanup(&path);
    }

    #[test]
    fn failed_save_keeps_existing_file() {
        let path = temp_file("fail");
        save(&sample_doc(), &path).unwrap();
        let before = fs::read(&path).unwrap();
        // Block the temp path with a directory so the new database cannot be created.
        let tmp = temp_path(&path);
        fs::create_dir(&tmp).unwrap();
        assert!(save(&Document::new(), &path).is_err());
        let after = fs::read(&path).unwrap();
        let _ = fs::remove_dir(&tmp);
        cleanup(&path);
        assert_eq!(before, after);
    }

    #[test]
    fn newer_version_is_rejected() {
        let path = temp_file("ver");
        save(&sample_doc(), &path).unwrap();
        let conn = Connection::open(&path).unwrap();
        conn.execute("UPDATE meta SET value = '99' WHERE key = 'format_version'", []).unwrap();
        conn.close().unwrap();
        let err = open(&path).map(|_| ()).unwrap_err();
        cleanup(&path);
        assert!(matches!(err, FormatError::UnsupportedVersion { found: 99, supported: FORMAT_VERSION }));
    }

    #[test]
    fn garbage_and_truncated_files_are_corrupt() {
        let path = temp_file("bad");
        fs::write(&path, b"this is not a database at all, just text").unwrap();
        assert!(matches!(open(&path).map(|_| ()), Err(FormatError::Corrupt(_))));

        save(&sample_doc(), &path).unwrap();
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
        let res = open(&path);
        cleanup(&path);
        assert!(res.is_err());
    }

    #[test]
    fn corrupt_node_data_is_rejected() {
        let path = temp_file("node");
        save(&sample_doc(), &path).unwrap();
        let conn = Connection::open(&path).unwrap();
        conn.execute("UPDATE nodes SET data = x'c1' WHERE id = 1", []).unwrap();
        conn.close().unwrap();
        let res = open(&path);
        cleanup(&path);
        assert!(matches!(res.map(|_| ()), Err(FormatError::Corrupt(_))));
    }
}
