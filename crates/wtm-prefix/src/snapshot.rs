//! Snapshots and rollback (ARCHITECTURE §9.5).
//!
//! - A snapshot is `<dir>/.snapshots/<id>/` with an APFS clone of `pfx/` and a copy of
//!   `wintomac-prefix.toml`, written last (its commit marker): the meta records the overlay
//!   manifest and applied ops that match that `pfx/`. Ids are UTC times (`20261101T120000Z`),
//!   plus `last-good`.
//! - Retention keeps the newest 3 timestamped snapshots; `last-good` is outside it.
//! - **Last good** ([`refresh_last_good`]): after a game's first successful session, then at most
//!   once a week ([`LAST_GOOD_REFRESH`]), the next launch clones the prefix into
//!   `.snapshots/last-good` (§9.5; the core reads the session from the journal, with the server
//!   gone). The new clone is committed beside the old one and swapped in,
//!   so a crash never leaves the prefix without its last good state. Each snapshot records when it
//!   was taken in `.taken` (unix seconds), which is what the weekly rule reads.
//! - Rollback clones the snapshot, swaps it with the live `pfx/` (`RENAME_SWAP`, see
//!   [`crate::fsops::swap_dirs`]) and restores the snapshot's meta; the state it replaced becomes a
//!   new snapshot, so a rollback can itself be undone. All of it under the server being down.
//! - **Crash safety.** Before the swap, rollback writes a journal (`<dir>/.rollback.toml`: the
//!   metas before and after, the undo snapshot's id) and puts a marker file ([`SWAPPED`]) into the
//!   staged tree, so the marker is in the live `pfx/` exactly when the swap happened. A reader
//!   ([`crate::layout::load`]) then takes the journal's "after" meta, so `pfx/` and its meta
//!   always match; [`recover`] (run under the prefix lock by the next rollback or snapshot)
//!   finishes the rollback when the swap happened and discards it when it did not.

use crate::error::PrefixError;
use crate::layout::{self, PFX, SNAPSHOTS};
use crate::{fsops, server};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use wtm_model::{InstalledPrefix, PrefixMeta};

/// Timestamped snapshots kept per prefix (§9.5).
pub const KEEP: usize = 3;
/// The snapshot taken after a game's first good session (§9.5).
pub const LAST_GOOD: &str = "last-good";
/// `last-good` is refreshed at most this often (seconds; §9.5 "at most weekly").
pub const LAST_GOOD_REFRESH: u64 = 7 * 86_400;
/// When a snapshot was taken (unix seconds), inside its directory.
pub const TAKEN: &str = ".taken";
/// Where a named snapshot is staged before it replaces the old one.
const NEW_SUFFIX: &str = ".new";
/// The rollback journal in the prefix directory.
pub const JOURNAL: &str = ".rollback.toml";
/// The marker the staged tree carries into the live `pfx/` with the swap.
pub const SWAPPED: &str = ".wintomac-rollback";
/// Where rollback stages the snapshot's clone.
const STAGED: &str = ".pfx-rollback";

/// A rollback in progress (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Journal {
    snapshot: String,
    undo: String,
    before: PrefixMeta,
    after: PrefixMeta,
}

fn read_journal(dir: &Path) -> Result<Option<Journal>, PrefixError> {
    let p = dir.join(JOURNAL);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(PrefixError::io("read", &p, e)),
    };
    toml::from_str(&text)
        .map(Some)
        .map_err(|e| PrefixError::Integrity(format!("{} does not parse: {e}", p.display())))
}

/// The meta that matches the live `pfx/` of the prefix at `dir` while a rollback there is
/// unfinished and its swap happened (`None` otherwise): what [`crate::layout::load`] reports.
pub fn pending_meta(dir: &Path) -> Result<Option<PrefixMeta>, PrefixError> {
    if !dir.join(JOURNAL).is_file() || !dir.join(PFX).join(SWAPPED).is_file() {
        return Ok(None);
    }
    Ok(read_journal(dir)?.map(|j| j.after))
}

