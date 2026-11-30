//! The dev Wine lock (ARCHITECTURE §7.2 "Dev Wine lock", §19, MILESTONES WP-1.5 task 2).
//!
//! - Taken through `wtm_store::devlock::acquire_or_join` before the first wineserver starts: it
//!   honours `WINTOMAC_DEV_WINE_LOCK_HELD` (a parent `cargo xtask with-lock wine`) and joins a
//!   `wtm_it::WineCase` holding the same lock in this process.
//! - **R27**: a fresh (not re-entrant) holder then waits up to `quiet_wait` (30 s) for no Wine
//!   image (`ntdll.so`, `wineserver`) mapped under the lock's directory, read with the supervisor's
//!   own process inspection ([`crate::os::Os`]); otherwise it gives the lock back and fails `Busy`
//!   (it never kills: those processes are not its own). Re-adoption (§7.6) passes the processes
//!   of the journaled session it takes over as [`Claims`] (its process group and wineserver):
//!   they are the session a killed host left running, not an earlier holder's leftovers
//!   (WP-1.10).
//! - Released only after the last host has drained and a leak sweep came back clean; when
//!   processes outlive SIGKILL the lock is kept (stale once this process exits).
//! - **Level, not edge** (fix/m3-small item 4, M3 sitting rows 33, 37 and 45): while the lock is
//!   held and no operation is in flight, the monitor also gives it back once nothing of ours has
//!   run for `Timings::lock_idle_grace` (5 s; [`DevLock::idle_long_enough`]), not only when it saw
//!   a process or the wineserver end itself. A stop's own waits reap and forget those ends first:
//!   `kill_server`'s wait (`live_server` clears the host's server) and `stop_rung`'s `wait_gone`
//!   (it reaps the client), and so does a `PrefixProcesses::server` caller (the dependencies
//!   stage's `end_idle_server`). So a long-lived holder (the app) kept the lock after the Steam
//!   client's idle stop until it quit.
//! - **An operation keeps it between its steps** (review of fix/m3-small): a stop gives nothing
//!   back by itself. The grace is longer than the gap between a stop and the next start of one
//!   operation (the Steam client's bootstrap and its restart, `repair`, the dependencies stage
//!   after `end_idle_server`, a template build, a migration, probes in a clone), so another holder
//!   cannot take the lock in that gap and leave the operation's next step waiting up to 30 min.
//! - **A process about to end** gives it back at once: `PrefixProcesses::release_idle`, which
//!   the core's `stop_idle_steam_client` (the app's quit, the end of a CLI `run`) calls last. The
//!   app ends with AppKit's `exit`, so [`DevLock::finish`] never runs there, and the lock was left
//!   with a dead owner.

use crate::config::DevLockPolicy;
use crate::os::Os;
use crate::procs::Snapshot;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use wtm_model::CoreError;
use wtm_store::devlock::{self, AcquireOptions, LockGuard, LockKind, LockPath, SystemHost};

/// The lock and the count of operations that need it.
pub(crate) struct DevLock {
    policy: DevLockPolicy,
    quiet_wait: Duration,
    /// `Timings::lock_idle_grace` ([`DevLock::idle_long_enough`]).
    idle_grace: Duration,
    /// Since when the level check has found the lock held, no op in flight and nothing running.
    idle_since: std::sync::Mutex<Option<Instant>>,
    guard: tokio::sync::Mutex<Option<LockGuard>>,
    active: Arc<AtomicUsize>,
}

/// Held while an operation may start Wine processes; the lock is never released under one.
pub(crate) struct OpGuard(Arc<AtomicUsize>);

impl Drop for OpGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Processes a holder takes over and the quiet check therefore ignores: a re-adopted (or
/// orphaned) journal session's process group, its wineserver, and every client of that server
/// (a mapping under its server directory, `/private/tmp/.wine-<uid>/server-<dev>-<inode>`: Wine's
/// helpers `services.exe`, `winedevice.exe`, `plugplay.exe`, `svchost.exe` run in their own
/// process groups, measured in WP-1.10) (§7.5, §7.6). A holder with claims does not queue for the
/// lock either (`no_wait`): re-adoption runs at every core start, so a CLI command must not wait
/// up to 30 min behind another worktree's Wine run; it fails `busy`, and the next start tries
/// again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Claims {
    pub(crate) pgids: std::collections::BTreeSet<i32>,
    pub(crate) pids: std::collections::BTreeSet<i32>,
    pub(crate) server_dirs: Vec<std::path::PathBuf>,
    pub(crate) no_wait: bool,
}

