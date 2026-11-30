//! Prefix health: a damaged registry hive, and what to offer for it (ARCHITECTURE §7.6 "Prefix
//! hive unreadable after power loss", §9.5).
//!
//! - [`quick_check`] is cheap enough for every launch: each hive that exists must start with
//!   Wine's header and end with a newline. A power-loss truncation or a zero-filled tail fails it;
//!   Wine writes a hive to a temp file and renames it, so a live server never leaves one half
//!   written.
//! - [`check`] parses every hive ([`crate::hive::check_hives`]): what reconcile's offline edits
//!   and `prefix doctor`-style checks rely on.
//! - [`offer`] picks the snapshot to restore: `last-good` when its hives pass [`quick_check`],
//!   else the newest timestamped snapshot that does. With none, the offer is "Reset prefix (keep
//!   saves)", or what stands in for it where a reset is refused (the Steam client's `repair` or
//!   `rebuild`, a new export). Nothing is ever deleted or restored automatically (§7.6).

use crate::error::PrefixError;
use crate::hive::{self, HEADER, HiveError};
use crate::layout::PFX;
use crate::snapshot;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;
use wtm_model::{Hive, InstalledPrefix};

/// The snapshot a damaged prefix can go back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreOffer {
    /// `last-good` or a timestamped id.
    pub snapshot: String,
    /// Unix seconds.
    pub created: u64,
    pub last_good: bool,
}

/// The damage, naming the hive's last line (read only on this failure path; 1 for an empty
/// file).
fn damaged(file: &Path, reason: &str) -> HiveError {
    let lines = std::fs::read(file)
        .map(|b| b.split(|c| *c == b'\n').count())
        .unwrap_or(1)
        .max(1);
    HiveError::Parse {
        file: file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        line: lines,
        reason: reason.to_owned(),
    }
}

/// The cheap check of every hive of the prefix tree `pfx` (see the module docs). A missing hive
/// is not damage here: Wine makes a fresh one.
pub fn quick_check(pfx: &Path) -> Result<(), HiveError> {
    for h in [Hive::System, Hive::User, Hive::UserDefault] {
        let p = hive::hive_path(pfx, h);
        let mut f = match std::fs::File::open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(HiveError::Io(format!("open {}: {e}", p.display()))),
        };
        let io = |e: std::io::Error| HiveError::Io(format!("read {}: {e}", p.display()));
        let len = f.metadata().map_err(io)?.len();
        let mut head = vec![0u8; HEADER.len()];
        if len <= HEADER.len() as u64 || f.read_exact(&mut head).is_err() {
            return Err(damaged(&p, "empty or truncated (no header)"));
        }
        if head != HEADER.as_bytes() {
            return Err(damaged(&p, "not a Wine registry file (bad header)"));
        }
        let mut last = [0u8; 1];
        f.seek(SeekFrom::End(-1)).map_err(io)?;
        f.read_exact(&mut last).map_err(io)?;
        if last[0] != b'\n' {
            return Err(damaged(&p, "truncated (no final newline)"));
        }
    }
    Ok(())
}

/// Parses every hive of the prefix tree `pfx`.
pub fn check(pfx: &Path) -> Result<(), HiveError> {
    quick_check(pfx)?;
    hive::check_hives(pfx)
}

/// The snapshot to offer for a damaged `prefix` (see the module docs), if any.
pub fn offer(prefix: &InstalledPrefix) -> Result<Option<RestoreOffer>, PrefixError> {
    let snaps = snapshot::list(prefix)?;
    let base = prefix.dir.as_path().join(crate::layout::SNAPSHOTS);
    let sound = |id: &str| quick_check(&base.join(id).join(PFX)).is_ok();
    let pick = snaps
        .iter()
        .find(|s| s.last_good && sound(&s.id))
        .or_else(|| snaps.iter().find(|s| !s.last_good && sound(&s.id)));
    Ok(pick.map(|s| RestoreOffer {
        snapshot: s.id.clone(),
        created: s.created,
        last_good: s.last_good,
    }))
}

/// `err` (a hive of `prefix` does not parse) with the restore offer attached.
pub fn damaged_prefix(prefix: &InstalledPrefix, err: HiveError) -> PrefixError {
    let offer = offer(prefix).ok().flatten();
    PrefixError::Damaged {
        prefix: prefix.meta.id.clone(),
        error: err,
        offer,
    }
}

