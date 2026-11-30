//! `state.sqlite`: the connection, the migration runner and the index tables of the artifact store
//! (ARCHITECTURE §5).
//!
//! - **Connection.** WAL, `foreign_keys = ON`, a 10 s busy timeout (the app and the CLI share the
//!   file), `synchronous = NORMAL`.
//! - **Migrations.** `migrations/NNNN_<domain>.sql`, embedded by `build.rs` in version order. Each
//!   pending one runs inside its own `BEGIN IMMEDIATE` transaction, which first checks again that
//!   no other process (the app and the CLI opening a fresh file at once) applied it meanwhile, and
//!   is recorded in `schema_migrations`. Readers
//!   accept N and N−1 (§5 rule 6): a database with **one** migration this build does not know
//!   (written by the next build) is opened as is; with more, opening fails `SchemaTooNew`.
//! - **The index may be lost without harm** (§5 rule 1): the artifact rows are rebuilt from the
//!   receipts (`Store::reindex_artifacts`).

use crate::error::{Result, StoreError};
use crate::fsutil;
use rusqlite::{Connection, ErrorCode, OptionalExtension as _, TransactionBehavior, params};
use std::path::Path;
use std::time::{Duration, Instant};
use wtm_model::{ArtifactKind, ArtifactRef, Digest};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/migrations.rs"));
}

/// The migrations compiled into this build: `(version, name, sql)`.
pub fn migrations() -> &'static [(u32, &'static str, &'static str)] {
    embedded::MIGRATIONS
}

/// How long a statement waits for another connection's lock.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// `PRAGMA journal_mode = WAL`. Switching a new file to WAL takes an exclusive lock without
/// calling the busy handler, so a second process opening the same new file at the same moment
/// gets `SQLITE_BUSY` at once: retry until [`BUSY_TIMEOUT`].
fn set_wal(conn: &Connection) -> Result<()> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match conn.pragma_update(None, "journal_mode", "WAL") {
            Ok(()) => return Ok(()),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == ErrorCode::DatabaseBusy && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// An open `state.sqlite`.
#[derive(Debug)]
pub struct StateDb {
    pub(crate) conn: Connection,
}

/// What the migration runner did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MigrationReport {
    pub applied: Vec<String>,
    /// Migrations in the database that this build does not know (at most one).
    pub unknown: Vec<String>,
}

impl StateDb {
    /// Opens (creating) `path` and applies the embedded migrations.
    pub fn open(path: &Path) -> Result<StateDb> {
        StateDb::open_with(path, migrations()).map(|(db, _)| db)
    }

