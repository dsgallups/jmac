//! Reconcile (ARCHITECTURE §9.2): `prefix_ops` are the *desired* state; this applies only the
//! difference from `AppliedState` and the `OverlayManifest`, so recipes never assume a clean
//! prefix and renderer switches are safe. An unchanged op list with healthy links does no work
//! and no Wine round trip.
//!
//! - **Links** are checked first, every time: a link `wineboot -u` replaced (or that went
//!   missing or points elsewhere) is re-applied; a link whose store file changed
//!   (`TargetChanged`, a write-through) is an `Integrity` error naming the file, for the store's
//!   Repair (CCR-0R.3-2). With read-only store trees that cannot happen [M WP-0R.3].
//! - **Registry** deltas go through `OfflineHive` while no wineserver serves the prefix, else
//!   through the host's `reg_import` (`OnlineRegExe`, §9.3). A dropped registry op puts back the
//!   value of the template profile of the prefix's own revision where it writes one (§9.1 step
//!   3: AeDebug, the §11.4 `Global` native-feel defaults; `crate::profile`), so the prefix
//!   returns to its template's state; any other dropped value is deleted (Wine's default comes
//!   back).
//! - **Drives** and **user folders**: a dropped op falls back to the prefix's own policy.
//! - **Seeds** (a linked DLL's config file, `crate::seed`) are checked every time, after the
//!   links: an absent file, what the product last wrote there (`pfx/.wintomac/seeds.toml`, the
//!   seed record, which outlives a dropped op), or, where the product never wrote, the artifact's
//!   own copy gets the op's rendering, and a file the user changed is kept and reported. A dropped
//!   seed's file is removed only while it still holds what the product last wrote. A prefix
//!   seeded before the record existed adopts its applied seeds' renderings first. A record that
//!   cannot be read or saved never fails the reconcile: it is reported (`seed_record`), and while
//!   it cannot be read every seeded file found is kept and none is removed.
//! - **File edits** and **redistributables** belong to later work packages (recipes, WP-1.6/
//!   WP-4.3; redists, WP-3.1): an op list that holds one is refused before anything changes.

use crate::create::Owner;
use crate::error::PrefixError;
use crate::{drives, hive, layout, link, seed, server, userdirs};
use wtm_model::{
    DriveLetter, DrivePolicy, InstalledPrefix, PrefixOp, PrefixProcesses, RegOp, SeedFile, UnixPath,
};

/// What a reconcile did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Ops applied (new or changed).
    pub applied: usize,
    /// Ops dropped from the desired state and undone.
    pub undone: usize,
    /// Links re-applied because they were disturbed (`<arch>/<name>`).
    pub relinked: Vec<String>,
    /// Seeded config files written (their paths inside `pfx/`).
    pub seeded: Vec<String>,
    /// Seeded config files left as they are because they are the user's (paths inside `pfx/`).
    pub kept: Vec<String>,
    /// The seed record (`pfx/.wintomac/seeds.toml`) could not be read or saved: what happened and
    /// the way out, for a diagnostic. The reconcile went on regardless (`crate::seed`, "A record
    /// that cannot be read"); this alone changed nothing on disk.
    pub seed_record: Option<String>,
    /// Registry ops went through the running server (`reg_import`).
    pub online: bool,
}

impl ReconcileReport {
    /// Nothing changed.
    pub fn is_noop(&self) -> bool {
        self.applied == 0 && self.undone == 0 && self.relinked.is_empty() && self.seeded.is_empty()
    }
}

fn unsupported(op: &PrefixOp) -> Option<&'static str> {
    match op {
        PrefixOp::File(_) => Some("file edits (recipes, WP-4.3)"),
        PrefixOp::Redist(_) => Some("redistributable installs (WP-3.1)"),
        _ => None,
    }
}