/// Settles an interrupted rollback of the prefix at `dir`: finished when its swap happened,
/// discarded when it did not. Call it under the prefix lock. `true` when there was one.
pub fn recover(dir: &Path) -> Result<bool, PrefixError> {
    let Some(j) = read_journal(dir)? else {
        return Ok(false);
    };
    if dir.join(PFX).join(SWAPPED).is_file() {
        finish(dir, &j)?;
    } else {
        fsops::remove_tree(&dir.join(STAGED))?;
        remove_file(&dir.join(JOURNAL))?;
    }
    Ok(true)
}

fn remove_file(p: &Path) -> Result<(), PrefixError> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(PrefixError::io("remove", p, e)),
        _ => Ok(()),
    }
}

/// The steps after the swap; each can run again after a crash.
fn finish(dir: &Path, j: &Journal) -> Result<(), PrefixError> {
    let staged = dir.join(STAGED);
    let undo_dir = dir.join(SNAPSHOTS).join(&j.undo);
    let undo_pfx = undo_dir.join(PFX);
    // The replaced state becomes the undo snapshot.
    if staged.is_dir() && !undo_pfx.exists() {
        std::fs::create_dir_all(&undo_dir).map_err(|e| PrefixError::io("mkdir", &undo_dir, e))?;
        std::fs::rename(&staged, &undo_pfx).map_err(|e| PrefixError::io("rename", &staged, e))?;
    }
    if undo_pfx.is_dir() {
        layout::write_meta_at(&undo_dir, &j.before)?;
    }
    // The live meta, unless something wrote a newer one since (it read the "after" meta).
    if layout::read_meta(dir)?.is_some_and(|m| strip_schema(m) == strip_schema(j.before.clone())) {
        layout::write_meta_at(dir, &j.after)?;
    }
    remove_file(&dir.join(PFX).join(SWAPPED))?;
    remove_file(&dir.join(JOURNAL))
}

fn strip_schema(mut m: PrefixMeta) -> PrefixMeta {
    m.schema = 0;
    m
}

/// One snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotInfo {
    pub id: String,
    /// Unix seconds (from the id; `last-good` uses its marker's mtime).
    pub created: u64,
    /// Logical size of its `pfx/`.
    pub size: u64,
    pub last_good: bool,
}

fn snapshots_dir(prefix: &InstalledPrefix) -> PathBuf {
    prefix.dir.as_path().join(SNAPSHOTS)
}

