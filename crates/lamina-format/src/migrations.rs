//! Format migrations: a chain of steps `vN -> vN+1` applied to a writable copy of the file.

use rusqlite::Connection;

use crate::{corrupt, Result};

/// One migration step. `MIGRATIONS[i]` upgrades format version `i + 1` to `i + 2`.
pub type Step = fn(&Connection) -> Result<()>;

/// Steps from every older version to [`crate::FORMAT_VERSION`]. Empty while version 1 is current.
pub const MIGRATIONS: &[Step] = &[];

/// Applies the steps from `from` up to `from + steps.len()` inside one transaction, updating
/// `meta.format_version` and `user_version` as it goes.
pub fn migrate_with(conn: &mut Connection, from: u32, steps: &[Step]) -> Result<u32> {
    let tx = conn.transaction()?;
    let mut version = from;
    for step in steps.iter().skip(from.saturating_sub(1) as usize) {
        step(&tx)?;
        version += 1;
        tx.execute("UPDATE meta SET value = ?1 WHERE key = 'format_version'", [version.to_string()])?;
    }
    tx.pragma_update(None, "user_version", version)?;
    tx.commit()?;
    Ok(version)
}

/// Migrates `conn` from `from` to the current format version.
pub fn migrate(conn: &mut Connection, from: u32) -> Result<()> {
    let target = crate::FORMAT_VERSION;
    if from == 0 || from > target || MIGRATIONS.len() as u32 + 1 != target {
        return Err(corrupt(format!("no migration path from format version {from}")));
    }
    let reached = migrate_with(conn, from, MIGRATIONS)?;
    if reached != target {
        return Err(corrupt(format!("migration stopped at format version {reached}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_marker(conn: &Connection) -> Result<()> {
        conn.execute("INSERT INTO meta (key, value) VALUES ('marker', 'x')", [])?;
        Ok(())
    }

    fn add_second(conn: &Connection) -> Result<()> {
        conn.execute("INSERT INTO meta (key, value) VALUES ('second', 'y')", [])?;
        Ok(())
    }

    fn db(version: u32) -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);").unwrap();
        c.execute("INSERT INTO meta VALUES ('format_version', ?1)", [version.to_string()]).unwrap();
        c
    }

    #[test]
    fn chain_runs_only_the_steps_after_the_file_version() {
        let mut c = db(2);
        let v = migrate_with(&mut c, 2, &[add_marker, add_second]).unwrap();
        assert_eq!(v, 3);
        let n: i64 = c.query_row("SELECT count(*) FROM meta WHERE key IN ('marker','second')", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        let ver: String = c.query_row("SELECT value FROM meta WHERE key='format_version'", [], |r| r.get(0)).unwrap();
        assert_eq!(ver, "3");
    }

    #[test]
    fn full_chain_from_v1() {
        let mut c = db(1);
        assert_eq!(migrate_with(&mut c, 1, &[add_marker, add_second]).unwrap(), 3);
    }

    #[test]
    fn failing_step_rolls_back() {
        fn fail(_: &Connection) -> Result<()> {
            Err(corrupt("boom"))
        }
        let mut c = db(1);
        assert!(migrate_with(&mut c, 1, &[add_marker, fail]).is_err());
        let n: i64 = c.query_row("SELECT count(*) FROM meta WHERE key='marker'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }
}