/// Brings `prefix` to `desired` and writes its meta. `host` is needed only when a registry op
/// must go through a running server.
pub async fn reconcile(
    prefix: &mut InstalledPrefix,
    desired: &[PrefixOp],
    owner: &Owner<'_>,
    host: Option<&dyn PrefixProcesses>,
) -> Result<ReconcileReport, PrefixError> {
    if let Some(what) = desired.iter().find_map(unsupported) {
        return Err(PrefixError::Unsupported(format!(
            "reconcile cannot apply {what} yet"
        )));
    }
    let mut report = ReconcileReport::default();
    let pfx = prefix.pfx.as_path().to_path_buf();

    // 1. Disturbed links.
    for l in prefix.meta.overlay.links.clone() {
        match link::check(&pfx, &l) {
            link::LinkState::Healthy => {}
            link::LinkState::TargetChanged { now } => {
                return Err(PrefixError::Integrity(format!(
                    "the store file {} behind {}/{} changed (sha256 {} instead of {}); repair its \
                     artifact",
                    l.target,
                    l.arch.as_str(),
                    l.name,
                    now.map(|d| d.to_hex())
                        .unwrap_or_else(|| "unreadable".into()),
                    l.target_sha256.to_hex()
                )));
            }
            link::LinkState::Missing
            | link::LinkState::Replaced
            | link::LinkState::Retargeted(_) => {
                let spec = wtm_model::DllLink {
                    name: l.name.clone(),
                    arch: l.arch,
                    target: l.target.clone(),
                    target_sha256: Some(l.target_sha256),
                };
                link::apply(prefix, &spec)?;
                report
                    .relinked
                    .push(format!("{}/{}", l.arch.as_str(), l.name));
            }
        }
    }

    // 1b. The desired seeds, every time (a file deleted since the last launch comes back).
    let applied = prefix.meta.applied.ops.clone();
    let record = match ensure_seeds(&pfx, desired, &applied, &mut report) {
        Ok(r) => r,
        Err(e) => {
            // Record the links step 1 re-applied, so the manifest matches the disk.
            if !report.relinked.is_empty() {
                layout::write_meta(prefix)?;
            }
            return Err(e);
        }
    };

    // 2. The difference.
    let to_undo: Vec<PrefixOp> = applied
        .iter()
        .filter(|op| !desired.contains(op))
        .cloned()
        .collect();
    let to_apply: Vec<PrefixOp> = desired
        .iter()
        .filter(|op| !applied.contains(op))
        .cloned()
        .collect();
    if to_undo.is_empty() && to_apply.is_empty() {
        if !report.relinked.is_empty() {
            layout::write_meta(prefix)?;
        }
        return Ok(report);
    }

    let mut regs: Vec<RegOp> = Vec::new();
    let result = (|| -> Result<(), PrefixError> {
        // 3. Undo what is no longer desired (unless a desired op replaces it).
        for op in &to_undo {
            match op {
                PrefixOp::Link(l) => {
                    let replaced = desired.iter().any(
                        |d| matches!(d, PrefixOp::Link(n) if n.name == l.name && n.arch == l.arch),
                    );
                    if !replaced {
                        link::revert(prefix, &l.name, l.arch)?;
                    }
                }
                PrefixOp::Unlink { .. } => {}
                PrefixOp::Registry(r) => {
                    let replaced = desired.iter().any(|d| {
                        matches!(d, PrefixOp::Registry(n)
                            if n.hive == r.hive
                                && n.key.eq_ignore_ascii_case(&r.key)
                                && n.value.eq_ignore_ascii_case(&r.value))
                    });
                    if !replaced {
                        regs.push(RegOp {
                            data: profile_value(r, prefix.meta.profile_rev),
                            ..r.clone()
                        });
                    }
                }
                PrefixOp::Drive { letter, .. } => {
                    let replaced = desired
                        .iter()
                        .any(|d| matches!(d, PrefixOp::Drive { letter: l, .. } if l == letter));
                    if !replaced {
                        let policy = policy_target(&prefix.meta.drives, *letter);
                        drives::set(&pfx, *letter, policy.as_ref().map(UnixPath::as_path))?;
                    }
                }
                PrefixOp::UserDirs { .. } => {
                    if !desired
                        .iter()
                        .any(|d| matches!(d, PrefixOp::UserDirs { .. }))
                    {
                        userdirs::apply(&pfx, owner.user, owner.home, &prefix.meta.user_dirs)?;
                    }
                }
                PrefixOp::Seed(s) => {
                    let replaced = desired
                        .iter()
                        .any(|d| matches!(d, PrefixOp::Seed(n) if n.path == s.path));
                    if !replaced {
                        seed::undo(&pfx, s, &record)?;
                    }
                }
                PrefixOp::File(_) | PrefixOp::Redist(_) => {}
            }
            report.undone += 1;
        }
        // 4. Apply what is new, in the desired order.
        for op in &to_apply {
            match op {
                PrefixOp::Link(l) => {
                    link::apply(prefix, l)?;
                }
                PrefixOp::Unlink { name, arch } => {
                    link::revert(prefix, name, *arch)?;
                }
                PrefixOp::Registry(r) => regs.push(r.clone()),
                PrefixOp::Drive { letter, target } => {
                    drives::set(&pfx, *letter, target.as_ref().map(UnixPath::as_path))?;
                }
                PrefixOp::UserDirs { policy } => {
                    userdirs::apply(&pfx, owner.user, owner.home, policy)?;
                }
                // Written (or kept as the user's) in step 1b.
                PrefixOp::Seed(_) => {}
                PrefixOp::File(_) | PrefixOp::Redist(_) => {}
            }
            report.applied += 1;
        }
        Ok(())
    })();
    let result = match result {
        Ok(()) if regs.is_empty() => Ok(()),
        Ok(()) if server::server_running(&pfx) => match host {
            Some(h) => {
                let ops: Vec<PrefixOp> = regs.iter().cloned().map(PrefixOp::Registry).collect();
                report.online = true;
                h.reg_import(&prefix.meta.id, &ops)
                    .await
                    .map_err(PrefixError::from)
            }
            None => Err(PrefixError::ServerRunning(prefix.meta.id.to_string())),
        },
        Ok(()) => hive::edit_offline(&pfx, &regs, hive::now_secs()).map_err(PrefixError::from),
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => {
            prefix.meta.applied.ops = desired.to_vec();
            layout::write_meta(prefix)?;
            Ok(report)
        }
        Err(e) => {
            // Record the links that did change, so the manifest matches the disk; the applied
            // ops stay as they were, and the next reconcile retries the rest.
            layout::write_meta(prefix)?;
            Err(e)
        }
    }
}