/// `20261101T120000Z` for unix seconds.
pub fn stamp(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(i64::try_from(days).unwrap_or(0));
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Unix seconds of a `stamp` id (`None` for anything else).
pub fn parse_stamp(id: &str) -> Option<u64> {
    let b = id.as_bytes();
    if b.len() < 16 || b[8] != b'T' || b[15] != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| id.get(r)?.parse::<u64>().ok();
    let (y, m, d) = (num(0..4)?, num(4..6)?, num(6..8)?);
    let (hh, mm, ss) = (num(9..11)?, num(11..13)?, num(13..15)?);
    let days = days_from_civil(
        i64::try_from(y).ok()?,
        u32::try_from(m).ok()?,
        u32::try_from(d).ok()?,
    );
    Some(u64::try_from(days).ok()? * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// Howard Hinnant's civil-from-days.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let m = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn require_server_down(prefix: &InstalledPrefix) -> Result<(), PrefixError> {
    if server::server_running(prefix.pfx.as_path()) {
        return Err(PrefixError::ServerRunning(prefix.meta.id.to_string()));
    }
    Ok(())
}

/// A fresh id for `now` that does not exist yet (`…Z`, `…Z-2`, …).
fn fresh_id(dir: &Path, now: u64) -> String {
    let base = stamp(now);
    let mut id = base.clone();
    let mut n = 2;
    while dir.join(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// Snapshots the prefix as `id` (`None` = a timestamp for `now`), then applies retention. A
/// named snapshot that exists (`last-good`) is replaced only once the new one is committed.
pub fn take(prefix: &InstalledPrefix, id: Option<&str>, now: u64) -> Result<String, PrefixError> {
    require_server_down(prefix)?;
    recover(prefix.dir.as_path())?;
    let dir = snapshots_dir(prefix);
    let id = match id {
        Some(i) => i.to_owned(),
        None => fresh_id(&dir, now),
    };
    if id.is_empty() || id.starts_with('.') || id.contains('/') {
        return Err(PrefixError::InvalidInput(format!("bad snapshot id {id:?}")));
    }
    let target = dir.join(&id);
    let staged = dir.join(format!(".{id}{NEW_SUFFIX}"));
    fsops::remove_tree(&staged)?;
    fsops::clone_tree(prefix.pfx.as_path(), &staged.join(PFX))?;
    std::fs::write(staged.join(TAKEN), now.to_string())
        .map_err(|e| PrefixError::io("write", &staged.join(TAKEN), e))?;
    layout::write_meta_at(&staged, &prefix.meta)?;
    if target.is_dir() {
        // One atomic exchange: either the old or the new snapshot is there, never neither.
        fsops::swap_dirs(&target, &staged)?;
        fsops::remove_tree(&staged)?;
    } else {
        fsops::remove_tree(&target)?;
        std::fs::rename(&staged, &target).map_err(|e| PrefixError::io("rename", &staged, e))?;
    }
    prune(prefix)?;
    Ok(id)
}

/// When the snapshot in `snap_dir` was taken: its [`TAKEN`] file, else its id's time, else its
/// marker's mtime.
fn taken_at(snap_dir: &Path, id: &str) -> Option<u64> {
    std::fs::read_to_string(snap_dir.join(TAKEN))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .or_else(|| parse_stamp(id))
        .or_else(|| {
            std::fs::metadata(snap_dir.join(layout::MARKER))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
        })
}

/// The prefix's `last-good` snapshot, if it has one.
pub fn last_good(prefix: &InstalledPrefix) -> Result<Option<SnapshotInfo>, PrefixError> {
    Ok(list(prefix)?.into_iter().find(|s| s.last_good))
}

/// When the prefix's `last-good` was taken (unix seconds, 0 when unknown), if it has one. One
/// small read, with no walk of the tree, so a launch can afford it.
pub fn last_good_taken(prefix: &InstalledPrefix) -> Option<u64> {
    let dir = snapshots_dir(prefix).join(LAST_GOOD);
    dir.join(layout::MARKER)
        .is_file()
        .then(|| taken_at(&dir, LAST_GOOD).unwrap_or(0))
}

/// What [`refresh_last_good`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastGood {
    /// `last-good` was taken now (the first good session, or the old one was a week old).
    Taken,
    /// The one there is younger than [`LAST_GOOD_REFRESH`]: kept (its age in seconds).
    Fresh { age: u64 },
}

/// After a successful session (§9.5, §10.5): takes `last-good` when the prefix has none or its
/// `last-good` is at least [`LAST_GOOD_REFRESH`] old at `now`. The server must be down.
///
/// A prefix whose hives fail [`crate::health::quick_check`] is never kept as "last good"
/// (`PrefixError::Damaged`).
pub fn refresh_last_good(prefix: &InstalledPrefix, now: u64) -> Result<LastGood, PrefixError> {
    require_server_down(prefix)?;
    crate::health::require_sound(prefix)?;
    if let Some(taken) = last_good_taken(prefix) {
        let age = now.saturating_sub(taken);
        if age < LAST_GOOD_REFRESH {
            return Ok(LastGood::Fresh { age });
        }
    }
    take(prefix, Some(LAST_GOOD), now)?;
    Ok(LastGood::Taken)
}

/// The committed snapshots, newest first (`last-good` last).
pub fn list(prefix: &InstalledPrefix) -> Result<Vec<SnapshotInfo>, PrefixError> {
    let dir = snapshots_dir(prefix);
    let rd = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(PrefixError::io("read", &dir, e)),
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        let p = e.path();
        if id.starts_with('.') || !p.join(layout::MARKER).is_file() {
            continue;
        }
        let last_good = id == LAST_GOOD;
        let created = taken_at(&p, &id);
        if !last_good && parse_stamp(&id).is_none() {
            continue;
        }
        out.push(SnapshotInfo {
            size: fsops::tree_size(&p.join(PFX)),
            created: created.unwrap_or(0),
            last_good,
            id,
        });
    }
    out.sort_by(|a, b| {
        a.last_good
            .cmp(&b.last_good)
            .then(b.created.cmp(&a.created))
            .then(b.id.cmp(&a.id))
    });
    Ok(out)
}

/// Keeps the newest [`KEEP`] timestamped snapshots; removes unmarked leftovers and the staging
/// directories (`.<id>.new`, a reset's `.reset-*`) an interrupted job left.
pub fn prune(prefix: &InstalledPrefix) -> Result<(), PrefixError> {
    let dir = snapshots_dir(prefix);
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let hidden = e.file_name().to_string_lossy().starts_with('.');
            if hidden || !e.path().join(layout::MARKER).is_file() {
                fsops::remove_tree(&e.path())?;
            }
        }
    }
    let stamped: Vec<SnapshotInfo> = list(prefix)?.into_iter().filter(|s| !s.last_good).collect();
    for s in stamped.iter().skip(KEEP) {
        fsops::remove_tree(&dir.join(&s.id))?;
    }
    Ok(())
}

