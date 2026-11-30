//! Diagnostics services: doctor, canaries, bundles; bench and replay (ARCHITECTURE §10.6, §18,
//! §19).
//!
//! Owner: WP-1.7 (Team Quality); bench and replay are WP-4.4's.
//!
//! - **`doctor`** runs `wtm_diag::doctor` (the §18 checks) on a blocking thread with the real host
//!   probes. `--leaks` runs only the process checks. The artifact facts (`installed=`,
//!   `staging_leftovers=`) are the store's (`wtm_store::Store::installed`, `staging_entries`),
//!   read only from a root that already has a store: `doctor` never creates `state.sqlite` in a
//!   fresh root. `--leaks` (without `--reindex`) reads them from the files and never opens the
//!   database, so a leak check leaves the root it looks at as it was (Finding 32). `--reindex` is `Store::reindex_artifacts` (§5 rule 1), then the checks. A Wine
//!   process counts as leaked only while no live session or host claims it (§18): the claims are
//!   the prefixes, leaders and wineservers of the supervisor's journal rows whose owner or leader
//!   is still alive (an orphaned row claims nothing), and those of its host claims
//!   (`journal::HostClaims`: every PrefixHost's processes, sessions or not, such as the Steam
//!   client host's `PrefixProcesses::spawn` or a template build) whose owner or a process still
//!   runs. So `doctor --leaks` does not list a running app's Steam client, and `--kill-leaks`,
//!   with or without the dev Wine lock, never kills it.
//! - **`canaries_run`** is a `RunCanaries` job over the compiled-in matrix
//!   (`wtm_diag::canary`): each case is launched through the sessions service (`run --exe` with
//!   the case's renderer and deadline, then `session_wait`), so it goes through the real shim,
//!   planner and supervisor (§3.2: only `sessions` composes them). Its verdict is the test app's
//!   own line plus its readback (CCR-0R.2-3, CCR-0R.2-2), compared with the expectation. A
//!   WindowServer flood (`log stream`) aborts the run, and so does a Wine process left after a
//!   case (the next case must not run beside it, R27). With `WINTOMAC_DEV_WINE_LOCK` set the job
//!   holds the dev Wine lock from before its first case to after its last (each case's supervisor
//!   joins it), so another worktree's Wine run cannot start between two cases and be counted as
//!   this run's leftovers. Every run is stored per macOS build and installed artifact set
//!   (`wtm_diag::canary_store`, `artifact_set`), which `doctor`'s `macos` check compares. A case with `requires_env` (the R7 Media Foundation cases need
//!   `GST_REGISTRY`) passes `--require-env` to its app, which checks the environment it really
//!   got and refuses to start Media Foundation without it (`FAIL mf not run: …`): the runtime's
//!   `base_env` reaches the process through the prefix's `PrefixEnv`, so the plan's `env` could
//!   not answer. A case the session ran on another renderer than its own does not count
//!   (`canary::wrong_renderer`): once every case has run, the job fails naming them. The launch
//!   path must be wired (the
//!   supervisor in the `launch_driver` slot, WP-1.5's product wiring): without it `canaries_run`
//!   fails `not_implemented` (exit 3), as on the M0 core.
//! - **M4 seams** (contracts C4, pre-declared by Core in Wave 0): `canary --game` is a
//!   `RunCanaries` job over `learned::probe_game` (WP-4.1) that fills `CanaryReport.probe`;
//!   `--reindex` adds the library's own rows (`library::reindex`, WP-4.1); `doctor` appends
//!   `prefix::data_root_depth_check` (WP-4.7) when it has one.
//! - **M4, WP-4.4:**
//!   - `doctor` counts the shim bundles LaunchServices lists under the leak roots and the stale
//!     ones (`wtm_shim::registrations`; `shim_registrations=`, `stale_shim_registrations=`; not
//!     with `--leaks`; "stale" is a registration whose bundle is gone, E12's
//!     `wtm_shim::stale_registrations`), and its `rosetta` check is the hardened probe
//!     (`wtm_diag::rosetta`; installing Rosetta stays the user's action, ARCHITECTURE §16.2, §17);
//!   - [`canary_reports`]: the last run of each canary case on this macOS build and installed
//!     artifact set, from the canary store (the `/diagnostics` matrix);
//!   - `diag bundle` ([`bundle`]), `bench run|compare` ([`bench`]) and `replay` ([`replay`])
//!     live in `services/diag/`.

mod bench;
mod bundle;
mod replay;

pub(crate) use bench::{bench_compare, bench_run};
pub(crate) use bundle::{diag_bundle, diag_redact};
pub(crate) use replay::replay;

use super::Services;
use crate::api::{
    CanaryCase, CanaryReport, CanaryRowView, CanaryScopeDto, CanaryVerdict, CheckStatus,
    DoctorCheck, DoctorOptions, DoctorReport, Expectation, JobIdDto, JobResult, LeakView,
    PlanTarget, RunRequest,
};
use crate::wiring::DataKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use wtm_diag::canary::{self, Case, CaseResult, Expect, Judgement, Matrix, Selection};
use wtm_diag::{canary_store, doctor as wd, flood, leaks};
use wtm_model::{
    ArtifactId, CanaryId, CanaryScope, CoreError, JobCx, JobKind, Millis, RendererId, async_trait,
};
use wtm_supervisor::journal::{HostClaim, HostClaims, SessionJournal, SessionRecord};
use wtm_supervisor::os::{Os, SystemOs, same_start};

const OWNER: &str = "WP-1.7";
const BENCH_OWNER: &str = "WP-4.4";

/// `--reindex` rebuilds the store's rows from the files on disk, so it waits until no job of this
/// core is queued or running (an install or onboarding job writes those rows). Since "Rebuild
/// Index" is one click on `/diagnostics` (WP-4.5.2, G12), the app's core refuses it as busy
/// meanwhile; a CLI process has its own core, with no job running.
fn refuse_reindex_under_jobs(s: &Services) -> Result<(), CoreError> {
    let active = s
        .jobs
        .snapshot()
        .iter()
        .filter(|j| {
            matches!(
                j.state,
                wtm_model::JobState::Queued | wtm_model::JobState::Running { .. }
            )
        })
        .count();
    if active == 0 {
        return Ok(());
    }
    Err(CoreError::busy(
        "jmac is still working on other tasks. Wait for them to finish on the Downloads page, \
         then rebuild the index",
    )
    .with_detail(format!(
        "{active} job(s) queued or running; the reindex rewrites the rows they use"
    )))
}

/// How long a case's Wine processes may take to go after its session ended: the PrefixHost keeps
/// the wineserver for its linger (`-p<linger>`), then drains (§7.2, §7.5; R1 measured the server
/// gone 4.1 s after a `-p3` session). Only what is still there after this counts as a leak.
const LEAK_SETTLE: std::time::Duration = std::time::Duration::from_secs(30);

pub(crate) async fn doctor(s: &Services, o: DoctorOptions) -> Result<DoctorReport, CoreError> {
    if o.reindex {
        refuse_reindex_under_jobs(s)?;
    }
    let killed = if o.kill_leaks {
        let lock = kill_lock(s.root.kind, &wtm_store::devlock::SystemHost::new())?;
        Some(kill_leaks(s, lock).await?)
    } else {
        None
    };
    let o = DoctorOptions {
        leaks: o.leaks || o.kill_leaks,
        ..o
    };
    let roots = leak_roots(s);
    let dev = dev_dir(s);
    // `--leaks` (the safety rules' hot path) reports no Steam check: skip its probes.
    let steam = if o.leaks {
        wd::SteamFacts::default()
    } else {
        steam_facts(s).await
    };
    let data = s.root.data.clone();
    let logs = s.root.logs.clone();
    let paths = store_paths(s);
    let journal = super::sessions::journal(s);
    let hosts = HostClaims::at_data_root(&s.root.data);
    let leaks_only = o.leaks;
    let reindex = o.reindex;
    let (report, reindexed) = tokio::task::spawn_blocking(move || {
        let reindexed = if reindex {
            let store = wtm_store::Store::open(paths.clone())?;
            let artifacts = store.reindex_artifacts()?;
            // The library's `.game` and `.learned` files (WP-4.1, M4 contracts C4).
            Some(artifacts.saturating_add(super::library::reindex(&data)?))
        } else {
            None
        };
        let catalog = wtm_catalog::compiled().ok().map(|c| c.catalog().clone());
        // A leak check never opens `state.sqlite`: opening it migrates and writes the root, and
        // `--leaks` runs after every Wine command on any root (Finding 32).
        let artifacts = if leaks_only && !reindex {
            store_artifacts_read_only(&paths)
        } else {
            store_artifacts(paths)
        };
        let artifact_set = artifacts
            .as_ref()
            .and_then(|a| a.as_ref().ok())
            .map(artifact_set);
        let input = wd::Inputs {
            data: &data,
            artifacts,
            artifact_set,
            logs: &logs,
            roots,
            dev,
            catalog: catalog.as_ref(),
            claims: live_claims(
                journal.list().unwrap_or_default(),
                hosts.list().unwrap_or_default(),
                &|pid, start| still_running(&SystemOs, pid, start),
            ),
            steam,
            leaks_only,
        };
        Ok::<_, CoreError>((wd::run(&input, &wtm_diag::probe::SystemProbe), reindexed))
    })
    .await
    .map_err(|e| CoreError::internal(format!("doctor task: {e}")))??;
    let mut dto = doctor_dto(report);
    dto.reindexed = reindexed;
    dto.killed = killed;
    // CCR-3.6-5: the data root's depth (WP-4.7), not part of `--leaks`.
    if !leaks_only && let Some(c) = super::prefix::data_root_depth_check(&s.root.data) {
        dto.checks.push(c);
    }
    // M4 E12: the shims LaunchServices lists under the roots (one bounded `lsregister -dump`),
    // not part of `--leaks`. An unreadable database leaves both keys out.
    if !leaks_only {
        let roots = leak_roots(s);
        let regs = tokio::task::spawn_blocking(move || wtm_shim::registrations(&roots))
            .await
            .ok()
            .and_then(Result::ok);
        if let Some(regs) = regs {
            let (all, stale) = shim_counts(&regs);
            dto.shim_registrations = Some(all);
            dto.stale_shim_registrations = Some(stale);
        }
    }
    Ok(dto)
}

/// (registered, stale) of `regs`.
fn shim_counts(regs: &[wtm_shim::Registration]) -> (u32, u32) {
    let n = |k: usize| u32::try_from(k).unwrap_or(u32::MAX);
    (n(regs.len()), n(regs.iter().filter(|r| !r.exists).count()))
}

/// The dev Wine lock `doctor --kill-leaks` takes ([`kill_leaks`]): `WINTOMAC_DEV_WINE_LOCK`'s when
/// it is set; otherwise, on a non-production data root, the standard `$DEV/wine.lock` (WP-4.5.2
/// second review: a debug app's "Stop Leftover Programs", or a shell without the variable, may
/// kill another worktree's Wine run). A custom root outside `$DEV` scans all of `$DEV` as well
/// ([`leak_roots`]), where another worktree's `cargo xtask it` run may be running Wine; the Dev
/// root (`$DEV/home`) lies inside `$DEV` and scans only itself, but every worktree's debug app
/// and CLI share it. A `$DEV` that does not exist, or cannot be named (then it is no leak root
/// either), has no Wine run to spare: no lock, and none created. Production takes none unless
/// the variable is set, as before: its leak roots are its own data root only.
fn kill_lock(
    kind: DataKind,
    host: &dyn wtm_store::devlock::Host,
) -> Result<Option<wtm_store::devlock::LockPath>, CoreError> {
    use wtm_store::devlock::{LockKind, LockPath, dev_dir};
    let set = host
        .env(LockKind::Wine.path_env())
        .is_some_and(|v| !v.is_empty());
    if !set {
        if kind == DataKind::Production {
            return Ok(None);
        }
        match dev_dir(host) {
            Ok(dev) if dev.is_dir() => {}
            _ => return Ok(None),
        }
    }
    LockPath::for_kind(LockKind::Wine, host)
        .map(Some)
        .map_err(|e| {
            CoreError::invalid_input(
                "jmac could not find the lock that keeps its test runs apart, so nothing was \
                 stopped",
            )
            .with_detail(format!("the dev Wine lock: {e}"))
        })
}

