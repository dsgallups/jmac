//! `MigratePrefix` with `InPlaceUpgrade` (ARCHITECTURE §8.5, MILESTONES WP-1.2 task 7):
//!
//! 1. take a snapshot (the server must be down);
//! 2. `wineboot -u` under the new runtime (the prefix is attached bound to it), 180 s deadline,
//!    then the server is ended;
//! 3. the runtime-path fixup, then the prefix's ops are re-applied (`reconcile`, which also
//!    re-links anything the update replaced and checks every link target's sha256);
//! 4. a canary probe (`hello64`) in a throwaway clone;
//! 5. commit (the meta names the new runtime) or roll back to the snapshot. The rollback starts
//!    from the meta of what the failed upgrade left (new runtime, new fixup path, re-applied
//!    links), written first: `reconcile` may have written it already, and the rollback journal's
//!    "before" must be the live meta for the snapshot's meta to come back. It also becomes the
//!    undo snapshot's meta, which then describes that snapshot's tree. After a rollback the
//!    prefix is attached again bound to `from`, its original runtime: step 2's attachment (keyed
//!    by the prefix id, with the new runtime's environment) would otherwise outlive the rollback,
//!    and a later spawn through the same host would run the old tree with the new runtime.
//!
//! `FreshWithUserData` (a new template clone plus `drive_c/users/*` and declared save paths;
//! always used across translators) lands with "Reset prefix (keep saves)" in WP-3.3.

use crate::create::Owner;
use crate::error::PrefixError;
use crate::probe::{self, ProbeEnv, ProbeResult};
use crate::reconcile::{self, ReconcileReport};
use crate::{fixup, hive, layout, server, snapshot};
use std::time::{Duration, Instant};
use wtm_model::{InstalledPrefix, InstalledRuntime, StopMode, StopTarget, WineTool, WinebootMode};
use wtm_runtime::CanarySpec;
use wtm_runtime::template::BUILD_DEADLINE;

/// What a migration did.
#[derive(Debug, Clone)]
pub struct Migrated {
    pub prefix: InstalledPrefix,
    /// The snapshot taken before (kept for a manual rollback).
    pub snapshot: String,
    pub reconcile: ReconcileReport,
    pub probe: Vec<ProbeResult>,
    pub wineboot_log: std::path::PathBuf,
    pub elapsed: Duration,
}

/// Upgrades `prefix` (bound to `from`) in place to `env.runtime`. On failure the prefix is rolled
/// back to the snapshot taken first, attached to `from` again, and the error is returned.
pub async fn in_place(
    env: &ProbeEnv<'_>,
    prefix: &InstalledPrefix,
    from: &InstalledRuntime,
    owner: &Owner<'_>,
    probe_spec: Option<&CanarySpec>,
) -> Result<Migrated, PrefixError> {
    let started = Instant::now();
    let to = env.runtime;
    if prefix.meta.runtime != from.spec.artifact {
        return Err(PrefixError::InvalidInput(format!(
            "{} is bound to {}, not {}",
            prefix.meta.id, prefix.meta.runtime.id, from.spec.artifact.id
        )));
    }
    if prefix.meta.runtime == to.spec.artifact {
        return Err(PrefixError::Conflict(format!(
            "{} already runs on {}",
            prefix.meta.id, to.spec.artifact.id
        )));
    }
    if prefix.meta.sync == wtm_model::SyncMode::Msync && !to.spec.caps.msync {
        return Err(PrefixError::InvalidInput(format!(
            "{} uses msync and {} has none; an in-place upgrade cannot change the sync mode",
            prefix.meta.id, to.spec.artifact.id
        )));
    }
    if server::server_running(prefix.pfx.as_path()) {
        return Err(PrefixError::ServerRunning(prefix.meta.id.to_string()));
    }
    let snap = snapshot::take(prefix, None, hive::now_secs())?;
    let mut next = prefix.clone();
    match upgrade(env, &mut next, owner, probe_spec).await {
        Ok((reconcile, probe, log)) => Ok(Migrated {
            prefix: next,
            snapshot: snap,
            reconcile,
            probe,
            wineboot_log: log,
            elapsed: started.elapsed(),
        }),
        Err(e) => {
            // Whatever the update left running goes before the rollback.
            let _ = env
                .host
                .stop(&prefix.meta.id, StopTarget::All, StopMode::Kill)
                .await;
            // From the state the upgrade left (see the module docs, step 5).
            let rolled = layout::write_meta(&next)
                .and_then(|()| snapshot::rollback(&next, &snap, hive::now_secs()));
            if let Err(r) = rolled {
                return Err(PrefixError::Integrity(format!(
                    "{e}; and the rollback to {snap} failed too: {r}"
                )));
            }
            // The host forgets the new runtime (see the module docs, step 5).
            match env.host.attach(prefix, from).await {
                Ok(_) => Err(e),
                Err(r) => Err(PrefixError::Integrity(format!(
                    "{e}; rolled back to {snap}, but attaching it to {} again failed: {r}",
                    from.spec.artifact.id
                ))),
            }
        }
    }
}

