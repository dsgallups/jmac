//! Storage accounting in `state.sqlite` (ARCHITECTURE §5 "Storage"): the measured sizes and the
//! purge log of WP-4.10's `0090_storage.sql` (M4 contracts B1, B2).
//!
//! - `storage_sizes`: the last measured size of each item of the storage report ([`SizeRow`]).
//!   The report walks each item within a time bound; when a walk is cut short, the last complete
//!   figure of that item is shown instead.
//! - `purge_log`: every `storage purge` category and every eviction of kept archives before a
//!   refused job ([`PurgeLogRow`], `what = evict`).
//!
//! Both may be lost without harm (§5 rule 1).

use crate::db::StateDb;
use crate::error::Result;
use rusqlite::{OptionalExtension as _, params};
use wtm_model::Bytes;

/// One measured size (`storage_sizes`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizeRow {
    /// What was measured: `artifacts`, `archives`, `caches`, `logs`, `game:<id>/files`,
    /// `game:<id>/prefix`, `game:<id>/snapshots`, `volume:<mount>` is not one (volumes are asked
    /// live).
    pub item: String,
    pub bytes: Bytes,
    pub files: u64,
    /// False when the walk was cut short (`bytes` is then a lower bound).
    pub complete: bool,
    /// Unix seconds.
    pub measured_at: i64,
}

/// One purge (`purge_log`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeLogRow {
    /// `archives`, `snapshots`, `caches`, `logs`, or `evict` (archives evicted by a preflight).
    pub what: String,
    /// Items removed.
    pub removed: u32,
    pub freed: Bytes,
    /// Unix seconds.
    pub at: i64,
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn to_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

impl StateDb {
    /// The last measured size of `item`.
    pub fn size_get(&self, item: &str) -> Result<Option<SizeRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT item, bytes, files, complete, measured_at FROM storage_sizes
                 WHERE item = ?1",
                [item],
                |r| {
                    Ok(SizeRow {
                        item: r.get(0)?,
                        bytes: Bytes(to_u64(r.get(1)?)),
                        files: to_u64(r.get(2)?),
                        complete: r.get::<_, i64>(3)? != 0,
                        measured_at: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    /// Inserts or replaces the size of its item.
    pub fn size_put(&self, row: &SizeRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO storage_sizes (item, bytes, files, complete, measured_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (item) DO UPDATE SET bytes = excluded.bytes, files = excluded.files,
                complete = excluded.complete, measured_at = excluded.measured_at",
            params![
                row.item,
                to_i64(row.bytes.0),
                to_i64(row.files),
                i64::from(row.complete),
                row.measured_at
            ],
        )?;
        Ok(())
    }

    /// Forgets the sizes of items that start with `prefix` (a game removed from the library).
    pub fn size_forget(&self, prefix: &str) -> Result<u32> {
        let n = self.conn.execute(
            "DELETE FROM storage_sizes WHERE substr(item, 1, length(?1)) = ?1",
            [prefix],
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// Appends a purge.
    pub fn purge_log_put(&self, row: &PurgeLogRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO purge_log (what, removed, freed, at) VALUES (?1, ?2, ?3, ?4)",
            params![row.what, row.removed, to_i64(row.freed.0), row.at],
        )?;
        Ok(())
    }

    /// The last `limit` purges, newest first.
    pub fn purge_log_recent(&self, limit: u32) -> Result<Vec<PurgeLogRow>> {
        let mut st = self.conn.prepare(
            "SELECT what, removed, freed, at FROM purge_log ORDER BY at DESC, id DESC LIMIT ?1",
        )?;
        Ok(st
            .query_map([limit], |r| {
                Ok(PurgeLogRow {
                    what: r.get(0)?,
                    removed: r.get(1)?,
                    freed: Bytes(to_u64(r.get(2)?)),
                    at: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrations;

    #[test]
    fn storage_rows_round_trip() {
        let db = StateDb::in_memory().unwrap();
        assert!(db.size_get("artifacts").unwrap().is_none());
        let row = SizeRow {
            item: "artifacts".into(),
            bytes: Bytes(1 << 40),
            files: 12,
            complete: false,
            measured_at: 7,
        };
        db.size_put(&row).unwrap();
        assert_eq!(db.size_get("artifacts").unwrap(), Some(row.clone()));
        let newer = SizeRow {
            bytes: Bytes(5),
            complete: true,
            measured_at: 8,
            ..row
        };
        db.size_put(&newer).unwrap();
        assert_eq!(db.size_get("artifacts").unwrap(), Some(newer));
        for item in [
            "game:steam:1/files",
            "game:steam:1/prefix",
            "game:steam:10/files",
        ] {
            db.size_put(&SizeRow {
                item: item.into(),
                bytes: Bytes(1),
                files: 1,
                complete: true,
                measured_at: 1,
            })
            .unwrap();
        }
        assert_eq!(db.size_forget("game:steam:1/").unwrap(), 2);
        assert!(db.size_get("game:steam:10/files").unwrap().is_some());

        for (what, at) in [("logs", 1), ("evict", 3), ("archives", 2)] {
            db.purge_log_put(&PurgeLogRow {
                what: what.into(),
                removed: 2,
                freed: Bytes(1 << 33),
                at,
            })
            .unwrap();
        }
        let recent = db.purge_log_recent(2).unwrap();
        assert_eq!(
            recent.iter().map(|r| r.what.as_str()).collect::<Vec<_>>(),
            ["evict", "archives"]
        );
        assert_eq!(recent[0].freed, Bytes(1 << 33));
        assert!(
            db.purge_log_put(&PurgeLogRow {
                what: "prefixes".into(),
                removed: 1,
                freed: Bytes(1),
                at: 1,
            })
            .is_err(),
            "the table names what may be purged"
        );
    }

    /// 0090 on a root at the int/m3 state (0001–0050, 0100 and 0110 applied; contracts B1): it
    /// applies alone, after 0110, and the tables work.
    #[test]
    fn migration_0090_applies_to_an_int_m3_root() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("state.sqlite");
        let m3: Vec<(u32, &str, &str)> = migrations()
            .iter()
            .copied()
            .filter(|(v, _, _)| *v <= 50 || *v >= 100)
            .collect();
        assert!(m3.iter().any(|m| m.1 == "0110_steam_library"));
        assert!(!m3.iter().any(|m| m.1 == "0090_storage"));
        StateDb::open_with(&p, &m3).unwrap();
        let (db, rep) = StateDb::open_with(&p, migrations()).unwrap();
        assert!(rep.applied.iter().any(|m| m == "0090_storage"), "{rep:?}");
        assert!(rep.unknown.is_empty());
        db.size_put(&SizeRow {
            item: "logs".into(),
            bytes: Bytes(3),
            files: 1,
            complete: true,
            measured_at: 1,
        })
        .unwrap();
        assert_eq!(db.size_get("logs").unwrap().unwrap().bytes, Bytes(3));
    }
}