/// `doctor --kill-leaks` (WP-1.10; contract-changes WP-1.7 item 22): SIGKILLs every leaked Wine
/// process (`leaks::kill`, no Wine environment needed) and returns how many it ended.
///
/// With a dev Wine lock ([`kill_lock`]: `WINTOMAC_DEV_WINE_LOCK`, or `$DEV/wine.lock` on any
/// non-production root) it first takes that lock without waiting (re-entering a `cargo xtask
/// with-lock wine` parent or a holder in this process): every Wine run holds it (§19), so while
/// another process holds it, the Wine processes under `$DEV` may be that run's own (another
/// worktree's `DirectWineExec` has no journal row to claim them) and the kill is refused `busy`.
/// Live sessions and hosts of this root are never leaks (their journal and host claims), so
/// without the lock (production) the kill still spares a running app's Steam client, its
/// wineserver and an install's template build.
async fn kill_leaks(
    s: &Services,
    lock: Option<wtm_store::devlock::LockPath>,
) -> Result<u32, CoreError> {
    kill_leaks_with(s, lock, Arc::new(wtm_diag::probe::SystemProbe)).await
}

/// [`kill_leaks`] through `probe` (tests list their own processes).
async fn kill_leaks_with(
    s: &Services,
    lock: Option<wtm_store::devlock::LockPath>,
    probe: Arc<dyn wtm_diag::probe::Probe>,
) -> Result<u32, CoreError> {
    use wtm_store::devlock::{self, AcquireOptions, SystemHost};
    let guard = match lock {
        None => None,
        Some(path) => {
            let dir = path.dir().to_path_buf();
            let g = tokio::task::spawn_blocking(move || {
                let opts = AcquireOptions {
                    max_wait: std::time::Duration::ZERO,
                    cmd: format!("jmac doctor --kill-leaks (pid {})", std::process::id()),
                    ..AcquireOptions::default()
                };
                devlock::acquire_or_join(&path, &opts, &SystemHost::new(), &mut |_| {})
            })
            .await
            .map_err(|e| CoreError::internal(format!("lock task: {e}")))?;
            match g {
                Ok(g) => Some(g),
                Err(devlock::LockError::TimedOut { .. }) => {
                    // Plain words the app shows as they are (not "wintomac run", which reads as
                    // the CLI's `run` command, `errorwords.ts`).
                    return Err(CoreError::busy(
                        "Another jmac task is using Windows programs right now, so nothing \
                         was stopped. Try again when it has finished",
                    )
                    .with_detail(format!(
                        "another process holds the dev Wine lock {}, so the Wine processes under \
                         $DEV may be its own; nothing was killed. `jmac doctor --leaks` lists \
                         them",
                        dir.display()
                    )));
                }
                Err(e) => return Err(CoreError::busy(e.to_string())),
            }
        }
    };
    let roots = leak_roots(s);
    let prefix_dirs = leaks::prefix_dirs(&s.root.data);
    let journal = super::sessions::journal(s);
    let hosts = HostClaims::at_data_root(&s.root.data);
    let ended = tokio::task::spawn_blocking(move || -> Result<u32, CoreError> {
        let claims = live_claims(
            journal.list().unwrap_or_default(),
            hosts.list().unwrap_or_default(),
            &|pid, start| still_running(&SystemOs, pid, start),
        );
        let found =
            leaks::find(&*probe, &roots, &prefix_dirs, &claims).map_err(CoreError::internal)?;
        let left = leaks::kill(&*probe, &roots, &found, std::time::Duration::from_secs(5))
            .map_err(CoreError::internal)?;
        Ok(u32::try_from(found.len().saturating_sub(left.len())).unwrap_or(u32::MAX))
    })
    .await
    .map_err(|e| CoreError::internal(format!("kill task: {e}")))?;
    if let Some(g) = guard {
        // Released only by its outermost holder (a re-entered or joined guard keeps it).
        let _ = g.release();
    }
    let n = ended?;
    if n > 0 {
        tracing::info!(
            killed = n,
            "doctor --kill-leaks ended leaked Wine processes"
        );
    }
    Ok(n)
}

/// The store's paths for this data root (as `services/artifacts.rs` builds them).
fn store_paths(s: &Services) -> wtm_store::Paths {
    let kind = match s.root.kind {
        DataKind::Production => wtm_store::DataKind::Production,
        DataKind::Dev => wtm_store::DataKind::Dev,
        DataKind::Custom => wtm_store::DataKind::Custom,
    };
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    wtm_store::Paths::new(s.root.data.clone(), kind, home)
}

/// The installed artifact set a canary run covers and `doctor` compares (§18 "stored per (macOS
/// build, artifact_set_hash)"): `wtm_plan::hash::artifact_set_hash` over every installed receipt,
/// so a runtime or renderer update or install changes it.
fn artifact_set(a: &wd::Artifacts) -> String {
    wtm_plan::artifact_set_hash(&a.refs).to_hex()
}

/// The store's facts, when the root has a store (its database or an `artifacts/` tree); a fresh
/// root has none, and opening one would create it (blocking).
fn store_artifacts(paths: wtm_store::Paths) -> Option<Result<wd::Artifacts, String>> {
    if !paths.state_db().is_file() && !paths.data().join("artifacts").is_dir() {
        return None;
    }
    Some(
        wtm_store::Store::open(paths)
            .and_then(|st| wd::Artifacts::from_store(&st))
            .map_err(|e| e.to_string()),
    )
}

/// [`store_artifacts`] for a leak check, from the files alone, without opening (so migrating or
/// indexing) `state.sqlite`: `installed` is what `Store::installed` lists (the readable receipts
/// under `artifacts/<kind>/`, one or two levels down; unreadable ones skipped), `staging` is
/// `Store::staging_entries`, and `broken` (the index's verify state) reads false.
fn store_artifacts_read_only(paths: &wtm_store::Paths) -> Option<Result<wd::Artifacts, String>> {
    if !paths.state_db().is_file() && !paths.data().join("artifacts").is_dir() {
        return None;
    }
    Some(read_artifacts(paths).map_err(|e| e.to_string()))
}

/// The store's artifact facts read from the files. It copies the store's private walk and must
/// stay in step with `Store::receipt_dirs`, `Store::installed` (order and skipped receipts) and
/// `entries_in` (wtm-store/src/store.rs); `doctor_leaks_leaves_an_old_store_byte_identical`
/// checks the counts against an open store.
fn read_artifacts(paths: &wtm_store::Paths) -> wtm_store::Result<wd::Artifacts> {
    use wtm_store::{Receipt, StoreError};
    let mut found = Vec::new();
    for kind in wtm_model::ArtifactKind::ALL {
        for d in subdirs(&paths.artifact_kind_dir(kind))? {
            if Receipt::path(&d).exists() {
                found.push(d);
            } else {
                found.extend(
                    subdirs(&d)?
                        .into_iter()
                        .filter(|d2| Receipt::path(d2).exists()),
                );
            }
        }
    }
    let mut trees = Vec::new();
    for dir in found {
        let receipt = match Receipt::read(&dir) {
            Ok(Some(r)) => r,
            Ok(None) => continue,
            // A receipt this build cannot read is not ours to judge; skip it (as the store does).
            Err(StoreError::SchemaTooNew { .. }) | Err(StoreError::Corrupt { .. }) => continue,
            Err(e) => return Err(e),
        };
        trees.push((receipt, dir));
    }
    trees.sort_by(|a, b| a.0.artifact.cmp(&b.0.artifact));
    Ok(wd::Artifacts {
        refs: trees.iter().map(|(r, _)| r.artifact.clone()).collect(),
        installed: trees
            .into_iter()
            .map(|(r, dir)| wd::InstalledTree {
                id: r.artifact.id.clone(),
                dir,
                broken: false,
                manifest_sha256: Some(r.tree.manifest_sha256),
            })
            .collect(),
        staging: u32::try_from(entries(&paths.staging())?.len()).unwrap_or(u32::MAX),
    })
}

/// `dir`'s entries as the store lists them: sorted, without the Spotlight marker, none when `dir`
/// is missing.
fn entries(dir: &Path) -> wtm_store::Result<Vec<PathBuf>> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(wtm_store::StoreError::io(dir, e)),
    };
    let mut out = Vec::new();
    for e in rd {
        let e = e.map_err(|e| wtm_store::StoreError::io(dir, e))?;
        if e.file_name() != wtm_store::store::NEVER_INDEX {
            out.push(e.path());
        }
    }
    out.sort();
    Ok(out)
}

/// The real directories (no symlinks) among `dir`'s entries.
fn subdirs(dir: &Path) -> wtm_store::Result<Vec<PathBuf>> {
    Ok(entries(dir)?
        .into_iter()
        .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir()))
        .collect())
}

/// Whether `pid` is still the process that started at `start` (as `sessions` decides it: a probe
/// error keeps the row live).
fn still_running(os: &dyn Os, pid: i32, start: u64) -> bool {
    match os.process(pid) {
        Ok(Some(p)) => !p.zombie && same_start(p.start_time, start),
        Ok(None) => false,
        Err(_) => true,
    }
}

/// What live sessions and hosts hold (§18): every journal row that is live and whose owner or
/// leader is still the same process claims its prefix, its leader, its wineserver and its process
/// group (the game's children, wherever their cwd is). A row whose owner and leader are both gone
/// is orphaned (as `sessions` shows it) and claims nothing; an unreadable journal claims nothing
/// either, so its processes show as leaks. Every host claim whose owner or one of its processes
/// still runs ([`HostClaim::is_live`]) claims its prefix, those processes, its wineserver, their
/// groups, and whatever lies under (cwd) or maps a file under its `pfx` and server directories
/// (Wine's helpers in their own groups; a template being built, which has no prefix marker).
fn live_claims(
    rows: Vec<SessionRecord>,
    hosts: Vec<HostClaim>,
    alive: &dyn Fn(i32, u64) -> bool,
) -> leaks::Claims {
    let mut claims = leaks::Claims::none();
    for h in hosts {
        if !h.is_live(alive) {
            continue;
        }
        claims.prefixes.insert(h.prefix.clone());
        claims
            .pgids
            .extend(h.pgids.iter().copied().filter(|g| *g > 1));
        claims
            .dirs
            .extend(std::iter::once(h.pfx.clone()).chain(h.server_dir.clone()));
        for p in h.procs.iter().chain(h.wineserver.iter()) {
            if let Ok(pid) = u32::try_from(p.pid) {
                claims.pids.insert(pid);
            }
        }
    }
    for r in rows {
        if !r.is_live() {
            continue;
        }
        let leader = r.leader.is_some_and(|l| alive(l.pid, l.start_time));
        if !leader && !alive(r.owner.pid, r.owner.start_time) {
            continue;
        }
        claims.prefixes.insert(r.prefix.clone());
        // A pgid of 0 or 1 would be no group of the session's (the supervisor spawns the leader
        // in its own group).
        if let Some(g) = r.pgid.filter(|g| *g > 1) {
            claims.pgids.insert(g);
        }
        for p in [r.leader, r.wineserver].into_iter().flatten() {
            if let Ok(pid) = u32::try_from(p.pid) {
                claims.pids.insert(pid);
            }
        }
    }
    claims
}