    /// Opens `path` with an explicit migration list (tests use fixtures).
    pub fn open_with(
        path: &Path,
        migrations: &[(u32, &str, &str)],
    ) -> Result<(StateDb, MigrationReport)> {
        if let Some(dir) = path.parent() {
            fsutil::ensure_dir(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        set_wal(&conn)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let mut db = StateDb { conn };
        let report = db.migrate(migrations)?;
        Ok((db, report))
    }

    /// An in-memory database (tests).
    pub fn in_memory() -> Result<StateDb> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let mut db = StateDb { conn };
        db.migrate(migrations())?;
        Ok(db)
    }

    fn migrate(&mut self, migrations: &[(u32, &str, &str)]) -> Result<MigrationReport> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version    INTEGER PRIMARY KEY,
                name       TEXT    NOT NULL UNIQUE,
                applied_at INTEGER NOT NULL
            ) STRICT;",
        )?;
        let applied: Vec<(u32, String)> = {
            let mut st = self
                .conn
                .prepare("SELECT version, name FROM schema_migrations ORDER BY version")?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let unknown: Vec<String> = applied
            .iter()
            .filter(|(v, _)| !migrations.iter().any(|(m, _, _)| m == v))
            .map(|(_, n)| n.clone())
            .collect();
        let known = u32::try_from(migrations.len()).unwrap_or(u32::MAX);
        if unknown.len() > 1 {
            return Err(StoreError::SchemaTooNew {
                what: "state.sqlite".into(),
                found: known.saturating_add(u32::try_from(unknown.len()).unwrap_or(u32::MAX)),
                reads: known,
                reads_prev: known.saturating_sub(1),
            });
        }
        let mut report = MigrationReport {
            applied: Vec::new(),
            unknown,
        };
        for (version, name, sql) in migrations {
            if applied.iter().any(|(v, _)| v == version) {
                continue;
            }
            // The write lock first, then the check again: another process may have applied this
            // migration since the list above was read.
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let done: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM schema_migrations WHERE version = ?1)",
                [version],
                |r| r.get(0),
            )?;
            if done {
                tx.commit()?;
                continue;
            }
            tx.execute_batch(sql)
                .map_err(|e| StoreError::invalid(format!("migration {name}"), e.to_string()))?;
            tx.execute(
                "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
                params![version, name, fsutil::unix_now()],
            )?;
            tx.commit()?;
            report.applied.push((*name).to_owned());
        }
        Ok(report)
    }

    /// The names of the applied migrations, in order.
    pub fn applied_migrations(&self) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare("SELECT name FROM schema_migrations ORDER BY version")?;
        Ok(st
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    // ---- meta -------------------------------------------------------------------------------

    pub fn meta_get(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // ---- artifacts index --------------------------------------------------------------------

    /// Records an installed tree (replacing a previous row for the same build).
    pub fn artifact_upsert(&self, row: &ArtifactRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO artifacts (id, sha256, version, kind, dir, state, size_bytes, installed_at, verified_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (id, sha256) DO UPDATE SET version = excluded.version,
                kind = excluded.kind, dir = excluded.dir, state = excluded.state,
                size_bytes = excluded.size_bytes, installed_at = excluded.installed_at,
                verified_at = excluded.verified_at",
            params![
                row.artifact.id.as_str(),
                row.artifact.sha256.to_hex(),
                row.artifact.version,
                row.kind.as_str(),
                row.dir,
                row.state.as_str(),
                i64::try_from(row.size).unwrap_or(i64::MAX),
                row.installed_at,
                row.verified_at,
            ],
        )?;
        Ok(())
    }

    pub fn artifact_delete(&self, r: &ArtifactRef) -> Result<()> {
        self.conn.execute(
            "DELETE FROM artifacts WHERE id = ?1 AND sha256 = ?2",
            params![r.id.as_str(), r.sha256.to_hex()],
        )?;
        Ok(())
    }

    /// Marks a verify result.
    pub fn artifact_set_state(&self, r: &ArtifactRef, state: IndexState) -> Result<()> {
        self.conn.execute(
            "UPDATE artifacts SET state = ?3, verified_at = ?4 WHERE id = ?1 AND sha256 = ?2",
            params![
                r.id.as_str(),
                r.sha256.to_hex(),
                state.as_str(),
                fsutil::unix_now()
            ],
        )?;
        Ok(())
    }

    pub fn artifact_rows(&self) -> Result<Vec<ArtifactRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, sha256, version, kind, dir, state, size_bytes, installed_at, verified_at
             FROM artifacts ORDER BY id, sha256",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(id, sha, version, kind, dir, state, size, at, verified)| {
                let bad = |why: String| StoreError::corrupt("state.sqlite", why);
                Ok(ArtifactRow {
                    artifact: ArtifactRef {
                        id: id.parse().map_err(|e| bad(format!("{e}")))?,
                        version,
                        sha256: Digest::parse_hex(&sha).map_err(|e| bad(e.to_string()))?,
                    },
                    kind: ArtifactKind::parse(&kind).ok_or_else(|| bad(format!("kind {kind}")))?,
                    dir,
                    state: IndexState::parse(&state)
                        .ok_or_else(|| bad(format!("state {state}")))?,
                    size: u64::try_from(size).unwrap_or(0),
                    installed_at: at,
                    verified_at: verified,
                })
            })
            .collect()
    }

    /// Drops every artifact row (before a reindex).
    pub fn artifacts_clear(&self) -> Result<()> {
        self.conn.execute("DELETE FROM artifacts", [])?;
        Ok(())
    }

    // ---- referents without a file -----------------------------------------------------------

    pub fn ref_add(&self, r: &ArtifactRef, kind: RefKind, referent: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO artifact_refs (id, sha256, referent_kind, referent, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                r.id.as_str(),
                r.sha256.to_hex(),
                kind.as_str(),
                referent,
                fsutil::unix_now()
            ],
        )?;
        Ok(())
    }

    pub fn ref_remove(&self, r: &ArtifactRef, kind: RefKind, referent: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM artifact_refs WHERE id = ?1 AND sha256 = ?2 AND referent_kind = ?3 AND referent = ?4",
            params![r.id.as_str(), r.sha256.to_hex(), kind.as_str(), referent],
        )?;
        Ok(())
    }

    /// `(kind, referent)` of every recorded reference to `r`.
    pub fn refs_of(&self, r: &ArtifactRef) -> Result<Vec<(RefKind, String)>> {
        let mut st = self.conn.prepare(
            "SELECT referent_kind, referent FROM artifact_refs WHERE id = ?1 AND sha256 = ?2
             ORDER BY referent_kind, referent",
        )?;
        let rows = st
            .query_map(params![r.id.as_str(), r.sha256.to_hex()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(k, v)| RefKind::parse(&k).map(|k| (k, v)))
            .collect())
    }

    // ---- kept archives ----------------------------------------------------------------------

    pub fn archive_upsert(&self, sha256: &Digest, id: &str, size: u64, source: &str) -> Result<()> {
        let now = fsutil::unix_now();
        self.conn.execute(
            "INSERT INTO archives (sha256, id, size_bytes, source, added_at, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT (sha256) DO UPDATE SET last_used_at = excluded.last_used_at",
            params![
                sha256.to_hex(),
                id,
                i64::try_from(size).unwrap_or(i64::MAX),
                source,
                now
            ],
        )?;
        Ok(())
    }

    pub fn archive_delete(&self, sha256: &Digest) -> Result<()> {
        self.conn
            .execute("DELETE FROM archives WHERE sha256 = ?1", [sha256.to_hex()])?;
        Ok(())
    }

    /// Every recorded archive with its size and when it was last used, least recently used
    /// first (eviction and purge order). Rows whose digest does not parse are skipped.
    pub fn archive_uses(&self) -> Result<Vec<ArchiveUse>> {
        let mut st = self.conn.prepare(
            "SELECT sha256, id, size_bytes, last_used_at FROM archives
             ORDER BY last_used_at, sha256",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(sha, id, size, used)| {
                Some(ArchiveUse {
                    sha256: Digest::parse_hex(&sha).ok()?,
                    id,
                    size: u64::try_from(size).unwrap_or(0),
                    last_used_at: used,
                })
            })
            .collect())
    }

    /// `(sha256, id, source)` of every recorded archive.
    pub fn archive_rows(&self) -> Result<Vec<(String, String, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT sha256, id, source FROM archives ORDER BY sha256")?;
        Ok(st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// A kept archive as eviction and purge see it (`archives`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveUse {
    pub sha256: Digest,
    /// The artifact id as recorded (its lock is checked before the archive goes).
    pub id: String,
    pub size: u64,
    /// Unix seconds.
    pub last_used_at: i64,
}

/// An `artifacts` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRow {
    pub artifact: ArtifactRef,
    pub kind: ArtifactKind,
    /// Relative to the data root.
    pub dir: String,
    pub state: IndexState,
    pub size: u64,
    pub installed_at: i64,
    pub verified_at: Option<i64>,
}