/// Removes the committed snapshot `id` of `prefix` (M4 contracts C14): what `storage purge`
/// (WP-4.10) uses to delete every snapshot but `last-good`, which [`prune`] (it keeps [`KEEP`])
/// cannot. `last-good` is refused (`InvalidInput`): it is what "Restore last good" (§9.5) and a
/// damaged registry's offer (§7.6) roll back to. An id that names no committed snapshot (a
/// staging or hidden directory, a path, an unknown id) is `NotFound`, and nothing is removed.
/// The marker goes first, so an interrupted removal leaves an unmarked leftover that [`prune`]
/// deletes. The caller holds the prefix lock (WP-4.10's purge: under the prefix flock, skipped
/// while a session runs).
pub fn remove(prefix: &InstalledPrefix, id: &str) -> Result<(), PrefixError> {
    if id == LAST_GOOD {
        return Err(PrefixError::InvalidInput(format!(
            "{LAST_GOOD} of {} is kept: restore it, or delete the prefix",
            prefix.meta.id
        )));
    }
    let known = list(prefix)?
        .into_iter()
        .any(|s| !s.last_good && s.id == id);
    if !known {
        return Err(PrefixError::NotFound(format!(
            "prefix {} has no snapshot {id}",
            prefix.meta.id
        )));
    }
    let dir = snapshots_dir(prefix).join(id);
    let marker = dir.join(layout::MARKER);
    std::fs::remove_file(&marker).map_err(|e| PrefixError::io("remove", &marker, e))?;
    fsops::remove_tree(&dir)
}

/// Rolls the prefix back to snapshot `id`; returns the prefix as it now is and the id of the
/// snapshot holding the state it replaced.
pub fn rollback(
    prefix: &InstalledPrefix,
    id: &str,
    now: u64,
) -> Result<(InstalledPrefix, String), PrefixError> {
    require_server_down(prefix)?;
    recover(prefix.dir.as_path())?;
    let dir = snapshots_dir(prefix);
    let snap = dir.join(id);
    let snap_meta = layout::read_meta(&snap)?
        .ok_or_else(|| PrefixError::NotFound(format!("no snapshot {id} of {}", prefix.meta.id)))?;
    if snap_meta.id != prefix.meta.id {
        return Err(PrefixError::Integrity(format!(
            "snapshot {id} belongs to {}, not {}",
            snap_meta.id, prefix.meta.id
        )));
    }
    let j = stage(prefix, id, snap_meta, now)?;
    fsops::swap_dirs(prefix.pfx.as_path(), &prefix.dir.as_path().join(STAGED))?;
    // The staged directory now holds the replaced state: it becomes the undo snapshot.
    finish(prefix.dir.as_path(), &j)?;
    let mut now_prefix = prefix.clone();
    now_prefix.meta = j.after;
    prune(&now_prefix)?;
    Ok((now_prefix, j.undo))
}