fn doctor_dto(r: wd::Report) -> DoctorReport {
    DoctorReport {
        checks: r
            .checks
            .into_iter()
            .map(|c| DoctorCheck {
                id: c.id.to_owned(),
                status: match c.status {
                    wd::Status::Ok => CheckStatus::Ok,
                    wd::Status::Warn => CheckStatus::Warn,
                    wd::Status::Fail => CheckStatus::Fail,
                },
                message: c.message,
                hint: c.hint,
            })
            .collect(),
        installed: r.installed,
        leaks: r
            .leaks
            .into_iter()
            .map(|l| LeakView {
                pid: l.process.pid,
                prefix: l.prefix,
                command: l.process.command,
            })
            .collect(),
        staging_leftovers: r.staging_leftovers,
        reindexed: None,
        killed: None,
        // `wtm_shim::stale_registrations` (M4 contracts D10, E12): WP-4.4.
        shim_registrations: None,
        stale_shim_registrations: None,
    }
}

/// The client state (when the client host seam is wired) and sign-in, from `steam status`, which
/// is local: the account record sign-in writes beside the token. Never the token: `doctor` does
/// not read the Keychain, whose dialogs agents never answer (`wd::SteamFacts`).
async fn steam_facts(s: &Services) -> wd::SteamFacts {
    let status = super::steam::steam_status(s).await.ok();
    wd::SteamFacts {
        client_state: s
            .steam_client()
            .ok()
            .and(status.as_ref())
            .map(|st| st.client_state.key().to_owned()),
        signed_in: status.map(|st| st.signed_in),
    }
}

/// `$DEV` outside production (where the dev locks live).
fn dev_dir(s: &Services) -> Option<PathBuf> {
    (s.root.kind != DataKind::Production)
        .then(crate::wiring::dev_dir_from_env)
        .flatten()
}

/// Where a leaked Wine process can come from: the data root (its installed runtimes); outside
/// production also the dev data dir `$DEV` (spike runtimes, `$DEV/it/<run>`), the directory the
/// dev Wine lock governs.
fn leak_roots(s: &Services) -> Vec<PathBuf> {
    let mut roots = vec![s.root.data.clone()];
    if let Some(dev) = dev_dir(s)
        && !s.root.data.starts_with(&dev)
    {
        roots.push(dev);
    }
    roots
}

// ---------------------------------------------------------------------------------------------
// Canaries

/// One launch of a canary case and what came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Launched {
    /// The program's own stdout lines.
    pub(crate) lines: Vec<String>,
    /// The renderer the plan chose.
    pub(crate) renderer: Option<RendererId>,
    pub(crate) elapsed: Millis,
}

/// How a canary case is launched: the product goes through the sessions service; tests inject a
/// fake.
#[async_trait]
pub(crate) trait CanaryLauncher: Send + Sync {
    async fn launch(&self, case: &Case, exe: &Path) -> Result<Launched, CoreError>;
}

fn utf8(exe: &Path) -> Result<String, CoreError> {
    exe.to_str()
        .map(str::to_owned)
        .ok_or_else(|| CoreError::invalid_input(format!("{} is not UTF-8", exe.display())))
}

/// The product launcher: `run --exe <app> --renderer <r> --timeout <s> -- <args>`, then
/// `session_wait`.
struct SessionsLauncher {
    s: Services,
}

#[async_trait]
impl CanaryLauncher for SessionsLauncher {
    async fn launch(&self, case: &Case, exe: &Path) -> Result<Launched, CoreError> {
        let started = super::sessions::run(
            &self.s,
            RunRequest {
                target: PlanTarget::Exe(utf8(exe)?),
                prefix: None,
                renderer: case.renderer().cloned(),
                diagnostics: false,
                timeout_s: Some(case.timeout_s),
                args: case.args.clone(),
            },
        )
        .await?;
        let r = super::sessions::session_wait(&self.s, started.session).await?;
        Ok(Launched {
            lines: r.program_output,
            renderer: r.renderer,
            elapsed: r.elapsed,
        })
    }
}

/// A copy of the services handle for a job, which must own what it uses (the event bus, the job
/// manager and the seams are shared handles; the data root is a value).
fn detached(s: &Services) -> Services {
    Services {
        bus: s.bus.clone(),
        jobs: s.jobs.clone(),
        root: s.root.clone(),
        seams: s.seams.clone(),
    }
}

pub(crate) async fn canaries_run(s: &Services, sc: CanaryScopeDto) -> Result<JobIdDto, CoreError> {
    if s.launch_driver().is_err() {
        return Err(crate::not_implemented(
            "canary: the launch path (WP-1.4 shim, WP-1.3b planner, WP-1.5 supervisor) is not wired",
            OWNER,
        ));
    }
    if let CanaryScopeDto::Game { game, renderer } = sc {
        return game_probe(s, game, renderer).await;
    }
    if let CanaryScopeDto::Matrix { runtime, .. } = &sc {
        let matrix = Matrix::embedded()?.runtime;
        if runtime.as_ref().is_none_or(|r| *r == matrix) {
            require_installed(s, &matrix).await?;
        }
    }
    let launcher: Arc<dyn CanaryLauncher> = Arc::new(SessionsLauncher { s: detached(s) });
    start_canaries(s, sc, launcher, true)
}

/// `canary --game <id> [--renderer <id>]` (§10.6, M4 contracts C4, D10): a `RunCanaries` job over
/// `learned::probe_game` (WP-4.1), whose verdict is `CanaryReport.probe`. Without `renderer` the
/// game's planned one (the library's), resolved before the job, which records it.
async fn game_probe(
    s: &Services,
    game: wtm_model::GameId,
    renderer: Option<RendererId>,
) -> Result<JobIdDto, CoreError> {
    let renderer = match renderer {
        Some(r) => r,
        None => super::library::game_get(s, game.clone())
            .await?
            .summary
            .renderer
            .ok_or_else(|| {
                CoreError::invalid_input(format!(
                    "{game} has no renderer to probe: name one with --renderer"
                ))
            })?,
    };
    let scope = CanaryScope::Game {
        game: game.clone(),
        renderer: renderer.clone(),
    };
    let ds = detached(s);
    let kind = JobKind::RunCanaries(scope);
    let label = super::jobs::titles::label(
        &s.root.data,
        &kind,
        format!("canary probe {game} on {renderer}"),
    );
    let job = s.jobs.start(&kind, label, move |cx| {
        let (ds, game, renderer) = (ds.clone(), game.clone(), renderer.clone());
        async move {
            let probe = super::learned::probe_game(&ds, &game, Some(renderer), &cx).await?;
            Ok(JobResult::Canaries(CanaryReport {
                runtime: None,
                cases: Vec::new(),
                probe: Some(probe),
            }))
        }
    });
    Ok(JobIdDto { job })
}

/// The matrix's runtime must be installed in this data root, or every case would fail to plan:
/// say so at once instead (`not_found`), before a job, a store or a `log stream` exists.
async fn require_installed(s: &Services, runtime: &ArtifactId) -> Result<(), CoreError> {
    let paths = store_paths(s);
    let artifacts = tokio::task::spawn_blocking(move || store_artifacts(paths))
        .await
        .map_err(|e| CoreError::internal(format!("store task: {e}")))?;
    match artifacts {
        Some(Ok(a)) if a.installed.iter().any(|t| &t.id == runtime) => Ok(()),
        Some(Err(e)) => Err(CoreError::internal(format!("the artifact store: {e}"))),
        // The step in plain words; the runtime's id (a path to the app's guard, `errorwords.ts`)
        // stays in `detail`, which the CLI prints on stderr.
        _ => Err(CoreError::not_found(
            "the game engine this graphics check runs on is not installed: install the game \
             engine first, then run the graphics check",
        )
        .with_detail(format!(
            "{runtime} is not installed in {}: `jmac artifacts import-local` or onboarding, \
             then the canaries",
            s.root.data.display()
        ))),
    }
}

/// What a canary job needs, owned.
struct CanaryRun {
    runtime: ArtifactId,
    cases: Vec<Case>,
    launcher: Arc<dyn CanaryLauncher>,
    testapps: PathBuf,
    roots: Vec<PathBuf>,
    data: PathBuf,
    /// The store, for the artifact set the run covers (`artifact_set`).
    store: wtm_store::Paths,
    watch_floods: bool,
    leak_settle: std::time::Duration,
    /// The dev Wine lock the job holds from its first case to its last (`WINTOMAC_DEV_WINE_LOCK`;
    /// `None` in production and in the fake-launcher tests): each case's supervisor joins it, so
    /// no other worktree's Wine run can start between two cases and be counted as this run's
    /// leftovers ([`hold_wine_lock`]).
    wine_lock: Option<wtm_store::devlock::LockPath>,
}

/// The dev Wine lock of the product job: `WINTOMAC_DEV_WINE_LOCK`'s, when it is set.
fn env_wine_lock() -> Result<Option<wtm_store::devlock::LockPath>, CoreError> {
    use wtm_store::devlock::{LockKind, LockPath, SystemHost};
    match std::env::var_os(LockKind::Wine.path_env()) {
        Some(v) if !v.is_empty() => LockPath::for_kind(LockKind::Wine, &SystemHost::new())
            .map(Some)
            .map_err(|e| CoreError::invalid_input(e.to_string())),
        _ => Ok(None),
    }
}

/// Takes `run.wine_lock` for the whole job, shareable so the supervisor of each case joins it
/// (§19 "One Wine process tree per machine"). A fresh holder (not under `cargo xtask with-lock`)
/// first checks that no Wine process runs under the roots (R27, the check the supervisor makes
/// for its own fresh holds) and otherwise gives the lock back and fails `busy`.
async fn hold_wine_lock(
    run: &CanaryRun,
) -> Result<Option<wtm_store::devlock::LockGuard>, CoreError> {
    use wtm_store::devlock::{self, AcquireOptions, SystemHost};
    let Some(path) = run.wine_lock.clone() else {
        return Ok(None);
    };
    let guard = tokio::task::spawn_blocking(move || {
        let opts = AcquireOptions {
            cmd: format!("jmac canary job (pid {})", std::process::id()),
            ..AcquireOptions::default()
        };
        devlock::acquire_shareable(&path, &opts, &SystemHost::new(), &mut |_| {})
    })
    .await
    .map_err(|e| CoreError::internal(format!("lock task: {e}")))?
    .map_err(|e| CoreError::busy(e.to_string()))?;
    if !guard.is_reentrant() {
        let left = settled_leaks(&run.roots, run.leak_settle).await?;
        if !left.is_empty() {
            let _ = guard.release();
            let pids: Vec<String> = left
                .iter()
                .map(|p| format!("{} {}", p.pid, p.command))
                .collect();
            return Err(CoreError::busy(format!(
                "Wine processes are running under the data roots although the Wine lock was \
                 free: {}; released the lock again (stop them on the Diagnostics page, then try \
                 again)",
                pids.join(", ")
            ))
            .with_detail("`jmac doctor --kill-leaks`, then `jmac doctor --leaks`"));
        }
    }
    Ok(Some(guard))
}