/// [`quick_check`] of `prefix`, as a [`PrefixError::Damaged`] with its offer.
pub fn require_sound(prefix: &InstalledPrefix) -> Result<(), PrefixError> {
    quick_check(prefix.pfx.as_path()).map_err(|e| match e {
        HiveError::Parse { .. } => damaged_prefix(prefix, e),
        other => PrefixError::Hive(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout;
    use wtm_model::{CoreError, ErrorKind, PrefixRole, SyncMode, UnixPath};
    use wtm_testkit::fixtures;

    const SYSTEM: &str = include_str!("../fixtures/hives/system.reg");

    fn prefix(d: &Path) -> InstalledPrefix {
        let rt = fixtures::sikarugir(d);
        let meta = fixtures::prefix_meta(
            wtm_model::PrefixId::game("red-eclipse-2", "67e29fb3").unwrap(),
            PrefixRole::Scratch,
            &rt,
            SyncMode::Msync,
        );
        let p = InstalledPrefix::at(meta, UnixPath::new(d.join("p")).unwrap());
        std::fs::create_dir_all(p.pfx.as_path()).unwrap();
        for h in ["system.reg", "user.reg", "userdef.reg"] {
            std::fs::write(p.pfx.as_path().join(h), SYSTEM).unwrap();
        }
        layout::write_meta(&p).unwrap();
        p
    }

    /// The truncated-hive fixture (a power loss mid-write of the real `system.reg`): the launch
    /// check and the full parse both catch it, and the offer is `last-good`, else the newest
    /// sound snapshot, else none (reset). The error reaches the core as `Integrity` with the
    /// command that restores it.
    #[test]
    fn a_truncated_hive_is_damage_with_a_restore_offer() {
        let d = tempfile::tempdir().unwrap();
        let p = prefix(d.path());
        quick_check(p.pfx.as_path()).unwrap();
        check(p.pfx.as_path()).unwrap();
        assert_eq!(offer(&p).unwrap(), None);
        snapshot::take(&p, None, 1_000).unwrap();
        let cut = &SYSTEM.as_bytes()[..SYSTEM.len() / 2 + 7];
        assert_ne!(cut.last(), Some(&b'\n'));
        std::fs::write(p.pfx.as_path().join("system.reg"), cut).unwrap();
        assert!(matches!(
            quick_check(p.pfx.as_path()),
            Err(HiveError::Parse { ref file, .. }) if file == "system.reg"
        ));
        assert!(check(p.pfx.as_path()).is_err());
        let e = require_sound(&p).unwrap_err();
        let PrefixError::Damaged { offer: Some(o), .. } = e.clone() else {
            panic!("{e:?}")
        };
        assert!(!o.last_good);
        assert_eq!(o.created, 1_000);
        let core = CoreError::from(e);
        assert_eq!(core.kind, ErrorKind::Integrity);
        let detail = core.detail.unwrap();
        assert!(
            detail.contains(&format!(
                "jmac prefix rollback {} {}",
                p.meta.id, o.snapshot
            )),
            "{detail}"
        );
        // A damaged snapshot is never offered; last-good wins when it is sound.
        let lg_dir = p.dir.as_path().join(".snapshots/last-good");
        fsops_clone(p.pfx.as_path(), &lg_dir);
        layout::write_meta_at(&lg_dir, &p.meta).unwrap();
        assert_eq!(offer(&p).unwrap().unwrap().snapshot, o.snapshot);
        std::fs::write(lg_dir.join("pfx/system.reg"), SYSTEM).unwrap();
        assert!(offer(&p).unwrap().unwrap().last_good);
        // Other kinds of damage: empty, zero-filled, not a hive.
        for bad in [&b""[..], &[0u8; 64][..], b"REGEDIT4\n\n"] {
            std::fs::write(p.pfx.as_path().join("user.reg"), bad).unwrap();
            assert!(quick_check(p.pfx.as_path()).is_err(), "{bad:?}");
        }
        // With no snapshot at all, the offer is a reset.
        let d2 = tempfile::tempdir().unwrap();
        let q = prefix(d2.path());
        std::fs::write(
            q.pfx.as_path().join("user.reg"),
            "WINE REGISTRY Version 2\n[a",
        )
        .unwrap();
        let core = CoreError::from(require_sound(&q).unwrap_err());
        assert!(
            core.detail
                .unwrap()
                .contains(&format!("jmac prefix reset {} --keep-saves", q.meta.id))
        );
    }

    fn fsops_clone(src: &Path, dst_dir: &Path) {
        crate::fsops::clone_tree(src, &dst_dir.join(PFX)).unwrap();
    }
}