/// Upgrades `next` (the prefix as it was) in place; `next` follows what is done to the tree, so
/// on failure it is the meta of what is left.
async fn upgrade(
    env: &ProbeEnv<'_>,
    next: &mut InstalledPrefix,
    owner: &Owner<'_>,
    probe_spec: Option<&CanarySpec>,
) -> Result<(ReconcileReport, Vec<ProbeResult>, std::path::PathBuf), PrefixError> {
    let to = env.runtime;
    let fixed_up_at = next.meta.runtime_path_at_fixup.clone();
    let mut bound = next.clone();
    bound.meta.runtime = to.spec.artifact.clone();
    let handle = env.host.attach(&bound, to).await?;
    // From here on the tree is the new runtime's, as far as `wineboot -u` gets.
    *next = bound;
    let out = env
        .host
        .run_tool(
            &handle,
            WineTool::Wineboot(WinebootMode::Update),
            BUILD_DEADLINE,
        )
        .await;
    let stopped = env
        .host
        .stop(&next.meta.id, StopTarget::All, StopMode::Kill)
        .await;
    let out = out?;
    stopped?;
    if out.timed_out || out.code != 0 {
        return Err(PrefixError::Core(wtm_model::CoreError::internal(format!(
            "wineboot -u failed (code {}, timed out: {})",
            out.code, out.timed_out
        ))));
    }
    let start = Instant::now();
    while server::server_running(next.pfx.as_path()) {
        if start.elapsed() > Duration::from_secs(15) {
            return Err(PrefixError::ServerRunning(next.meta.id.to_string()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    hive::check_hives(next.pfx.as_path())?;
    fixup::runtime_path(
        next.pfx.as_path(),
        fixed_up_at.as_path(),
        to.root.as_path(),
        hive::now_secs(),
    )?;
    next.meta.runtime_path_at_fixup = to.root.clone();
    let desired = next.meta.applied.ops.clone();
    let report = reconcile::reconcile(next, &desired, owner, Some(env.host)).await?;
    let probe = match probe_spec {
        Some(p) => {
            let r = probe::run_in_clone(env, next, std::slice::from_ref(p), &[]).await?;
            if let Some(bad) = r.iter().find(|r| !r.result.passed) {
                return Err(PrefixError::Integrity(format!(
                    "the canary probe {} failed after the upgrade: {}",
                    bad.result.canary, bad.verdict
                )));
            }
            r
        }
        None => Vec::new(),
    };
    layout::write_meta(next)?;
    Ok((report, probe, out.log.into_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use wtm_model::{
        Bitness, CanaryId, CancellationToken, DllLink, DllName, EnvSet, Linger, NullSink,
        PrefixEnv, PrefixOp, PrefixProcesses, PrefixRole, SyncMode, UnixPath,
    };
    use wtm_testkit::fakes::FakePrefixProcesses;
    use wtm_testkit::fixtures;

    /// An upgrade whose probe fails after `reconcile` re-linked a disturbed link (which writes
    /// the new runtime's meta): the rollback restores the files *and* the meta, and the undo
    /// snapshot's meta describes the upgraded tree it holds.
    #[tokio::test]
    async fn a_failed_upgrade_that_relinked_rolls_back_files_and_meta() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        let from = fixtures::sikarugir(&data);
        let to = fixtures::installed_runtime(&fixtures::fixture_catalog(), fixtures::GCENX, &|r| {
            Some(fixtures::artifact_root(&data, r))
        })
        .unwrap();
        let meta = fixtures::prefix_meta(
            wtm_model::PrefixId::scratch("m", &from.spec.artifact.sha8()).unwrap(),
            PrefixRole::Scratch,
            &from,
            SyncMode::Server,
        );
        let mut p = InstalledPrefix::at(meta, UnixPath::new(d.path().join("p")).unwrap());
        let pfx = p.pfx.as_path().to_path_buf();
        wtm_testkit::fakewine::init_prefix(&pfx).unwrap();
        let slot = pfx.join("drive_c/windows/syswow64/ddraw.dll");
        std::fs::write(&slot, b"wine ddraw").unwrap();
        std::fs::create_dir_all(d.path().join("store")).unwrap();
        std::fs::write(d.path().join("store/ddraw.dll"), b"cnc-ddraw").unwrap();
        layout::write_meta(&p).unwrap();
        let session = fixtures::test_session(d.path());
        let owner = Owner {
            user: &session.user,
            home: d.path(),
        };
        let ops = vec![PrefixOp::Link(DllLink {
            name: DllName::new("ddraw").unwrap(),
            arch: Bitness::X86,
            target: UnixPath::new(d.path().join("store/ddraw.dll")).unwrap(),
            target_sha256: None,
        })];
        reconcile::reconcile(&mut p, &ops, &owner, None)
            .await
            .unwrap();
        // The link is disturbed (as `wineboot -u` does to one), so the upgrade re-links it.
        std::fs::remove_file(&slot).unwrap();
        std::fs::write(&slot, b"wine ddraw, newer").unwrap();
        let host = FakePrefixProcesses::new(d.path().join("logs"), session.clone());
        let env = ProbeEnv {
            host: &host,
            runtime: &to,
            scratch: d.path().to_path_buf(),
            logs: d.path().join("canary-logs"),
            events: Arc::new(NullSink),
            cancel: CancellationToken::new(),
        };
        // A probe whose program is not built cannot pass.
        let probe = CanarySpec {
            id: CanaryId::new("hello64").unwrap(),
            app: "hello64.exe".into(),
            exe: d.path().join("bin/hello64.exe"),
            args: Vec::new(),
            bitness: Bitness::X64,
            renderer: None,
            env: EnvSet::new(),
            pass_line: "PASS hello".into(),
            required: true,
            deadline: Duration::from_secs(5),
        };
        // A `from` the prefix is not bound to is refused before anything is touched.
        let e = in_place(&env, &p, &to, &owner, Some(&probe))
            .await
            .unwrap_err();
        assert!(matches!(e, PrefixError::InvalidInput(_)), "{e}");
        assert!(host.calls().is_empty(), "{:?}", host.calls());
        let e = in_place(&env, &p, &from, &owner, Some(&probe))
            .await
            .unwrap_err();
        assert!(matches!(e, PrefixError::Integrity(_)), "{e}");
        assert!(
            host.calls().iter().any(|c| c.contains("wineboot -u")),
            "{:?}",
            host.calls()
        );
        // Files and meta are the snapshot's again: Sikarugir, its fixup path, the disturbed file.
        let after = layout::load(p.dir.as_path()).unwrap();
        assert_eq!(after.meta, p.meta);
        assert_eq!(after.meta.runtime, from.spec.artifact);
        assert_eq!(after.meta.runtime_path_at_fixup, from.root);
        assert_eq!(std::fs::read(&slot).unwrap(), b"wine ddraw, newer");
        // The host has the prefix bound to Sikarugir again, not to the runtime that failed.
        let handle = host.ensure_server(&p.meta.id, Linger::GAME).await.unwrap();
        assert_eq!(
            handle.env(),
            &PrefixEnv::new(&after, &from, &from.requires).unwrap()
        );
        // The undo snapshot holds the upgraded tree (re-linked) with the meta that says so.
        let undo = snapshot::list(&after)
            .unwrap()
            .into_iter()
            .map(|s| layout::load(&p.dir.as_path().join(layout::SNAPSHOTS).join(&s.id)).unwrap())
            .find(|s| s.meta.runtime == to.spec.artifact)
            .expect("an undo snapshot of the upgraded tree");
        assert_eq!(undo.meta.runtime_path_at_fixup, to.root);
        let undo_slot = undo
            .pfx
            .as_path()
            .join("drive_c/windows/syswow64/ddraw.dll");
        assert_eq!(std::fs::read(&undo_slot).unwrap(), b"cnc-ddraw");
        assert_eq!(
            crate::link::check(undo.pfx.as_path(), &undo.meta.overlay.links[0]),
            crate::link::LinkState::Healthy
        );
    }
}