/// The steps before the swap: the snapshot's clone (with the [`SWAPPED`] marker), then the
/// journal. A crash in here leaves the live prefix as it was.
fn stage(
    prefix: &InstalledPrefix,
    id: &str,
    after: PrefixMeta,
    now: u64,
) -> Result<Journal, PrefixError> {
    let dir = prefix.dir.as_path();
    let staged = dir.join(STAGED);
    fsops::remove_tree(&staged)?;
    fsops::clone_tree(&snapshots_dir(prefix).join(id).join(PFX), &staged)?;
    std::fs::write(staged.join(SWAPPED), b"")
        .map_err(|e| PrefixError::io("write", &staged.join(SWAPPED), e))?;
    let j = Journal {
        snapshot: id.to_owned(),
        undo: fresh_id(&snapshots_dir(prefix), now),
        before: prefix.meta.clone(),
        after,
    };
    let text =
        toml::to_string(&j).map_err(|e| PrefixError::Io(format!("serialise the journal: {e}")))?;
    fsops::write_atomic(&dir.join(JOURNAL), text.as_bytes())?;
    Ok(j)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{PrefixRole, SyncMode, UnixPath};
    use wtm_testkit::fixtures;

    fn prefix(d: &Path) -> InstalledPrefix {
        let rt = fixtures::sikarugir(d);
        let meta = fixtures::prefix_meta(
            wtm_model::PrefixId::scratch("s", "67e29fb3").unwrap(),
            PrefixRole::Scratch,
            &rt,
            SyncMode::Msync,
        );
        let p = InstalledPrefix::at(meta, UnixPath::new(d.join("p")).unwrap());
        std::fs::create_dir_all(p.pfx.as_path().join("drive_c")).unwrap();
        std::fs::write(p.pfx.as_path().join("drive_c/save"), "v1").unwrap();
        layout::write_meta(&p).unwrap();
        p
    }

    /// M4 contracts C14: `last-good` is never removed; the rest waits for WP-4.7.
    #[test]
    fn snapshot_remove_keeps_last_good_and_removes_the_rest() {
        let d = tempfile::tempdir().unwrap();
        let p = prefix(d.path());
        let id = take(&p, None, 1_000).unwrap();
        let other = take(&p, None, 2_000).unwrap();
        take(&p, Some(LAST_GOOD), 1_001).unwrap();
        assert!(matches!(
            remove(&p, LAST_GOOD),
            Err(PrefixError::InvalidInput(_))
        ));
        for bad in ["nope", "../pfx", ".rollback.toml", ""] {
            assert!(
                matches!(remove(&p, bad), Err(PrefixError::NotFound(_))),
                "{bad}"
            );
        }
        assert_eq!(list(&p).unwrap().len(), 3);
        remove(&p, &id).unwrap();
        let left: Vec<String> = list(&p).unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(left, [other.clone(), LAST_GOOD.to_owned()]);
        assert!(!snapshots_dir(&p).join(&id).exists());
        assert!(matches!(remove(&p, &id), Err(PrefixError::NotFound(_))));
        remove(&p, &other).unwrap();
        assert_eq!(list(&p).unwrap().len(), 1, "last-good stays");
    }

    #[test]
    fn stamps_round_trip() {
        assert_eq!(stamp(0), "19700101T000000Z");
        assert_eq!(stamp(1_793_578_287), "20261102T001127Z");
        for s in [0, 951_782_400, 1_793_578_287, 4_102_444_799] {
            assert_eq!(parse_stamp(&stamp(s)), Some(s));
        }
        assert_eq!(parse_stamp("20261102T001127Z-2"), Some(1_793_578_287));
        assert_eq!(parse_stamp("last-good"), None);
    }

    #[test]
    fn rollback_restores_files_and_meta_and_can_be_undone() {
        let d = tempfile::tempdir().unwrap();
        let p = prefix(d.path());
        let s1 = take(&p, None, 1_000).unwrap();
        // Change the prefix: files and meta.
        std::fs::write(p.pfx.as_path().join("drive_c/save"), "v2").unwrap();
        let mut p2 = p.clone();
        p2.meta.profile_rev = 99;
        layout::write_meta(&p2).unwrap();
        let (back, undo) = rollback(&p2, &s1, 2_000).unwrap();
        assert_eq!(
            std::fs::read_to_string(back.pfx.as_path().join("drive_c/save")).unwrap(),
            "v1"
        );
        assert_eq!(back.meta.profile_rev, p.meta.profile_rev);
        assert_eq!(layout::load(p.dir.as_path()).unwrap().meta, back.meta);
        // The snapshot itself is still there, and the replaced state became one.
        let ids: Vec<String> = list(&back).unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, [undo.clone(), s1.clone()]);
        let (again, _) = rollback(&back, &undo, 3_000).unwrap();
        assert_eq!(
            std::fs::read_to_string(again.pfx.as_path().join("drive_c/save")).unwrap(),
            "v2"
        );
        assert_eq!(again.meta.profile_rev, 99);
        assert!(matches!(
            rollback(&again, "nope", 4_000),
            Err(PrefixError::NotFound(_))
        ));
    }

    /// A rollback that stopped right after its swap: readers already see the snapshot's meta,
    /// and recovery finishes it (undo snapshot, live meta, journal and marker gone).
    #[test]
    fn a_rollback_interrupted_after_its_swap_is_finished() {
        let d = tempfile::tempdir().unwrap();
        let p = prefix(d.path());
        let s1 = take(&p, None, 1_000).unwrap();
        std::fs::write(p.pfx.as_path().join("drive_c/save"), "v2").unwrap();
        let mut p2 = p.clone();
        p2.meta.profile_rev = 99;
        layout::write_meta(&p2).unwrap();
        let dir = p2.dir.as_path();
        let j = stage(&p2, &s1, p.meta.clone(), 2_000).unwrap();
        fsops::swap_dirs(p2.pfx.as_path(), &dir.join(STAGED)).unwrap();
        // "Crash" here: the files are the snapshot's, the marker says so, and so does `load`.
        assert_eq!(
            std::fs::read_to_string(p2.pfx.as_path().join("drive_c/save")).unwrap(),
            "v1"
        );
        assert_eq!(layout::read_meta(dir).unwrap().unwrap().profile_rev, 99);
        assert_eq!(layout::load(dir).unwrap().meta, p.meta);
        assert!(recover(dir).unwrap());
        assert_eq!(layout::read_meta(dir).unwrap().unwrap(), p.meta);
        assert!(!dir.join(JOURNAL).exists());
        assert!(!p2.pfx.as_path().join(SWAPPED).exists());
        assert!(!dir.join(STAGED).exists());
        let undo = layout::load(&dir.join(SNAPSHOTS).join(&j.undo)).unwrap();
        assert_eq!(undo.meta.profile_rev, 99);
        assert_eq!(
            std::fs::read_to_string(undo.pfx.as_path().join("drive_c/save")).unwrap(),
            "v2"
        );
        assert!(!recover(dir).unwrap(), "nothing left to recover");
    }

    /// A rollback that stopped before its swap changed nothing; recovery discards it.
    #[test]
    fn a_rollback_interrupted_before_its_swap_is_discarded() {
        let d = tempfile::tempdir().unwrap();
        let p = prefix(d.path());
        let s1 = take(&p, None, 1_000).unwrap();
        std::fs::write(p.pfx.as_path().join("drive_c/save"), "v2").unwrap();
        let dir = p.dir.as_path();
        let mut after = p.meta.clone();
        after.profile_rev = 7;
        stage(&p, &s1, after, 2_000).unwrap();
        assert_eq!(layout::load(dir).unwrap().meta, p.meta);
        assert!(recover(dir).unwrap());
        assert!(!dir.join(JOURNAL).exists());
        assert!(!dir.join(STAGED).exists());
        assert_eq!(layout::read_meta(dir).unwrap().unwrap(), p.meta);
        assert_eq!(
            std::fs::read_to_string(p.pfx.as_path().join("drive_c/save")).unwrap(),
            "v2"
        );
        assert_eq!(list(&p).unwrap().len(), 1, "no undo snapshot");
    }

    /// `last-good` after the first good session, then at most weekly; a refresh replaces the old
    /// one only once the new clone is committed, and it stays outside the retention of 3.
    #[test]
    fn last_good_is_taken_once_then_refreshed_weekly() {
        let d = tempfile::tempdir().unwrap();
        let p = prefix(d.path());
        let day = 86_400;
        assert_eq!(refresh_last_good(&p, 10 * day).unwrap(), LastGood::Taken);
        let lg = last_good(&p).unwrap().unwrap();
        assert_eq!(lg.created, 10 * day);
        assert_eq!(lg.id, LAST_GOOD);
        std::fs::write(p.pfx.as_path().join("drive_c/save"), "v2").unwrap();
        assert_eq!(
            refresh_last_good(&p, 16 * day).unwrap(),
            LastGood::Fresh { age: 6 * day }
        );
        let snap_save = p
            .dir
            .as_path()
            .join(".snapshots/last-good/pfx/drive_c/save");
        assert_eq!(std::fs::read_to_string(&snap_save).unwrap(), "v1");
        assert_eq!(refresh_last_good(&p, 17 * day).unwrap(), LastGood::Taken);
        assert_eq!(std::fs::read_to_string(&snap_save).unwrap(), "v2");
        assert_eq!(last_good(&p).unwrap().unwrap().created, 17 * day);
        // No staging directory is left, and timestamped snapshots do not push it out.
        for t in 1..=5 {
            take(&p, None, 20 * day + t).unwrap();
        }
        let ids: Vec<String> = list(&p).unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), KEEP + 1, "{ids:?}");
        assert!(ids.iter().any(|i| i == LAST_GOOD));
        let hidden = std::fs::read_dir(p.dir.as_path().join(".snapshots"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with('.'))
            .count();
        assert_eq!(hidden, 0);
        // A staging leftover from a crash is pruned.
        std::fs::create_dir_all(p.dir.as_path().join(".snapshots/.last-good.new/pfx")).unwrap();
        prune(&p).unwrap();
        assert!(!p.dir.as_path().join(".snapshots/.last-good.new").exists());
        assert!(matches!(
            take(&p, Some(".x"), 1),
            Err(PrefixError::InvalidInput(_))
        ));
    }

    #[test]
    fn retention_keeps_three_plus_last_good() {
        let d = tempfile::tempdir().unwrap();
        let p = prefix(d.path());
        take(&p, Some(LAST_GOOD), 1).unwrap();
        for t in 1..=5 {
            take(&p, None, t * 100).unwrap();
        }
        // Same second twice gets a suffix.
        take(&p, None, 500).unwrap();
        let l = list(&p).unwrap();
        let ids: Vec<&str> = l.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids.len(), KEEP + 1, "{ids:?}");
        assert_eq!(ids.last(), Some(&LAST_GOOD));
        assert!(l[0].created >= l[1].created);
        assert!(l.iter().all(|s| s.size == 2));
        // An unmarked leftover is pruned.
        std::fs::create_dir_all(p.dir.as_path().join(".snapshots/19990101T000000Z/pfx")).unwrap();
        prune(&p).unwrap();
        assert!(!p.dir.as_path().join(".snapshots/19990101T000000Z").exists());
    }
}