impl Claims {
    fn covers(
        &self,
        p: Option<&crate::os::ProcInfo>,
        pid: i32,
        maps: &[std::path::PathBuf],
    ) -> bool {
        self.pids.contains(&pid)
            || p.is_some_and(|p| self.pgids.contains(&p.pgid))
            || maps
                .iter()
                .any(|m| self.server_dirs.iter().any(|d| m.starts_with(d)))
    }
}

/// Whether no Wine image is mapped under `scope` (the R27 quiet check), waiting up to `within`.
/// Processes `claims` covers do not count.
pub(crate) fn quiet_under(
    os: &dyn Os,
    scope: &std::path::Path,
    within: Duration,
    claims: &Claims,
) -> Result<(), String> {
    let me = i32::try_from(std::process::id()).unwrap_or(0);
    let start = Instant::now();
    loop {
        let snap = match (os.processes(), os.mappings()) {
            (Ok(p), Ok(m)) => Snapshot::new(p, Vec::new(), m),
            (Err(e), _) | (_, Err(e)) => {
                return Err(format!("cannot check for running Wine processes: {e}"));
            }
        };
        let mut busy = snap.wine_images_under(scope, me);
        busy.retain(|p| {
            let maps = snap.maps.get(p).map(Vec::as_slice).unwrap_or_default();
            !claims.covers(snap.procs.get(p), *p, maps)
        });
        if busy.is_empty() {
            return Ok(());
        }
        if start.elapsed() >= within {
            let list: Vec<String> = busy
                .iter()
                .map(|p| {
                    let args = snap.procs.get(p).map(|x| x.args.as_str()).unwrap_or("");
                    format!("pid {p} ({args})")
                })
                .collect();
            return Err(format!(
                "Wine processes are still running under {} although the Wine lock was free \
                 (an earlier holder's leftovers?): {}; end them (`wineserver -k` with their \
                 WINEPREFIX, then `jmac doctor --leaks`)",
                scope.display(),
                list.join(", ")
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

impl DevLock {
    pub(crate) fn new(
        policy: DevLockPolicy,
        quiet_wait: Duration,
        idle_grace: Duration,
    ) -> DevLock {
        DevLock {
            policy,
            quiet_wait,
            idle_grace,
            idle_since: std::sync::Mutex::new(None),
            guard: tokio::sync::Mutex::new(None),
            active: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn path(&self) -> Result<Option<LockPath>, CoreError> {
        let host = SystemHost::new();
        match &self.policy {
            DevLockPolicy::None => Ok(None),
            DevLockPolicy::At(p) => LockPath::new("wine", p.clone())
                .map(Some)
                .map_err(|e| CoreError::invalid_input(e.to_string())),
            DevLockPolicy::FromEnv => match std::env::var_os(LockKind::Wine.path_env()) {
                Some(v) if !v.is_empty() => LockPath::for_kind(LockKind::Wine, &host)
                    .map(Some)
                    .map_err(|e| CoreError::invalid_input(e.to_string())),
                _ => Ok(None),
            },
        }
    }

    /// Takes the lock (once) and counts an operation in flight until the guard drops.
    pub(crate) async fn hold(&self, os: Arc<dyn Os>) -> Result<OpGuard, CoreError> {
        self.hold_claiming(os, Claims::default()).await
    }

    /// [`DevLock::hold`] for a holder that takes over `claims` (re-adoption): the R27 check
    /// ignores them.
    pub(crate) async fn hold_claiming(
        &self,
        os: Arc<dyn Os>,
        claims: Claims,
    ) -> Result<OpGuard, CoreError> {
        self.active.fetch_add(1, Ordering::AcqRel);
        let op = OpGuard(self.active.clone());
        let mut slot = self.guard.lock().await;
        if slot.is_some() {
            return Ok(op);
        }
        let Some(path) = self.path()? else {
            return Ok(op);
        };
        let quiet_wait = self.quiet_wait;
        let guard = tokio::task::spawn_blocking(move || -> Result<LockGuard, CoreError> {
            let mut opts = AcquireOptions {
                cmd: format!("wtm-supervisor (pid {})", std::process::id()),
                ..AcquireOptions::default()
            };
            if claims.no_wait {
                opts.max_wait = Duration::ZERO;
            }
            let guard = devlock::acquire_or_join(&path, &opts, &SystemHost::new(), &mut |w| {
                tracing::warn!(
                    lock = %w.lock.dir().display(),
                    owner = %w.owner.map(|o| o.to_string()).unwrap_or_default(),
                    "waiting for the dev Wine lock"
                );
            })
            .map_err(|e| CoreError::busy(e.to_string()))?;
            // R27: the outermost holder checks; a re-entrant or joined one leaves it to it.
            if !guard.is_reentrant()
                && let Some(scope) = guard
                    .path()
                    .dir()
                    .parent()
                    .map(std::path::Path::to_path_buf)
                && let Err(why) = quiet_under(&*os, &scope, quiet_wait, &claims)
            {
                let _ = guard.release();
                return Err(CoreError::busy(format!(
                    "{why}; released the Wine lock again"
                )));
            }
            Ok(guard)
        })
        .await
        .map_err(|e| CoreError::internal(format!("lock task: {e}")))??;
        *slot = Some(guard);
        Ok(op)
    }

    /// Counts an operation in flight without taking the lock: a drain or shutdown pins it, so
    /// the monitor's idle release (and its sweep) never runs under it.
    pub(crate) fn pin(&self) -> OpGuard {
        self.active.fetch_add(1, Ordering::AcqRel);
        OpGuard(self.active.clone())
    }

    /// Whether the lock is held (always false without a policy).
    pub(crate) async fn held(&self) -> bool {
        self.guard.lock().await.is_some()
    }

    /// The level check (see the module docs), once per monitor tick: whether the lock is held, no
    /// operation is in flight, and `idle()` (nothing of ours runs) has held at every call for
    /// the idle grace. A call that finds an op in flight, the lock not held or something running
    /// starts the grace over. Never waits: the lock counts as not held while a holder is taking
    /// it (that can wait up to 30 min) or a release is sweeping. Without a policy the lock is never
    /// held, so a production build never runs `idle()` or a sweep for it.
    pub(crate) fn idle_long_enough(&self, idle: impl FnOnce() -> bool) -> bool {
        let quiet = self.active.load(Ordering::Acquire) == 0
            && self.guard.try_lock().is_ok_and(|slot| slot.is_some());
        let idle_now = quiet && idle();
        let mut since = self
            .idle_since
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !idle_now {
            *since = None;
            return false;
        }
        since.get_or_insert_with(Instant::now).elapsed() >= self.idle_grace
    }

    /// Releases the lock when no operation is in flight and `clean()` (the final sweep) says
    /// nothing of ours is left; keeps it when the sweep could not clear everything. Returns
    /// whether the lock was given up.
    pub(crate) async fn release_when<F, Fut>(&self, clean: F) -> bool
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Option<bool>>,
    {
        let mut slot = self.guard.lock().await;
        if slot.is_none() || self.active.load(Ordering::Acquire) > 0 {
            return false;
        }
        // `None`: not idle after all (a server or a process is alive); keep holding.
        match clean().await {
            None => false,
            Some(true) => {
                if let Some(g) = slot.take() {
                    let _ = g.release();
                }
                true
            }
            Some(false) => {
                if let Some(g) = slot.take() {
                    let dir = g.keep();
                    tracing::warn!(
                        lock = %dir.display(),
                        "processes outlived SIGKILL: the Wine lock stays held until this process exits"
                    );
                }
                true
            }
        }
    }

    /// At drop of the supervisor: release when nothing of ours lives, keep otherwise.
    pub(crate) fn finish(&self, nothing_alive: bool) {
        if let Ok(mut slot) = self.guard.try_lock()
            && let Some(g) = slot.take()
        {
            if nothing_alive {
                let _ = g.release();
            } else {
                let _ = g.keep();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os::{
        AppIdentity, ChildProcess, GameModeStatus, ProcInfo, Sig, SpawnRequest, WindowInfo,
    };
    use std::io;
    use std::path::{Path, PathBuf};

    /// Processes and their mappings, nothing else.
    struct Procs(Vec<(ProcInfo, PathBuf)>);

    impl Os for Procs {
        fn spawn(&self, _: &SpawnRequest<'_>) -> io::Result<Box<dyn ChildProcess>> {
            Err(io::Error::other("no spawning here"))
        }
        fn processes(&self) -> io::Result<Vec<ProcInfo>> {
            Ok(self.0.iter().map(|(p, _)| p.clone()).collect())
        }
        fn cwds(&self) -> io::Result<Vec<(i32, PathBuf)>> {
            Ok(Vec::new())
        }
        fn mappings(&self) -> io::Result<Vec<(i32, PathBuf)>> {
            Ok(self.0.iter().map(|(p, m)| (p.pid, m.clone())).collect())
        }
        fn signal(&self, _: i32, _: Sig) -> bool {
            false
        }
        fn signal_group(&self, _: i32, _: Sig) -> bool {
            false
        }
        fn alive(&self, pid: i32) -> bool {
            self.0.iter().any(|(p, _)| p.pid == pid)
        }
        fn windows(&self) -> io::Result<Vec<WindowInfo>> {
            Ok(Vec::new())
        }
        fn screen_locked(&self) -> Option<bool> {
            None
        }
        fn frontmost_pid(&self) -> Option<i32> {
            None
        }
        fn app_identity(&self, _: i32) -> Option<AppIdentity> {
            None
        }
        fn game_mode_status(&self) -> Option<GameModeStatus> {
            None
        }
        fn server_lock_owner(&self, _: &Path) -> Option<i32> {
            None
        }
    }

    fn proc(pid: i32, pgid: i32, image: &str) -> (ProcInfo, PathBuf) {
        (
            ProcInfo {
                pid,
                ppid: 1,
                pgid,
                start_time: 1,
                zombie: false,
                args: format!("C:\\\\game{pid}.exe"),
            },
            PathBuf::from(image),
        )
    }

    /// R27 with re-adoption (WP-1.10): the session a killed host left running (its process group
    /// and wineserver) does not fail the quiet check of the supervisor that takes it over; any
    /// other Wine process under the scope still does.
    #[test]
    fn the_quiet_check_ignores_only_the_claimed_session() {
        let scope = Path::new("/dev-root");
        let rt = "/dev-root/home/artifacts/runtimes/sik/wine/lib/wine/x86_64-unix/ntdll.so";
        let server = "/dev-root/home/artifacts/runtimes/sik/wine/bin/wineserver";
        let sdir = "/private/tmp/.wine-501/server-1000004-abc";
        let mut os = Procs(vec![
            proc(100, 100, rt), // the game (leader)
            proc(101, 100, rt), // a child of the game, in its group
            proc(90, 90, server),
            proc(110, 110, rt), // services.exe: its own group, a client of the server
        ]);
        os.0.push((
            os.0[3].0.clone(),
            PathBuf::from(format!("{sdir}/tmpmap-0001")),
        ));
        let none = Claims::default();
        let e = quiet_under(&os, scope, Duration::ZERO, &none).unwrap_err();
        assert!(e.contains("pid 100") && e.contains("pid 90"), "{e}");
        let mut claims = Claims::default();
        claims.pgids.insert(100);
        claims.pids.insert(90);
        let e = quiet_under(&os, scope, Duration::ZERO, &claims).unwrap_err();
        assert!(e.contains("pid 110") && !e.contains("pid 100"), "{e}");
        claims.server_dirs.push(PathBuf::from(sdir));
        quiet_under(&os, scope, Duration::ZERO, &claims).unwrap();
        // Another tree under the same scope is never claimed.
        os.0.push(proc(200, 200, rt));
        let e = quiet_under(&os, scope, Duration::ZERO, &claims).unwrap_err();
        assert!(e.contains("pid 200") && !e.contains("pid 100"), "{e}");
        // Outside the scope nothing counts.
        quiet_under(&os, Path::new("/elsewhere"), Duration::ZERO, &none).unwrap();
    }

    /// The level check (fix/m3-small item 4 and its review): it gives the lock back only once the
    /// lock is held, no op is in flight and nothing of ours ran for the whole grace. Anything
    /// running in between starts the grace over, so the gap between two steps of an operation
    /// never releases it. Without a lock it never even asks whether anything runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_level_check_waits_out_the_idle_grace() {
        let d = tempfile::tempdir().unwrap();
        let os: Arc<dyn Os> = Arc::new(Procs(Vec::new()));
        let grace = Duration::from_secs(1);
        let step = Duration::from_millis(600);

        let none = DevLock::new(DevLockPolicy::None, Duration::ZERO, Duration::ZERO);
        drop(none.hold(os.clone()).await.unwrap());
        assert!(!none.idle_long_enough(|| panic!("asked without a lock")));

        let l = DevLock::new(
            DevLockPolicy::At(d.path().join("wine.lock")),
            Duration::ZERO,
            grace,
        );
        assert!(!l.idle_long_enough(|| panic!("asked before the lock is held")));
        let op = l.hold(os.clone()).await.unwrap();
        assert!(l.held().await);
        assert!(!l.idle_long_enough(|| panic!("asked under an op")));
        drop(op);
        assert!(
            !l.idle_long_enough(|| true),
            "idle, but not for the grace yet"
        );
        tokio::time::sleep(step).await;
        // A process of ours ran at this tick: the grace starts over.
        assert!(!l.idle_long_enough(|| false));
        assert!(!l.idle_long_enough(|| true));
        tokio::time::sleep(step).await;
        assert!(
            !l.idle_long_enough(|| true),
            "idle for {step:?} since the last run, {:?} since the first idle tick",
            step * 2
        );
        tokio::time::sleep(step).await;
        assert!(l.idle_long_enough(|| true), "idle for the whole grace");
        // A drain's pin is an op in flight too.
        let pin = l.pin();
        assert!(!l.idle_long_enough(|| panic!("asked under a pin")));
        drop(pin);
        assert!(l.release_when(|| async { Some(true) }).await);
        assert!(!l.held().await);
        assert!(!l.idle_long_enough(|| panic!("asked after the release")));
    }
}