/// Brings every desired seed's file to its rendering unless it is the user's ([`seed::ensure`]),
/// recording what was written and what was kept in `report`, and returns the seed record (step
/// 3's undo reads it). `applied`: the prefix's applied ops; their seeds say the product wrote a
/// path before, and a prefix seeded before the record existed adopts their renderings
/// ([`seed::Record::adopt`]). The record is read only when a seed is desired or applied, and
/// written only when it changed, after the files (a crash in between leaves a file that the next
/// check finds current and records), also when a seed fails. A record that cannot be read gives
/// [`seed::Record::unreadable`] and one that cannot be saved stays as it was on disk; either is
/// reported in `report.seed_record`, never an error (the module docs of `crate::seed`).
fn ensure_seeds(
    pfx: &std::path::Path,
    desired: &[PrefixOp],
    applied: &[PrefixOp],
    report: &mut ReconcileReport,
) -> Result<seed::Record, PrefixError> {
    let applied: Vec<&SeedFile> = applied
        .iter()
        .filter_map(|a| match a {
            PrefixOp::Seed(e) => Some(e),
            _ => None,
        })
        .collect();
    if applied.is_empty() && !desired.iter().any(|d| matches!(d, PrefixOp::Seed(_))) {
        return Ok(seed::Record::default());
    }
    let mut record = match seed::Record::load(pfx) {
        Ok(r) => r,
        Err(e) => {
            report.seed_record = Some(format!(
                "the seed record cannot be read ({e}); until {} is removed (the next launch then \
                 rebuilds it from the applied seeds) or the prefix is reset, every seeded config \
                 file found is kept as the user's and a dropped seed's file stays",
                pfx.join(seed::RECORD).display()
            ));
            seed::Record::unreadable()
        }
    };
    let before = record.clone();
    record.adopt(&applied);
    let mut each = || -> Result<(), PrefixError> {
        for op in desired {
            let PrefixOp::Seed(s) = op else { continue };
            match seed::ensure(pfx, s, &applied, &mut record)? {
                seed::Seeded::Wrote => report.seeded.push(s.path.to_string()),
                seed::Seeded::Current => {}
                seed::Seeded::Kept => report.kept.push(s.path.to_string()),
            }
        }
        Ok(())
    };
    let result = each();
    if record != before
        && let Err(e) = record.save(pfx)
    {
        report.seed_record = Some(format!(
            "the seed record could not be saved ({e}); it stays as it was, and a seeded config \
             file the product wrote just now is recorded by a later launch that finds it \
             unchanged"
        ));
    }
    result.map(|()| record)
}

/// The value the profile of the prefix's own revision (`rev`, `PrefixMeta.profile_rev`) writes for
/// `r`'s hive, key and value name (`None`: the profile writes none, or deletes it), which a
/// dropped op returns to (M4 WP-4.7 task 10: a r1 prefix gets r1's value back, not r3's).
fn profile_value(r: &RegOp, rev: u32) -> Option<wtm_model::RegData> {
    crate::profile::value_at(rev, r)
}

/// The target the prefix's own drive policy gives `letter`.
fn policy_target(policy: &DrivePolicy, letter: DriveLetter) -> Option<UnixPath> {
    match policy {
        DrivePolicy::Open if letter == DriveLetter::Z => UnixPath::new("/").ok(),
        DrivePolicy::Open => None,
        DrivePolicy::Scoped { map } => map
            .iter()
            .find(|m| m.letter == letter)
            .map(|m| m.target.clone()),
    }
}

#[cfg(test)]
mod tests;
