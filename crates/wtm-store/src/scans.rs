//! The `scans` table of `0030_library.sql` (§10.1): a build's scan, keyed by its fingerprint, so
//! a rescan of an unchanged build is a lookup (M4 contracts B2; WP-4.1 task 12 fills it).
//!
//! Owner: WP-4.1 (Team Graphics); Core pre-declared the file in M4 Wave 0. The fingerprint and the
//! profile are their serde JSON, as the table's CHECKs ask.

use crate::db::StateDb;
use crate::error::{Result, StoreError};
use rusqlite::{OptionalExtension, params};
use wtm_model::{ApiProfile, BuildFingerprint};

/// One row of `scans`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRow {
    /// `wtm_pe::fingerprint_key` (`b<buildid>:s<sha256>:p<tds>-<soi>`).
    pub fingerprint_key: String,
    pub fingerprint: BuildFingerprint,
    pub profile: ApiProfile,
    /// The pre-download pass (depot file list + PICS launch config); the full scan replaces it.
    pub manifest_only: bool,
    /// `wtm_pe::Machine::key()` of the entry; `None` before download.
    pub machine: Option<String>,
    /// `wtm_pe::SCAN_VERSION`: an older scanner's row is stale.
    pub scanner: u32,
    /// Unix seconds.
    pub scanned_at: i64,
}

impl StateDb {
    /// The scan of `fingerprint_key`.
    pub fn scan_get(&self, fingerprint_key: &str) -> Result<Option<ScanRow>> {
        let raw = self
            .conn
            .query_row(
                "SELECT fingerprint_key, fingerprint, profile, manifest_only, machine, scanner,
                        scanned_at
                 FROM scans WHERE fingerprint_key = ?1",
                [fingerprint_key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                    ))
                },
            )
            .optional()?;
        let bad = |what: &str, e: serde_json::Error| {
            StoreError::corrupt(
                "state.sqlite",
                format!("scan {fingerprint_key}: {what}: {e}"),
            )
        };
        raw.map(|(key, fp, profile, manifest_only, machine, scanner, at)| {
            Ok(ScanRow {
                fingerprint_key: key,
                fingerprint: serde_json::from_str(&fp).map_err(|e| bad("fingerprint", e))?,
                profile: serde_json::from_str(&profile).map_err(|e| bad("profile", e))?,
                manifest_only: manifest_only != 0,
                machine,
                scanner: u32::try_from(scanner).unwrap_or(0),
                scanned_at: at,
            })
        })
        .transpose()
    }

    /// Inserts or replaces the row of its key.
    pub fn scan_put(&self, row: &ScanRow) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO scans (fingerprint_key, fingerprint, profile, manifest_only,
                 machine, scanner, scanned_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                row.fingerprint_key,
                json(&row.fingerprint)?,
                json(&row.profile)?,
                i64::from(row.manifest_only),
                row.machine,
                i64::from(row.scanner),
                row.scanned_at,
            ],
        )?;
        Ok(())
    }
}

fn json<T: serde::Serialize>(v: &T) -> Result<String> {
    serde_json::to_string(v).map_err(|e| StoreError::invalid("scan JSON", e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{Bitness, GfxApi};

    #[test]
    fn a_scan_round_trips_and_a_rescan_replaces_it() {
        let db = StateDb::in_memory().unwrap();
        assert!(db.scan_get("b42:s-:p-").unwrap().is_none());
        let mut row = ScanRow {
            fingerprint_key: "b42:s-:p-".into(),
            fingerprint: BuildFingerprint {
                steam_buildid: Some(42),
                ..BuildFingerprint::default()
            },
            profile: ApiProfile::default(),
            manifest_only: true,
            machine: None,
            scanner: 1,
            scanned_at: 1,
        };
        db.scan_put(&row).unwrap();
        assert_eq!(db.scan_get("b42:s-:p-").unwrap(), Some(row.clone()));
        row.manifest_only = false;
        row.machine = Some("x64".into());
        row.profile.apis.insert(GfxApi::D3d11);
        row.profile.bitness = Some(Bitness::X64);
        row.scanner = 2;
        row.scanned_at = 2;
        db.scan_put(&row).unwrap();
        assert_eq!(db.scan_get("b42:s-:p-").unwrap(), Some(row));
    }
}