/// Gives the job's Wine lock back once the run is over: released when no Wine process is left
/// under the roots, kept (stale once this process exits) when one is (§19).
async fn finish_wine_lock(run: &CanaryRun, guard: Option<wtm_store::devlock::LockGuard>) {
    let Some(guard) = guard else { return };
    let roots = run.roots.clone();
    let clean = tokio::task::spawn_blocking(move || leaks::wine_processes(&roots))
        .await
        .ok()
        .and_then(Result::ok)
        .is_some_and(|left| left.is_empty());
    if clean {
        let _ = guard.release();
    } else {
        let _ = guard.keep();
    }
}

/// Selects the cases and starts the job (`watch_floods`: run `log stream` alongside).
pub(crate) fn start_canaries(
    s: &Services,
    sc: CanaryScopeDto,
    launcher: Arc<dyn CanaryLauncher>,
    watch_floods: bool,
) -> Result<JobIdDto, CoreError> {
    let roots = leak_roots(s);
    let lock = env_wine_lock()?;
    start_canaries_in(
        s,
        sc,
        launcher,
        watch_floods,
        canary::testapps_dir(),
        roots,
        lock,
    )
}

fn start_canaries_in(
    s: &Services,
    sc: CanaryScopeDto,
    launcher: Arc<dyn CanaryLauncher>,
    watch_floods: bool,
    testapps: PathBuf,
    roots: Vec<PathBuf>,
    wine_lock: Option<wtm_store::devlock::LockPath>,
) -> Result<JobIdDto, CoreError> {
    let matrix = Matrix::embedded()?;
    let (selection, scope) = match sc {
        CanaryScopeDto::Matrix {
            runtime,
            renderer,
            fullscreen,
            full,
        } => (
            Selection {
                runtime: runtime.clone(),
                renderer: renderer.clone(),
                fullscreen,
                full,
            },
            CanaryScope::Matrix { runtime, renderer },
        ),
        CanaryScopeDto::Template { .. } => {
            // A template's validation set runs inside BuildTemplate (§9.1 step 4, WP-1.2).
            return Err(crate::not_implemented("canary --template", "WP-1.2"));
        }
        CanaryScopeDto::Game { .. } => {
            // `canaries_run` starts the §10.6 probe itself (`game_probe`).
            return Err(CoreError::invalid_input(
                "a game's probe is not a matrix run: use `canaries_run`",
            ));
        }
    };
    let cases = matrix.select(&selection);
    if cases.is_empty() {
        return Err(CoreError::not_found(format!(
            "no canary case for {} (the matrix covers {})",
            describe(&selection),
            matrix.runtime
        )));
    }
    let run = Arc::new(CanaryRun {
        runtime: matrix.runtime.clone(),
        cases,
        launcher,
        testapps,
        roots,
        data: s.root.data.clone(),
        store: store_paths(s),
        watch_floods,
        leak_settle: LEAK_SETTLE,
        wine_lock,
    });
    let label = if selection.full {
        "canary matrix"
    } else {
        "canary validation set"
    };
    let kind = JobKind::RunCanaries(scope);
    let label = super::jobs::titles::label(&s.root.data, &kind, label);
    let job = s.jobs.start(&kind, label, move |cx| {
        let run = run.clone();
        async move { run_cases(&run, &cx).await }
    });
    Ok(JobIdDto { job })
}

fn describe(s: &Selection) -> String {
    let mut parts = Vec::new();
    if let Some(r) = &s.runtime {
        parts.push(format!("runtime {r}"));
    }
    if let Some(r) = &s.renderer {
        parts.push(format!("renderer {r}"));
    }
    if s.fullscreen {
        parts.push("fullscreen".into());
    }
    if parts.is_empty() {
        "this selection".into()
    } else {
        parts.join(", ")
    }
}

fn failed(reason: String) -> Judgement {
    Judgement {
        passed: false,
        reason,
        readback: Default::default(),
        keys: Default::default(),
    }
}

async fn run_cases(run: &CanaryRun, cx: &JobCx) -> Result<JobResult, CoreError> {
    let lock = hold_wine_lock(run).await?;
    // The artifact set the run covers (§18): what is installed when it starts.
    let store = run.store.clone();
    let set = tokio::task::spawn_blocking(move || store_artifacts(store))
        .await
        .ok()
        .flatten()
        .and_then(Result::ok)
        .map(|a| artifact_set(&a))
        .unwrap_or_default();
    let result = run_cases_held(run, cx, &set).await;
    finish_wine_lock(run, lock).await;
    result
}

async fn run_cases_held(run: &CanaryRun, cx: &JobCx, set: &str) -> Result<JobResult, CoreError> {
    let watcher = if run.watch_floods {
        flood::FloodWatcher::start().ok()
    } else {
        None
    };
    let total = u16::try_from(run.cases.len()).unwrap_or(u16::MAX);
    let mut results: Vec<CaseResult> = Vec::new();
    // Cases the session ran on another renderer than theirs (`canary::wrong_renderer`).
    let mut wrong: Vec<String> = Vec::new();
    for (i, case) in run.cases.iter().enumerate() {
        if cx.cancel.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        if let Some(f) = watcher.as_ref().and_then(flood::FloodWatcher::flooded) {
            store(run, set, &results);
            return Err(CoreError::internal(format!(
                "canary run aborted: WindowServer flood for cid {} ({} lines from {}) before {}",
                f.cid, f.lines, f.first, case.id
            )));
        }
        cx.progress
            .step(u16::try_from(i + 1).unwrap_or(u16::MAX), total, &case.id);
        let exe = run.testapps.join(&case.app);
        let t0 = Instant::now();
        let (judgement, renderer, elapsed) = if !exe.is_file() {
            (
                failed(format!(
                    "{} is not built (run `cargo xtask testapps`)",
                    exe.display()
                )),
                case.renderer().cloned(),
                Millis::from(t0.elapsed()),
            )
        } else {
            match run.launcher.launch(case, &exe).await {
                Ok(l) => {
                    let mut j = canary::judge(case, &l.lines);
                    if let Some(why) =
                        canary::wrong_renderer(case, l.renderer.as_ref().map(RendererId::as_str))
                    {
                        j.reason = format!("{} (does not count: {why})", j.reason);
                        wrong.push(why);
                    }
                    (
                        j,
                        l.renderer.or_else(|| case.renderer().cloned()),
                        l.elapsed,
                    )
                }
                Err(e) if e.is_cancellation() => return Err(e),
                // One launch step this build lacks (WineMetalGL's PrefixLink DLLs need WP-1.2's
                // `wtm_prefix::reconcile`): that case fails as not run; the others still run.
                Err(e) if crate::is_not_implemented(&e) => (
                    canary::not_launched(format!(
                        "not implemented in this build: {} ({})",
                        e.message
                            .strip_prefix("Not implemented yet: ")
                            .unwrap_or(&e.message),
                        e.detail
                            .as_deref()
                            .and_then(|d| d.strip_prefix("not-implemented; "))
                            .unwrap_or("no owner named")
                    )),
                    case.renderer().cloned(),
                    Millis::from(t0.elapsed()),
                ),
                Err(e) => (
                    failed(format!("launch failed: {}", e.message)),
                    case.renderer().cloned(),
                    Millis::from(t0.elapsed()),
                ),
            }
        };
        let left = settled_leaks(&run.roots, run.leak_settle).await?;
        results.push(CaseResult {
            id: case.id.clone(),
            renderer,
            judgement,
            expect: case.expect,
            elapsed_ms: elapsed.0,
            leaks: u32::try_from(left.len()).unwrap_or(u32::MAX),
        });
        if !left.is_empty() {
            store(run, set, &results);
            let pids: Vec<String> = left
                .iter()
                .map(|p| format!("{} {}", p.pid, p.command))
                .collect();
            return Err(CoreError::internal(format!(
                "canary run aborted: {} left {} Wine process(es): {}",
                case.id,
                left.len(),
                pids.join(", ")
            )));
        }
    }
    if let Some(w) = watcher
        && let Some(f) = w.stop().first()
    {
        store(run, set, &results);
        return Err(CoreError::internal(format!(
            "canary run aborted: WindowServer flood for cid {} ({} lines from {})",
            f.cid, f.lines, f.first
        )));
    }
    store(run, set, &results);
    if !wrong.is_empty() {
        // Their verdicts are about other renderers: as a FAIL they would silently match an
        // expected-FAIL row, so the run fails as a whole (every verdict is in the stored report).
        return Err(CoreError::internal(format!(
            "canary run: {} case(s) did not run on their renderer, so the run does not count: {}",
            wrong.len(),
            wrong.join("; ")
        )));
    }
    Ok(JobResult::Canaries(report(run, &results)))
}