/// The index's view of a tree: fine, or found damaged by the last verify.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IndexState {
    Installed,
    Broken,
}

impl IndexState {
    pub fn as_str(self) -> &'static str {
        match self {
            IndexState::Installed => "installed",
            IndexState::Broken => "broken",
        }
    }

    pub fn parse(s: &str) -> Option<IndexState> {
        match s {
            "installed" => Some(IndexState::Installed),
            "broken" => Some(IndexState::Broken),
            _ => None,
        }
    }
}

/// Referents that leave no marker file of their own (§5 rule 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RefKind {
    /// A linked export (§15.5), by bundle id.
    Export,
    /// A pending job, by journal id.
    Job,
    /// An explicit pin (a user's "keep").
    Pin,
}

impl RefKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RefKind::Export => "export",
            RefKind::Job => "job",
            RefKind::Pin => "pin",
        }
    }

    pub fn parse(s: &str) -> Option<RefKind> {
        match s {
            "export" => Some(RefKind::Export),
            "job" => Some(RefKind::Job),
            "pin" => Some(RefKind::Pin),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::ArtifactId;

    fn r() -> ArtifactRef {
        ArtifactRef {
            id: ArtifactId::new("renderer/dxmt-0.80").unwrap(),
            version: "0.80".into(),
            sha256: Digest([0x8f; 32]),
        }
    }

    #[test]
    fn migrations_apply_in_order_with_wal_and_foreign_keys() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("state.sqlite");
        let (db, rep) = StateDb::open_with(&p, migrations()).unwrap();
        let names: Vec<&str> = migrations().iter().map(|m| m.1).collect();
        assert_eq!(&names[..2], ["0001_core", "0010_artifacts"]);
        assert_eq!(rep.applied, names);
        assert_eq!(db.applied_migrations().unwrap(), names);
        let mode: String = db
            .conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let fk: i64 = db
            .conn
            .pragma_query_value(None, "foreign_keys", |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
        drop(db);
        let (_, rep) = StateDb::open_with(&p, migrations()).unwrap();
        assert!(rep.applied.is_empty(), "idempotent");
    }

    #[test]
    fn processes_opening_a_fresh_database_at_once_apply_each_migration_once() {
        // The app and the CLI opening a new state.sqlite together: whoever loses the race finds
        // the migration applied once it holds the write lock, and skips it.
        for round in 0..10 {
            let t = tempfile::tempdir().unwrap();
            let p = t.path().join("state.sqlite");
            let gate = std::sync::Barrier::new(4);
            let reports: Vec<MigrationReport> = std::thread::scope(|sc| {
                let hs: Vec<_> = (0..4)
                    .map(|_| {
                        sc.spawn(|| {
                            gate.wait();
                            StateDb::open_with(&p, migrations()).map(|(_, r)| r)
                        })
                    })
                    .collect();
                hs.into_iter()
                    .map(|h| {
                        h.join()
                            .unwrap()
                            .unwrap_or_else(|e| panic!("round {round}: {e}"))
                    })
                    .collect()
            });
            let applied: usize = reports.iter().map(|r| r.applied.len()).sum();
            assert_eq!(applied, migrations().len(), "round {round}: {reports:?}");
            let (db, _) = StateDb::open_with(&p, migrations()).unwrap();
            assert_eq!(db.applied_migrations().unwrap().len(), migrations().len());
        }
    }

    #[test]
    fn an_n_minus_1_database_is_upgraded() {
        // Fixture: a database written by the M0 build, which knew only 0001_core.
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("state.sqlite");
        let (db, _) = StateDb::open_with(&p, &migrations()[..1]).unwrap();
        db.meta_set("created_at", "1").unwrap();
        drop(db);
        let (db, rep) = StateDb::open_with(&p, migrations()).unwrap();
        assert_eq!(rep.applied[0], "0010_artifacts");
        assert_eq!(db.meta_get("created_at").unwrap().as_deref(), Some("1"));
        db.artifact_upsert(&row()).unwrap();
        assert_eq!(db.artifact_rows().unwrap(), [row()]);
    }

    #[test]
    fn one_unknown_migration_is_readable_two_are_not() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("state.sqlite");
        let mut newer: Vec<(u32, &str, &str)> = migrations().to_vec();
        newer.push((9001, "9001_next", "CREATE TABLE next1 (x INTEGER) STRICT;"));
        StateDb::open_with(&p, &newer).unwrap();
        let (_, rep) = StateDb::open_with(&p, migrations()).unwrap();
        assert_eq!(rep.unknown, ["9001_next"], "N-1 reads N");
        newer.push((9002, "9002_after", "CREATE TABLE next2 (x INTEGER) STRICT;"));
        StateDb::open_with(&p, &newer).unwrap();
        assert!(matches!(
            StateDb::open_with(&p, migrations()),
            Err(StoreError::SchemaTooNew { .. })
        ));
    }

    #[test]
    fn a_failing_migration_rolls_back() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("state.sqlite");
        let mut bad: Vec<(u32, &str, &str)> = migrations().to_vec();
        bad.push((
            9001,
            "9001_bad",
            "CREATE TABLE half (x INTEGER); SELECT nope();",
        ));
        assert!(StateDb::open_with(&p, &bad).is_err());
        let (db, _) = StateDb::open_with(&p, migrations()).unwrap();
        let half: i64 = db
            .conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'half'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(half, 0);
    }

    fn row() -> ArtifactRow {
        ArtifactRow {
            artifact: r(),
            kind: ArtifactKind::Renderer,
            dir: "artifacts/renderers/dxmt-0.80-8f8f8f8f".into(),
            state: IndexState::Installed,
            size: 53_303_976,
            installed_at: 5,
            verified_at: None,
        }
    }

    #[test]
    fn index_refs_and_archives() {
        let db = StateDb::in_memory().unwrap();
        db.artifact_upsert(&row()).unwrap();
        db.artifact_set_state(&r(), IndexState::Broken).unwrap();
        assert_eq!(db.artifact_rows().unwrap()[0].state, IndexState::Broken);
        db.ref_add(&r(), RefKind::Export, "io.github.x").unwrap();
        db.ref_add(&r(), RefKind::Export, "io.github.x").unwrap();
        db.ref_add(&r(), RefKind::Job, "7").unwrap();
        assert_eq!(
            db.refs_of(&r()).unwrap(),
            [
                (RefKind::Export, "io.github.x".to_owned()),
                (RefKind::Job, "7".to_owned())
            ]
        );
        db.ref_remove(&r(), RefKind::Job, "7").unwrap();
        assert_eq!(db.refs_of(&r()).unwrap().len(), 1);
        db.archive_upsert(&r().sha256, "renderer/dxmt-0.80", 10, "fetch")
            .unwrap();
        assert_eq!(db.archive_rows().unwrap().len(), 1);
        db.archive_delete(&r().sha256).unwrap();
        assert!(db.archive_rows().unwrap().is_empty());
        db.artifact_delete(&r()).unwrap();
        assert!(db.artifact_rows().unwrap().is_empty());
        db.meta_set("k", "1").unwrap();
        db.meta_set("k", "2").unwrap();
        assert_eq!(db.meta_get("k").unwrap().as_deref(), Some("2"));
    }

    #[test]
    fn core_constraints_hold() {
        let db = StateDb::in_memory().unwrap();
        let bad = db.conn.execute(
            "INSERT INTO artifacts (id, sha256, version, kind, dir, state, size_bytes, installed_at)
             VALUES ('x', 'short', 'v', 'runtime', 'd', 'installed', 0, 0)",
            [],
        );
        assert!(bad.is_err(), "sha256 must be 64 hex digits");
    }
}