/// The Wine processes under `roots` still alive after up to `settle` (polled every 250 ms).
async fn settled_leaks(
    roots: &[PathBuf],
    settle: std::time::Duration,
) -> Result<Vec<leaks::WineProcess>, CoreError> {
    let t0 = Instant::now();
    loop {
        let r = roots.to_vec();
        let left = tokio::task::spawn_blocking(move || leaks::wine_processes(&r))
            .await
            .map_err(|e| CoreError::internal(format!("leak probe task: {e}")))??;
        if left.is_empty() || t0.elapsed() >= settle {
            return Ok(left);
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

fn report(run: &CanaryRun, results: &[CaseResult]) -> CanaryReport {
    CanaryReport {
        probe: None,
        runtime: Some(run.runtime.clone()),
        // `Matrix::parse` validated every id as a `CanaryId`.
        cases: results
            .iter()
            .filter_map(|r| {
                Some(CanaryCase {
                    case: CanaryId::new(r.id.clone()).ok()?,
                    renderer: r.renderer.clone(),
                    passed: r.judgement.passed,
                    expected: match r.expect {
                        Expect::Pass => Expectation::Pass,
                        Expect::Fail => Expectation::Fail,
                        Expect::Unknown => Expectation::New,
                    },
                    elapsed: Millis(r.elapsed_ms),
                    signature: None,
                    reason: (!r.judgement.passed).then(|| r.judgement.reason.clone()),
                    fps_milli: r.judgement.fps_milli(),
                    measured: measure_of(run, &r.id)
                        .into_iter()
                        .filter_map(|k| r.judgement.key(&k).map(|v| (k, v.to_owned())))
                        .collect(),
                    leaks: r.leaks,
                })
            })
            .collect(),
    }
}

/// The keys the matrix asks a case to measure (`measure = […]`).
fn measure_of(run: &CanaryRun, id: &str) -> Vec<String> {
    run.cases
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.measure.clone())
        .unwrap_or_default()
}

/// Stores the run under `<data>/diag/canaries` (best effort: a full disk must not hide the
/// verdicts).
fn store(run: &CanaryRun, set: &str, results: &[CaseResult]) {
    use wtm_diag::probe::Probe as _;
    let build = wtm_diag::probe::SystemProbe
        .macos()
        .map(|m| m.build)
        .unwrap_or_else(|_| "unknown".into());
    let measure = |id: &str| measure_of(run, id);
    let report = canary_store::StoredReport {
        schema: 1,
        macos_build: build,
        artifact_set: set.to_owned(),
        runtime: run.runtime.to_string(),
        unix_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0),
        cases: canary_store::stored_cases(results, &measure),
    };
    let _ = canary_store::record(&run.data, &report);
}

/// The last run of each canary case on this macOS build and installed artifact set (M4 contracts
/// D10), from the canary store, by case id: the `/diagnostics` matrix. Empty before any run.
pub(crate) async fn canary_reports(s: &Services) -> Result<Vec<CanaryRowView>, CoreError> {
    let paths = store_paths(s);
    let data = s.root.data.clone();
    tokio::task::spawn_blocking(move || {
        use wtm_diag::probe::Probe as _;
        let set = store_artifacts(paths)
            .and_then(Result::ok)
            .map(|a| artifact_set(&a))
            .unwrap_or_default();
        let build = wtm_diag::probe::SystemProbe
            .macos()
            .map(|m| m.build)
            .unwrap_or_else(|_| "unknown".into());
        Ok(canary_rows(&data, &build, &set))
    })
    .await
    .map_err(|e| CoreError::internal(format!("canary reports task: {e}")))?
}

/// [`canary_reports`] for one build and set.
fn canary_rows(data: &Path, build: &str, set: &str) -> Vec<CanaryRowView> {
    canary_store::last_per_case(&canary_store::reports(data, build, set))
        .into_iter()
        .filter_map(|(c, runtime, unix_ms)| {
            Some(CanaryRowView {
                case: CanaryId::new(c.id.clone()).ok()?,
                renderer: c.renderer.as_deref().and_then(|r| RendererId::new(r).ok()),
                runtime: runtime.parse().ok()?,
                verdict: if c.verdict == "pass" {
                    CanaryVerdict::Pass
                } else {
                    CanaryVerdict::Fail
                },
                at: wtm_diag::timefmt::rfc3339(unix_ms),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::JobDone;
    use crate::wiring::{DataRoot, Seams};
    use std::sync::Mutex;

    /// "Rebuild Index" waits for the app's jobs: busy while one is queued or running, and runs
    /// once it ended.
    #[tokio::test]
    async fn doctor_reindex_is_busy_while_a_job_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = Services::for_tests(Seams::new());
        s.root = DataRoot::custom(tmp.path().join("data"));
        let (go, wait) = tokio::sync::oneshot::channel::<()>();
        let wait = Arc::new(Mutex::new(Some(wait)));
        let job = s
            .jobs
            .start(&JobKind::CompatRefresh, "a held job", move |_cx: JobCx| {
                let wait = wait.lock().unwrap().take();
                async move {
                    if let Some(w) = wait {
                        let _ = w.await;
                    }
                    Ok(JobResult::None)
                }
            });
        let reindex = DoctorOptions {
            reindex: true,
            ..DoctorOptions::default()
        };
        let e = refuse_reindex_under_jobs(&s).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Busy, "{e:?}");
        assert!(!e.message.contains('`'), "{e:?}");
        let e = doctor(&s, reindex).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Busy, "{e:?}");
        go.send(()).unwrap();
        s.jobs.wait(job).await.unwrap();
        refuse_reindex_under_jobs(&s).unwrap();
    }

    type Script = Box<dyn Fn(&Case) -> Result<Vec<String>, CoreError> + Send + Sync>;
    /// (case id, renderer, args, timeout) of one launch.
    type Launch = (String, Option<RendererId>, Vec<String>, u32);

    /// Answers each case from a script keyed by case id, and records the launches.
    struct ScriptLauncher {
        out: Script,
        launched: Mutex<Vec<Launch>>,
    }

    #[async_trait]
    impl CanaryLauncher for ScriptLauncher {
        async fn launch(&self, case: &Case, exe: &Path) -> Result<Launched, CoreError> {
            assert!(exe.is_file(), "{}", exe.display());
            self.launched.lock().unwrap().push((
                case.id.clone(),
                case.renderer().cloned(),
                case.args.clone(),
                case.timeout_s,
            ));
            Ok(Launched {
                lines: (self.out)(case)?,
                renderer: case.renderer().cloned(),
                elapsed: Millis(1234),
            })
        }
    }

    /// The lines a test app prints for `passed`, with its readback for graphics cases.
    fn app_lines(case: &Case, passed: bool) -> Vec<String> {
        let word = case.verdict_word().unwrap_or("x");
        let mut v = vec![format!("program={}", case.app)];
        if case.needs_readback() {
            let tag = if passed { "ok" } else { "MISMATCH" };
            v.push(format!(
                "readback_first=center=0x555555 corner=0x141428 {tag}"
            ));
            v.push(format!(
                "readback_last=center=0x555555 corner=0x141428 {tag}"
            ));
            v.push("readback_checks=2".into());
        }
        v.push("fps=120.0".into());
        v.push(if passed {
            format!("PASS {word}")
        } else {
            format!("FAIL {word} scripted")
        });
        v
    }

    struct World {
        _tmp: tempfile::TempDir,
        s: Services,
        apps: PathBuf,
        /// A private dev Wine lock (`<tmp>/wine.lock`), which the job holds across its cases.
        lock: Option<wtm_store::devlock::LockPath>,
    }

    fn world() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = Services::for_tests(Seams::new());
        s.root = DataRoot::custom(tmp.path().join("data"));
        let apps = tmp.path().join("bin");
        std::fs::create_dir_all(&apps).unwrap();
        for c in Matrix::embedded().unwrap().cases {
            std::fs::write(apps.join(&c.app), b"MZ").unwrap();
        }
        let lock =
            Some(wtm_store::devlock::LockPath::new("wine", tmp.path().join("wine.lock")).unwrap());
        World {
            _tmp: tmp,
            s,
            apps,
            lock,
        }
    }

    /// The job holds the dev Wine lock from before its first case until after its last, so no
    /// other Wine run can start between two cases (and be counted as this run's leak); it gives
    /// the lock back when nothing is left.
    #[tokio::test]
    async fn the_canary_job_holds_the_wine_lock_across_its_cases() {
        let w = world();
        let dir = w.lock.as_ref().unwrap().dir().to_path_buf();
        let owner_file = w.lock.as_ref().unwrap().owner_file();
        let seen = Arc::new(Mutex::new(Vec::<bool>::new()));
        let (d, s2) = (dir.clone(), seen.clone());
        let l = Arc::new(ScriptLauncher {
            out: Box::new(move |c| {
                let owner = std::fs::read_to_string(&owner_file).unwrap_or_default();
                s2.lock()
                    .unwrap()
                    .push(d.is_dir() && owner.contains(&std::process::id().to_string()));
                Ok(app_lines(c, c.expect != Expect::Fail))
            }),
            launched: Mutex::new(Vec::new()),
        });
        let sel = CanaryScopeDto::Matrix {
            runtime: None,
            renderer: Some("wined3d-gl".parse().unwrap()),
            fullscreen: false,
            full: true,
        };
        run_with(&w, sel, l).await.unwrap();
        let seen = seen.lock().unwrap().clone();
        assert!(seen.len() > 1, "{seen:?}");
        assert!(seen.iter().all(|held| *held), "{seen:?}");
        assert!(!dir.exists(), "released after the run");
    }

    fn matrix(full: bool) -> CanaryScopeDto {
        CanaryScopeDto::Matrix {
            runtime: Some("runtime/sikarugir-11.0_1".parse().unwrap()),
            renderer: None,
            fullscreen: false,
            full,
        }
    }

    async fn run_with(
        w: &World,
        sc: CanaryScopeDto,
        l: Arc<ScriptLauncher>,
    ) -> Result<JobDone, CoreError> {
        let roots = vec![w.s.root.data.clone()];
        let job = start_canaries_in(&w.s, sc, l, false, w.apps.clone(), roots, w.lock.clone())?;
        w.s.jobs.wait(job.job).await
    }

    #[tokio::test]
    async fn canaries_need_the_launch_path_wired() {
        let s = Services::for_tests(Seams::new());
        let e = canaries_run(&s, matrix(true)).await.unwrap_err();
        assert!(crate::is_not_implemented(&e));
        assert_eq!(e.detail.as_deref(), Some("not-implemented; owner WP-1.7"));
        assert!(e.message.contains("WP-1.5"), "{}", e.message);
    }

    /// C10/C4: `canary --game` is a job over WP-4.1's probe seam (`learned::probe_game`, whose
    /// stub WP-4.1's own file checks): with a renderer the job starts; without one the game must
    /// be in the library. `bench`, `replay` and `diag bundle` are tested in `diag/`.
    #[tokio::test]
    async fn canary_game_probe_starts_a_job_and_the_matrix_rows_start_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let processes = wtm_testkit::fakes::FakePrefixProcesses::new(
            tmp.path().join("logs"),
            wtm_testkit::fixtures::current_session().unwrap(),
        );
        let mut s = Services::for_tests(Seams::new().with_launch_driver(Arc::new(
            wtm_testkit::fakes::FakeLaunchModelDriver::new(processes),
        )));
        s.root = DataRoot::custom(tmp.path().join("data"));
        let game = wtm_model::GameId::steam(588_430);
        let job = canaries_run(
            &s,
            CanaryScopeDto::Game {
                game: game.clone(),
                renderer: Some(RendererId::new("dxmt-0.80").unwrap()),
            },
        )
        .await
        .unwrap();
        assert!(
            s.jobs
                .snapshot()
                .iter()
                .any(|j| j.id == job.job && j.kind == wtm_model::JobKindTag::RunCanaries),
            "the probe runs as a canary job"
        );
        let e = canaries_run(
            &s,
            CanaryScopeDto::Game {
                game,
                renderer: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{e:?}");
        // D10: the canary matrix's rows (none before a run).
        assert!(canary_reports(&s).await.unwrap().is_empty());
    }

    #[test]
    fn canary_rows_are_the_last_run_per_case_of_this_build_and_set() {
        let tmp = tempfile::tempdir().unwrap();
        let set = "ab".repeat(32);
        let report = |unix_ms, verdict: &str| canary_store::StoredReport {
            schema: 1,
            macos_build: "25G83".into(),
            artifact_set: set.clone(),
            runtime: "runtime/sikarugir-11.0_1".into(),
            unix_ms,
            cases: vec![canary_store::StoredCase {
                id: "d3d11tri-dxmt".into(),
                renderer: Some("dxmt-0.80".into()),
                verdict: verdict.into(),
                expected: "pass".into(),
                reason: String::new(),
                elapsed_ms: 1,
                leaks: 0,
                measured: Default::default(),
            }],
        };
        canary_store::record(tmp.path(), &report(1_793_578_287_078, "pass")).unwrap();
        canary_store::record(tmp.path(), &report(1_793_578_288_078, "fail")).unwrap();
        let rows = canary_rows(tmp.path(), "25G83", &set);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].case.as_str(), "d3d11tri-dxmt");
        assert_eq!(rows[0].verdict, CanaryVerdict::Fail);
        assert_eq!(rows[0].renderer.as_ref().unwrap().as_str(), "dxmt-0.80");
        assert_eq!(rows[0].runtime.to_string(), "runtime/sikarugir-11.0_1");
        assert_eq!(rows[0].at, "2026-11-02T00:11:28.078Z");
        assert!(canary_rows(tmp.path(), "25G84", &set).is_empty());
    }

    #[test]
    fn shim_counts_are_registered_and_stale() {
        let r = |exists| wtm_shim::Registration {
            path: "/d/shims/x.app".into(),
            exists,
        };
        assert_eq!(shim_counts(&[r(true), r(false), r(true)]), (3, 1));
        assert_eq!(shim_counts(&[]), (0, 0));
    }

    #[tokio::test]
    async fn canaries_need_their_runtime_installed_and_write_nothing_without_it() {
        let tmp = tempfile::tempdir().unwrap();
        let processes = wtm_testkit::fakes::FakePrefixProcesses::new(
            tmp.path().join("logs"),
            wtm_testkit::fixtures::current_session().unwrap(),
        );
        let mut s = Services::for_tests(Seams::new().with_launch_driver(Arc::new(
            wtm_testkit::fakes::FakeLaunchModelDriver::new(processes),
        )));
        s.root = DataRoot::custom(tmp.path().join("data"));
        let e = canaries_run(&s, matrix(true)).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{e:?}");
        // The step in plain words, which the app shows; the runtime is named in the detail.
        assert!(
            e.message.contains("install the game engine first"),
            "{}",
            e.message
        );
        assert!(!e.message.contains("runtime/"), "{}", e.message);
        let detail = e.detail.clone().unwrap_or_default();
        assert!(
            detail.contains("runtime/sikarugir-11.0_1 is not installed"),
            "{detail}"
        );
        assert!(!tmp.path().join("data").exists());
    }

    #[tokio::test]
    async fn canary_matrix_matches_expectations_when_every_app_answers_as_expected() {
        let w = world();
        let l = Arc::new(ScriptLauncher {
            out: Box::new(|c| Ok(app_lines(c, c.expect != Expect::Fail))),
            launched: Mutex::new(Vec::new()),
        });
        let done = run_with(&w, matrix(true), l.clone()).await.unwrap();
        let JobResult::Canaries(r) = done.result else {
            panic!("{done:?}")
        };
        let m = Matrix::embedded().unwrap();
        let want = m.select(&Selection {
            full: true,
            ..Selection::default()
        });
        assert_eq!(r.cases.len(), want.len());
        assert_eq!(r.unexpected(), 0, "{r:?}");
        assert_eq!(
            r.runtime.as_ref().map(|x| x.as_str()),
            Some("runtime/sikarugir-11.0_1")
        );
        // Every case was launched with its renderer, args and deadline, in file order.
        let launched = l.launched.lock().unwrap();
        assert_eq!(launched.len(), want.len());
        for (got, c) in launched.iter().zip(&want) {
            assert_eq!(got.0, c.id);
            assert_eq!(got.1.as_ref(), c.renderer());
            assert_eq!(got.2, c.args);
            assert_eq!(got.3, c.timeout_s);
        }
        // The run is stored per macOS build.
        let last = canary_store::last(&w.s.root.data).unwrap();
        assert_eq!(last.total as usize, want.len());
        assert_eq!(last.unexpected, 0);
    }

    #[tokio::test]
    async fn an_unexpected_pass_and_a_readback_mismatch_both_count() {
        let w = world();
        let l = Arc::new(ScriptLauncher {
            // Everything passes, the known-FAIL rows included; the d3d9rb x64 GL case loses its
            // pixels at the last readback, yet prints PASS (the judge must not believe it).
            out: Box::new(|c| {
                let mut v = app_lines(c, true);
                if c.id == "risk-sik-d3d9rb-wined3d-gl" {
                    for l in v.iter_mut().filter(|l| l.starts_with("readback_last=")) {
                        *l = l.replace(" ok", " MISMATCH");
                    }
                    assert!(v.iter().any(|l| l == "PASS d3d9"), "{v:?}");
                }
                Ok(v)
            }),
            launched: Mutex::new(Vec::new()),
        });
        let done = run_with(&w, matrix(true), l).await.unwrap();
        let JobResult::Canaries(r) = done.result else {
            panic!()
        };
        let m = Matrix::embedded().unwrap();
        let expected_fails = m
            .select(&Selection {
                full: true,
                ..Selection::default()
            })
            .iter()
            .filter(|c| c.expect == Expect::Fail)
            .count();
        assert!(expected_fails > 0);
        assert_eq!(r.unexpected() as usize, expected_fails + 1, "{r:?}");
        let rb = r
            .cases
            .iter()
            .find(|c| c.case.as_str() == "risk-sik-d3d9rb-wined3d-gl")
            .unwrap();
        assert!(!rb.passed && !rb.matches_expectation());
        // The case carries its reason, the program's fps and its leak count to the CLI
        // (contract-changes "WP-1.7" item 1); a PASS has no reason.
        assert!(
            rb.reason
                .as_deref()
                .is_some_and(|x| x.contains("readback mismatch: last")),
            "{rb:?}"
        );
        assert_eq!(rb.fps_milli, Some(120_000));
        assert_eq!(rb.leaks, 0);
        let passed = r.cases.iter().find(|c| c.passed).unwrap();
        assert_eq!(passed.reason, None, "{passed:?}");
        let last = canary_store::last(&w.s.root.data).unwrap();
        let text = std::fs::read_to_string(&last.report).unwrap();
        assert!(text.contains("readback mismatch: last"), "{text}");
    }

    /// Reports `ran` as the renderer of case `id` (the planner fell back), the case's own for the
    /// rest.
    struct FallsBack {
        inner: ScriptLauncher,
        id: &'static str,
        ran: &'static str,
    }

    #[async_trait]
    impl CanaryLauncher for FallsBack {
        async fn launch(&self, case: &Case, exe: &Path) -> Result<Launched, CoreError> {
            let mut l = self.inner.launch(case, exe).await?;
            if case.id == self.id {
                l.renderer = Some(RendererId::new(self.ran).unwrap());
            }
            Ok(l)
        }
    }

    #[tokio::test]
    async fn a_case_run_on_another_renderer_fails_the_run_whatever_its_verdict() {
        let w = world();
        let m = Matrix::embedded().unwrap();
        // An expected-FAIL row: its fallback FAILs too, which alone would match.
        let id = "sik-d3d9-wined3dvk";
        assert_eq!(m.case(id).unwrap().expect, Expect::Fail);
        let l = Arc::new(FallsBack {
            inner: ScriptLauncher {
                out: Box::new(|c| Ok(app_lines(c, c.expect != Expect::Fail))),
                launched: Mutex::new(Vec::new()),
            },
            id,
            ran: "wined3d-gl",
        });
        let e = start_canaries_in(
            &w.s,
            matrix(true),
            l.clone(),
            false,
            w.apps.clone(),
            vec![w.s.root.data.clone()],
            None,
        )
        .unwrap();
        let e = w.s.jobs.wait(e.job).await.unwrap_err();
        assert!(
            e.message.contains(
                "1 case(s) did not run on their renderer, so the run does not count: \
                 sik-d3d9-wined3dvk ran on wined3d-gl, not on its renderer wined3d-vk"
            ),
            "{e:?}"
        );
        // Every case still ran and is stored, the wrong one with why it does not count.
        assert_eq!(
            l.inner.launched.lock().unwrap().len(),
            m.select(&Selection {
                full: true,
                ..Selection::default()
            })
            .len()
        );
        let last = canary_store::last(&w.s.root.data).unwrap();
        let text = std::fs::read_to_string(&last.report).unwrap();
        assert!(
            text.contains("does not count: sik-d3d9-wined3dvk ran on wined3d-gl"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn the_validation_set_runs_short_windows_and_a_missing_step_fails_only_its_cases() {
        let w = world();
        let l = Arc::new(ScriptLauncher {
            out: Box::new(|c| Ok(app_lines(c, true))),
            launched: Mutex::new(Vec::new()),
        });
        let done = run_with(&w, matrix(false), l.clone()).await.unwrap();
        let JobResult::Canaries(r) = done.result else {
            panic!()
        };
        assert!(!r.cases.is_empty());
        assert_eq!(r.unexpected(), 0);
        for (_, _, args, _) in l.launched.lock().unwrap().iter() {
            let s = args.join(" ");
            assert!(s.contains("--width 320 --height 180"), "{s}");
        }
        // A launch step this build lacks fails only the cases that need it, as not run, naming
        // its owner; the rest still run.
        let l = Arc::new(ScriptLauncher {
            out: Box::new(|c| {
                if c.renderer()
                    .is_some_and(|r| r.as_str().starts_with("winemetalgl"))
                {
                    Err(crate::not_implemented(
                        "reconciling prefix ops (wtm_prefix::reconcile)",
                        "WP-1.2",
                    ))
                } else {
                    Ok(app_lines(c, c.expect != Expect::Fail))
                }
            }),
            launched: Mutex::new(Vec::new()),
        });
        let done = run_with(&w, matrix(true), l).await.unwrap();
        let JobResult::Canaries(r) = done.result else {
            panic!()
        };
        let wmgl: Vec<&CanaryCase> = r
            .cases
            .iter()
            .filter(|c| {
                c.renderer
                    .as_ref()
                    .is_some_and(|x| x.as_str().starts_with("winemetalgl"))
            })
            .collect();
        assert!(!wmgl.is_empty());
        assert!(wmgl.iter().all(|c| !c.passed));
        let want = wmgl
            .iter()
            .filter(|c| c.expected == Expectation::Pass)
            .count();
        assert!(want > 0);
        assert_eq!(r.unexpected() as usize, want, "{r:?}");
        let last = canary_store::last(&w.s.root.data).unwrap();
        let text = std::fs::read_to_string(&last.report).unwrap();
        assert!(
            text.contains("not run: not implemented in this build: reconciling prefix ops"),
            "{text}"
        );
        assert!(text.contains("(owner WP-1.2)"), "{text}");
        // Any other launch error is that case's failure.
        let l = Arc::new(ScriptLauncher {
            out: Box::new(|_| Err(CoreError::internal("boom"))),
            launched: Mutex::new(Vec::new()),
        });
        let done = run_with(&w, matrix(false), l).await.unwrap();
        let JobResult::Canaries(r) = done.result else {
            panic!()
        };
        assert!(r.cases.iter().all(|c| !c.passed));
    }

    #[tokio::test]
    async fn a_case_whose_app_refuses_a_missing_env_fails_as_not_run() {
        // int/m1 before WP-1.2's runtime facts: mfplay finds no GST_REGISTRY and stops before
        // Media Foundation (its own line); the job counts it, and the reason says it did not run.
        let w = world();
        let l = Arc::new(ScriptLauncher {
            out: Box::new(|c| {
                if c.args.iter().any(|a| a == "--require-env") {
                    Ok(vec![
                        "program=mfplay.exe".into(),
                        "FAIL mf not run: GST_REGISTRY is not set in this process's environment"
                            .into(),
                    ])
                } else {
                    Ok(app_lines(c, c.expect != Expect::Fail))
                }
            }),
            launched: Mutex::new(Vec::new()),
        });
        let done = run_with(&w, matrix(true), l.clone()).await.unwrap();
        let JobResult::Canaries(r) = done.result else {
            panic!()
        };
        let mf: Vec<&CanaryCase> = r
            .cases
            .iter()
            .filter(|c| c.case.as_str().starts_with("risk-sik-mf-"))
            .collect();
        assert_eq!(mf.len(), 2);
        assert!(mf.iter().all(|c| !c.passed && !c.matches_expectation()));
        assert_eq!(r.unexpected(), 2, "only the two R7 cases: {r:?}");
        // They were launched with the flag that makes mfplay check its own environment.
        let launched = l.launched.lock().unwrap();
        let mf_args: Vec<&Vec<String>> = launched
            .iter()
            .filter(|(id, ..)| id.starts_with("risk-sik-mf-"))
            .map(|(_, _, args, _)| args)
            .collect();
        assert_eq!(mf_args.len(), 2);
        for a in mf_args {
            assert!(
                a.ends_with(&["--require-env".into(), "GST_REGISTRY".into()]),
                "{a:?}"
            );
        }
        let last = canary_store::last(&w.s.root.data).unwrap();
        let text = std::fs::read_to_string(&last.report).unwrap();
        assert!(
            text.contains("mf not run: GST_REGISTRY is not set"),
            "{text}"
        );
        assert_eq!(last.unexpected, 2);
    }

    #[tokio::test]
    async fn canary_scopes_outside_the_matrix_are_refused() {
        let w = world();
        let l = Arc::new(ScriptLauncher {
            out: Box::new(|c| Ok(app_lines(c, true))),
            launched: Mutex::new(Vec::new()),
        });
        let other = CanaryScopeDto::Matrix {
            runtime: Some("runtime/gcenx-wine-devel-11.21".parse().unwrap()),
            renderer: None,
            fullscreen: false,
            full: true,
        };
        let e = run_with(&w, other, l.clone()).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
        let t = CanaryScopeDto::Template {
            template: "tmpl-67e29fb3-r1".parse().unwrap(),
        };
        assert!(crate::is_not_implemented(
            &run_with(&w, t, l).await.unwrap_err()
        ));
    }

    /// Real child processes, reported as Wine images while they run (reaped by the test).
    struct TwoWines {
        procs: Mutex<Vec<(std::process::Child, String)>>,
    }
    impl TwoWines {
        fn running(&self) -> Vec<(u32, String)> {
            let mut procs = self.procs.lock().unwrap();
            procs
                .iter_mut()
                .filter_map(|(c, img)| {
                    matches!(c.try_wait(), Ok(None)).then(|| (c.id(), img.clone()))
                })
                .collect()
        }
    }
    impl wtm_diag::probe::Probe for TwoWines {
        fn macos(&self) -> Result<wtm_diag::probe::MacInfo, String> {
            Err("not probed".into())
        }
        fn rosetta(&self) -> wtm_diag::rosetta::Verdict {
            wtm_diag::rosetta::Verdict {
                state: wtm_diag::rosetta::State::Unknown,
                detail: "not probed".into(),
            }
        }
        fn fs_type(&self, _: &Path) -> Result<String, String> {
            Err("not probed".into())
        }
        fn free_bytes(&self, _: &Path) -> Result<u64, String> {
            Err("not probed".into())
        }
        fn screen_locked(&self) -> Result<bool, String> {
            Err("not probed".into())
        }
        fn displays(&self) -> Result<Vec<wtm_diag::probe::DisplayInfo>, String> {
            Err("not probed".into())
        }
        fn images(&self) -> Result<Vec<(u32, String)>, String> {
            Ok(self.running())
        }
        fn cwds(&self) -> Result<Vec<(u32, String)>, String> {
            Ok(Vec::new())
        }
        fn processes(&self) -> Result<std::collections::BTreeMap<u32, String>, String> {
            Ok(self
                .running()
                .into_iter()
                .map(|(p, _)| (p, "wine64-preloader".to_owned()))
                .collect())
        }
        fn process_groups(&self) -> Result<std::collections::BTreeMap<u32, i32>, String> {
            Ok(std::collections::BTreeMap::new())
        }
        fn floods(&self, _: std::time::Duration) -> Result<Vec<wtm_diag::flood::Flood>, String> {
            Ok(Vec::new())
        }
    }
    /// `doctor --kill-leaks` never kills while another live process holds the dev Wine lock
    /// (its Wine processes may be another worktree's run, which no journal row claims), and it
    /// leaves that lock alone. (The kill itself is not run here: with a free lock it would scan
    /// the real `$DEV`.)
    #[tokio::test]
    async fn kill_leaks_is_refused_while_another_process_holds_the_dev_wine_lock() {
        use wtm_store::devlock::{Host as _, LockPath, Owner, SystemHost};
        let w = world();
        let tmp = tempfile::tempdir().unwrap();
        let path = LockPath::new("wine", tmp.path().join("wine.lock")).unwrap();
        let mut other = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        std::fs::create_dir(path.dir()).unwrap();
        let owner = Owner {
            pid: other.id(),
            boot: SystemHost::new().boot_time().unwrap(),
            worktree: "/elsewhere".into(),
            cmd: Some("cargo xtask it (another worktree)".into()),
            started: None,
        };
        std::fs::write(path.owner_file(), owner.render()).unwrap();
        let e = kill_leaks(&w.s, Some(path.clone())).await.unwrap_err();
        let _ = other.kill();
        let _ = other.wait();
        assert_eq!(e.kind, wtm_model::ErrorKind::Busy, "{e:?}");
        assert!(e.message.contains("nothing was stopped"), "{}", e.message);
        for dev_word in ["lock", "Wine", "$DEV", "`"] {
            assert!(!e.message.contains(dev_word), "{dev_word}: {}", e.message);
        }
        let detail = e.detail.clone().unwrap_or_default();
        assert!(detail.contains("dev Wine lock"), "{detail}");
        assert!(path.dir().is_dir() && path.owner_file().is_file());
        let kept = std::fs::read_to_string(path.owner_file()).unwrap();
        assert!(kept.contains("another worktree"), "{kept}");
    }

    /// The kill path of `doctor --kill-leaks` (no dev lock), through a probe that lists only this
    /// test's own two processes: the one whose Wine image lies under the data root is SIGKILLed
    /// and counted, the one whose image lies outside every leak root is left alone.
    #[tokio::test]
    async fn kill_leaks_kills_the_leaks_under_the_roots_and_counts_them() {
        let w = world();
        std::fs::create_dir_all(&w.s.root.data).unwrap();
        let data = std::fs::canonicalize(&w.s.root.data).unwrap();
        let under = data.join("runtimes/r/lib/wine/x86_64-unix/ntdll.so");
        let outside = "/nowhere-wintomac-test/lib/wine/x86_64-unix/ntdll.so".to_owned();
        let spawn = || {
            std::process::Command::new("/bin/sleep")
                .arg("30")
                .spawn()
                .unwrap()
        };
        let (leak, other) = (spawn(), spawn());
        let (leak_pid, other_pid) = (leak.id(), other.id());
        let probe = Arc::new(TwoWines {
            procs: Mutex::new(vec![(leak, under.display().to_string()), (other, outside)]),
        });
        let n = kill_leaks_with(&w.s, None, probe.clone()).await;
        let running: Vec<u32> = probe.running().into_iter().map(|(p, _)| p).collect();
        for (c, _) in probe.procs.lock().unwrap().iter_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
        assert_eq!(n.unwrap(), 1);
        assert!(!running.contains(&leak_pid), "the leak was killed");
        assert!(
            running.contains(&other_pid),
            "outside the roots: left alone"
        );
    }

    /// A [`wtm_store::devlock::Host`] that is this machine except for its environment.
    struct EnvHost {
        sys: wtm_store::devlock::SystemHost,
        env: Vec<(&'static str, std::path::PathBuf)>,
    }
    impl wtm_store::devlock::Host for EnvHost {
        fn boot_time(&self) -> Result<u64, wtm_store::devlock::LockError> {
            self.sys.boot_time()
        }
        fn pid_alive(&self, pid: u32) -> bool {
            self.sys.pid_alive(pid)
        }
        fn now(&self) -> std::time::SystemTime {
            self.sys.now()
        }
        fn sleep(&self, d: std::time::Duration) {
            self.sys.sleep(d);
        }
        fn pid(&self) -> u32 {
            self.sys.pid()
        }
        fn env(&self, key: &str) -> Option<std::ffi::OsString> {
            self.env
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone().into_os_string())
        }
    }

    /// WP-4.5.2 second review: "Stop Leftover Programs" in a debug app (or `doctor --kill-leaks`
    /// from a shell) without `WINTOMAC_DEV_WINE_LOCK` takes `$DEV/wine.lock` on every
    /// non-production root: a custom root's leak roots include all of `$DEV`, and the Dev root is
    /// shared by every worktree. Production takes no lock unless the variable is set, as before.
    #[test]
    fn kill_lock_is_the_dev_wine_lock_on_every_non_production_root() {
        use wtm_store::devlock::{LockKind, SystemHost};
        let tmp = tempfile::tempdir().unwrap();
        let dev = tmp.path().join("dev");
        std::fs::create_dir_all(&dev).unwrap();
        let explicit = tmp.path().join("elsewhere/wine.lock");
        let host = |env: Vec<(&'static str, PathBuf)>| EnvHost {
            sys: SystemHost::new(),
            env,
        };
        let only_dev = host(vec![("WINTOMAC_DEV", dev.clone())]);
        let with_var = host(vec![
            ("WINTOMAC_DEV", dev.clone()),
            ("WINTOMAC_DEV_WINE_LOCK", explicit.clone()),
        ]);
        assert!(
            kill_lock(DataKind::Production, &only_dev)
                .unwrap()
                .is_none()
        );
        let p = kill_lock(DataKind::Production, &with_var).unwrap().unwrap();
        assert_eq!(p.dir(), explicit.as_path());
        for kind in [DataKind::Dev, DataKind::Custom] {
            let p = kill_lock(kind, &only_dev).unwrap().unwrap();
            assert_eq!(p.dir(), dev.join("wine.lock").as_path(), "{kind:?}");
            // The wine kind, so a `cargo xtask with-lock wine` parent is re-entered.
            assert_eq!(p.kind(), Some(LockKind::Wine), "{kind:?}");
            let p = kill_lock(kind, &with_var).unwrap().unwrap();
            assert_eq!(p.dir(), explicit.as_path(), "{kind:?}");
        }
        // A `$DEV` that does not exist, or no home to find it in: nothing there to spare, and no
        // lock (nor its directory) is created.
        let absent = tmp.path().join("no-dev");
        let none_there = host(vec![("WINTOMAC_DEV", absent.clone())]);
        assert!(kill_lock(DataKind::Custom, &none_there).unwrap().is_none());
        assert!(!absent.exists());
        assert!(
            kill_lock(DataKind::Dev, &host(Vec::new()))
                .unwrap()
                .is_none()
        );
        // A variable that names no usable path is refused in plain words; nothing is killed.
        let bad = host(vec![(
            "WINTOMAC_DEV_WINE_LOCK",
            PathBuf::from("relative/wine.lock"),
        )]);
        for kind in [DataKind::Production, DataKind::Dev] {
            let e = kill_lock(kind, &bad).unwrap_err();
            assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput, "{e:?}");
            assert!(e.message.contains("nothing was stopped"), "{}", e.message);
        }
    }

    /// With the variable unset on a non-production root, a `$DEV/wine.lock` that another live
    /// process (another worktree's `cargo xtask it`) holds refuses the kill: the leak under the
    /// data root keeps running and the lock stays its owner's.
    #[tokio::test]
    async fn kill_leaks_without_the_variable_is_refused_while_dev_wine_lock_is_held() {
        use wtm_store::devlock::{Host as _, Owner, SystemHost};
        let w = world();
        assert_ne!(w.s.root.kind, DataKind::Production);
        let tmp = tempfile::tempdir().unwrap();
        let dev = tmp.path().join("dev");
        std::fs::create_dir_all(&dev).unwrap();
        let lock = kill_lock(
            w.s.root.kind,
            &EnvHost {
                sys: SystemHost::new(),
                env: vec![("WINTOMAC_DEV", dev.clone())],
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(lock.dir(), dev.join("wine.lock").as_path());
        let mut holder = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        std::fs::create_dir(lock.dir()).unwrap();
        let owner = Owner {
            pid: holder.id(),
            boot: SystemHost::new().boot_time().unwrap(),
            worktree: "/elsewhere".into(),
            cmd: Some("cargo xtask it (another worktree)".into()),
            started: None,
        };
        std::fs::write(lock.owner_file(), owner.render()).unwrap();
        std::fs::create_dir_all(&w.s.root.data).unwrap();
        let data = std::fs::canonicalize(&w.s.root.data).unwrap();
        let leak = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let leak_pid = leak.id();
        let probe = Arc::new(TwoWines {
            procs: Mutex::new(vec![(
                leak,
                data.join("runtimes/r/lib/wine/x86_64-unix/ntdll.so")
                    .display()
                    .to_string(),
            )]),
        });
        let r = kill_leaks_with(&w.s, Some(lock.clone()), probe.clone()).await;
        let running: Vec<u32> = probe.running().into_iter().map(|(p, _)| p).collect();
        for (c, _) in probe.procs.lock().unwrap().iter_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = holder.kill();
        let _ = holder.wait();
        let e = r.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Busy, "{e:?}");
        assert!(running.contains(&leak_pid), "nothing was killed");
        let kept = std::fs::read_to_string(lock.owner_file()).unwrap();
        assert!(kept.contains("another worktree"), "{kept}");
    }

    #[tokio::test]
    async fn doctor_leaks_runs_the_process_checks_only() {
        let w = world();
        let r = doctor(
            &w.s,
            DoctorOptions {
                leaks: true,
                ..DoctorOptions::default()
            },
        )
        .await
        .unwrap();
        let ids: Vec<&str> = r.checks.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["leaks", "staging"]);
        assert_eq!((r.installed, r.staging_leftovers), (0, 0));
        assert_eq!(r.reindexed, None);
        // A fresh root gets no store from doctor.
        assert!(!w.s.root.data.join("state.sqlite").exists());
    }

    /// The paths whose entry differs between two [`tree_state`]s (added, removed or changed).
    fn changed<K: Ord + Clone, V: PartialEq>(
        a: &std::collections::BTreeMap<K, V>,
        b: &std::collections::BTreeMap<K, V>,
    ) -> Vec<K> {
        let mut out: Vec<K> = a
            .iter()
            .filter(|(k, v)| b.get(*k) != Some(*v))
            .map(|(k, _)| k.clone())
            .collect();
        out.extend(b.keys().filter(|k| !a.contains_key(*k)).cloned());
        out
    }

    /// Every entry under `root` (directories included): kind, length, file bytes and mtime.
    fn tree_state(
        root: &Path,
    ) -> std::collections::BTreeMap<PathBuf, (bool, u64, Vec<u8>, std::time::SystemTime)> {
        let mut out = std::collections::BTreeMap::new();
        let mut todo = vec![root.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                let m = std::fs::symlink_metadata(&p).unwrap();
                let bytes = if m.is_file() {
                    std::fs::read(&p).unwrap()
                } else {
                    Vec::new()
                };
                if m.is_dir() {
                    todo.push(p.clone());
                }
                out.insert(p, (m.is_dir(), m.len(), bytes, m.modified().unwrap()));
            }
        }
        out
    }

    /// Finding 32: a leak check on a root whose store is a migration behind, with a tree the
    /// index does not know and a staging leftover, reports both and changes nothing on disk
    /// (no migration, no `-wal`, no index row, no cleanup); an open store then agrees on the counts.
    #[tokio::test]
    async fn doctor_leaks_leaves_an_old_store_byte_identical() {
        use wtm_model::{ArtifactRef, CatalogRev, Digest, Provenance, SourceStatus, Verification};
        use wtm_store::{Receipt, ReceiptSource, TreeManifest};
        let w = world();
        let paths = store_paths(&w.s);
        let all = wtm_store::db::migrations();
        drop(wtm_store::StateDb::open_with(&paths.state_db(), &all[..all.len() - 1]).unwrap());
        let r = ArtifactRef {
            id: "renderer/moltenvk-1.4.2".parse().unwrap(),
            version: "1.4.2".into(),
            sha256: Digest([7; 32]),
        };
        let tree = paths.artifact_dir(&r);
        std::fs::create_dir_all(tree.join("lib")).unwrap();
        std::fs::write(tree.join("lib/x"), b"x").unwrap();
        let m = TreeManifest::hash_tree(&tree, &|| false).unwrap();
        m.write(&tree).unwrap();
        Receipt {
            schema: Receipt::SCHEMA,
            artifact: r.clone(),
            kind: r.id.kind(),
            installed_at: 1,
            catalog_rev: Some(CatalogRev::new("2026-11-02.2").unwrap()),
            source: ReceiptSource::ImportLocal,
            archive_size: 1,
            unix_arch: None,
            tree: m.summary(),
            provenance: Provenance {
                urls: vec!["https://example.invalid/m.tar.xz".into()],
                verification: Verification::UpstreamDigest,
                first_seen: None,
                licence: "Apache-2.0".into(),
                source: SourceStatus::Missing {
                    note: "test".into(),
                },
                redistributable: false,
            },
            transform: None,
        }
        .write(&tree)
        .unwrap();
        std::fs::create_dir_all(w.s.root.data.join("staging/01J0-left")).unwrap();
        let before = tree_state(&w.s.root.data);
        let r = doctor(
            &w.s,
            DoctorOptions {
                leaks: true,
                ..DoctorOptions::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            changed(&before, &tree_state(&w.s.root.data)),
            Vec::<PathBuf>::new()
        );
        let ids: Vec<&str> = r.checks.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["leaks", "staging"]);
        assert_eq!((r.installed, r.staging_leftovers), (1, 1));
        // Parity with the store (the drift guard of `read_artifacts`).
        let store = wtm_store::Store::open(paths).unwrap();
        assert_eq!(store.installed().unwrap().len(), 1);
        assert_eq!(store.staging_entries().unwrap(), 1);
    }

    #[tokio::test]
    async fn doctor_reindex_rebuilds_the_store_index_then_reports() {
        let w = world();
        let opts = |leaks| DoctorOptions {
            leaks,
            reindex: true,
            ..DoctorOptions::default()
        };
        let r = doctor(&w.s, opts(true)).await.unwrap();
        assert_eq!(r.reindexed, Some(0));
        assert!(w.s.root.data.join("state.sqlite").is_file());
        // The store now exists, so its staging count is the report's.
        std::fs::create_dir_all(w.s.root.data.join("staging/01J0-left")).unwrap();
        let r = doctor(&w.s, opts(true)).await.unwrap();
        assert_eq!((r.reindexed, r.staging_leftovers), (Some(0), 1));
        let r = doctor(&w.s, DoctorOptions::default()).await.unwrap();
        let artifacts = r.checks.iter().find(|c| c.id == "artifacts").unwrap();
        assert_eq!(artifacts.status, CheckStatus::Ok, "{artifacts:?}");
    }

    #[test]
    fn live_sessions_claim_their_prefix_leader_and_server_until_orphaned() {
        use wtm_model::{
            Digest, GameId, LaunchModel, ProcRef, SessionId, SessionKind, SessionState, SyncMode,
        };
        use wtm_supervisor::journal::Owner;
        use wtm_testkit::fixtures;
        let tmp = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(&tmp.path().join("data"));
        let row = |id: &str, slug: &str, state: SessionState, leader: i32, owner: i32| {
            let prefix =
                fixtures::scratch_prefix(&tmp.path().join("prefixes"), slug, &rt, SyncMode::Msync)
                    .unwrap();
            let dir = tmp.path().join("sessions").join(id);
            SessionRecord {
                schema: SessionRecord::SCHEMA,
                id: SessionId::new(id).unwrap(),
                state,
                kind: SessionKind::Game,
                game: Some(GameId::local("00000000-0000-4000-8000-000000000064").unwrap()),
                title: "hello64".into(),
                exe: "C:\\t\\hello64.exe".into(),
                prefix: prefix.meta.id.clone(),
                renderer: None,
                launch_model: LaunchModel::Plain,
                log: fixtures::path(dir.join("wine.log")),
                dir: fixtures::path(&dir),
                leader: Some(ProcRef {
                    pid: leader,
                    start_time: 7,
                }),
                pgid: Some(leader),
                wineserver: Some(ProcRef {
                    pid: leader + 1,
                    start_time: 7,
                }),
                owner: Owner {
                    pid: owner,
                    start_time: 7,
                },
                plan_inputs_hash: Digest([3; 32]),
                started_at_us: 1,
                spawned_at_us: None,
                first_window_at_us: None,
                ended_at_us: None,
                installed_prefix: prefix,
                runtime: rt.clone(),
                outcome: None,
            }
        };
        let rows = vec![
            // Live, owner alive.
            row(
                "01JC0000000000000000000001",
                "a",
                SessionState::Starting,
                100,
                1,
            ),
            // Live in the journal, but owner and leader are gone: orphaned.
            row(
                "01JC0000000000000000000002",
                "b",
                SessionState::Starting,
                200,
                2,
            ),
            // Ended.
            row(
                "01JC0000000000000000000003",
                "c",
                SessionState::Exited {
                    outcome: wtm_model::Outcome::CleanExit { code: 0 },
                },
                300,
                1,
            ),
        ];
        let want_prefix = rows[0].prefix.clone();
        let c = live_claims(rows, Vec::new(), &|pid, _| pid == 1);
        assert_eq!(c.prefixes.into_iter().collect::<Vec<_>>(), [want_prefix]);
        assert_eq!(c.pids.into_iter().collect::<Vec<_>>(), [100, 101]);
        assert_eq!(c.pgids.into_iter().collect::<Vec<_>>(), [100]);
        assert!(live_claims(Vec::new(), Vec::new(), &|_, _| true).is_empty());
    }

    /// A non-session host (the Steam client host's `PrefixProcesses::spawn`, a template build)
    /// has no journal row: its host claim is what keeps `doctor` from calling its processes
    /// leaks, while its owner or one of its processes runs (review of int/m1).
    #[test]
    fn host_claims_cover_processes_no_session_holds() {
        use wtm_model::ProcRef;
        use wtm_supervisor::journal::Owner;
        let claim = |prefix: &str, owner: i32, procs: &[i32], server: Option<i32>| HostClaim {
            schema: HostClaim::SCHEMA,
            prefix: wtm_model::PrefixId::new(prefix).unwrap(),
            owner: Owner {
                pid: owner,
                start_time: 7,
            },
            procs: procs
                .iter()
                .map(|p| ProcRef {
                    pid: *p,
                    start_time: 7,
                })
                .collect(),
            wineserver: server.map(|pid| ProcRef { pid, start_time: 7 }),
            pgids: procs.to_vec(),
            pfx: PathBuf::from(format!("/d/prefixes/{prefix}/pfx")),
            server_dir: Some(PathBuf::from(format!(
                "/private/tmp/.wine-501/server-{owner}"
            ))),
        };
        let alive = |pid: i32, _| matches!(pid, 1 | 300 | 400 | 401);
        let hosts = vec![
            // The app (pid 1) hosts the Steam prefix: the client and its wineserver.
            claim("steam-local-67e29fb3", 1, &[300], Some(301)),
            // A CLI that started a client and exited: the client still runs, so it holds.
            claim("g-quake-67e29fb3", 2, &[400], Some(402)),
            // Owner and processes gone (the wineserver alone keeps nothing): stale.
            claim("g-stale-67e29fb3", 3, &[500], Some(401)),
        ];
        let c = live_claims(Vec::new(), hosts, &alive);
        assert_eq!(
            c.prefixes.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
            ["g-quake-67e29fb3", "steam-local-67e29fb3"]
        );
        assert_eq!(c.pids.into_iter().collect::<Vec<_>>(), [300, 301, 400, 402]);
        assert_eq!(c.pgids.into_iter().collect::<Vec<_>>(), [300, 400]);
        assert_eq!(
            c.dirs,
            [
                PathBuf::from("/d/prefixes/steam-local-67e29fb3/pfx"),
                PathBuf::from("/private/tmp/.wine-501/server-1"),
                PathBuf::from("/d/prefixes/g-quake-67e29fb3/pfx"),
                PathBuf::from("/private/tmp/.wine-501/server-2"),
            ]
        );
    }
}
