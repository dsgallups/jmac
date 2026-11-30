//! The T1 harness: a [`Supervisor`] over a fake runtime tree whose `wine`/`wineserver` are
//! `wtm-testkit`'s `fake-wine`/`fake-wineserver` (ARCHITECTURE §19 T1), with its own temp Wine
//! lock, the real `catalog/signatures.toml`, and an [`Os`] that shows fake windows.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};
use wtm_model::catalog::SignaturesFile;
use wtm_model::*;
use wtm_supervisor::os::{
    AppIdentity, ChildProcess, GameModeStatus, Os, ProcInfo, Sig, SpawnRequest, SystemOs,
    WindowInfo,
};
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig, Timings};
use wtm_testkit::contract::harnesses::{plan_for, session_io_in};
use wtm_testkit::fixtures::{self, FakeWineBins};

/// `SystemOs`, except that a fake-wine process whose script has a `window` step owns a window.
pub struct FakeWindowsOs;

/// How long [`FakeWindowsOs::windows`] takes (a slow WindowServer answer); 0 by default. Each
/// nextest test is its own process, so a test that sets it slows only itself.
pub static WINDOWS_DELAY_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `(root, server dir)`: when set, [`FakeWindowsOs::mappings_of`] also reports a `tmpmap` file in
/// the server dir for each pid whose argv names `root`: each client of a real wineserver maps its
/// server's files, and fake Wine maps none. `root` keeps out the fake windows of tests running
/// beside this one ([`FakeWindowsOs::windows`] lists them too). Each nextest test is its own
/// process, so a test that sets it affects only itself.
pub static SERVER_DIR_MAPPING: std::sync::Mutex<Option<(PathBuf, PathBuf)>> =
    std::sync::Mutex::new(None);

/// Whether a fake-wine argv carries a `window` step in its `--fake` script.
pub fn fake_window(args: &str) -> bool {
    args.split_once("--fake ")
        .is_some_and(|(_, script)| script.split([';', ',', ' ']).any(|s| s == "window"))
}

impl Os for FakeWindowsOs {
    fn spawn(&self, req: &SpawnRequest<'_>) -> std::io::Result<Box<dyn ChildProcess>> {
        SystemOs.spawn(req)
    }
    fn processes(&self) -> std::io::Result<Vec<ProcInfo>> {
        SystemOs.processes()
    }
    fn process(&self, pid: i32) -> std::io::Result<Option<ProcInfo>> {
        SystemOs.process(pid)
    }
    fn cwds(&self) -> std::io::Result<Vec<(i32, PathBuf)>> {
        SystemOs.cwds()
    }
    fn mappings(&self) -> std::io::Result<Vec<(i32, PathBuf)>> {
        SystemOs.mappings()
    }
    fn mappings_of(&self, pids: &[i32]) -> std::io::Result<Vec<(i32, PathBuf)>> {
        let mut maps = SystemOs.mappings_of(pids)?;
        if let Some((root, dir)) = SERVER_DIR_MAPPING.lock().unwrap().as_ref() {
            let root = root.display().to_string();
            for pid in pids {
                if SystemOs
                    .process(*pid)?
                    .is_some_and(|p| p.args.contains(&root))
                {
                    maps.push((*pid, dir.join("tmpmap-00000000")));
                }
            }
        }
        Ok(maps)
    }
    fn signal(&self, pid: i32, sig: Sig) -> bool {
        SystemOs.signal(pid, sig)
    }
    fn signal_group(&self, pgid: i32, sig: Sig) -> bool {
        SystemOs.signal_group(pgid, sig)
    }
    fn alive(&self, pid: i32) -> bool {
        SystemOs.alive(pid)
    }
    fn windows(&self) -> std::io::Result<Vec<WindowInfo>> {
        let delay = WINDOWS_DELAY_MS.load(std::sync::atomic::Ordering::Relaxed);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        Ok(SystemOs
            .processes()?
            .into_iter()
            .filter(|p| !p.zombie && fake_window(&p.args))
            .map(|p| WindowInfo {
                pid: p.pid,
                layer: 0,
                x: 0,
                y: 0,
                width: 640,
                height: 480,
                on_screen: true,
            })
            .collect())
    }
    fn screen_locked(&self) -> Option<bool> {
        Some(false)
    }
    fn frontmost_pid(&self) -> Option<i32> {
        None
    }
    fn app_identity(&self, _pid: i32) -> Option<AppIdentity> {
        None
    }
    fn game_mode_status(&self) -> Option<GameModeStatus> {
        Some(GameModeStatus::Off)
    }
    fn server_lock_owner(&self, lock_file: &Path) -> Option<i32> {
        SystemOs.server_lock_owner(lock_file)
    }
}

pub fn signatures() -> SignaturesFile {
    let text = include_str!("../../../../catalog/signatures.toml");
    toml::from_str(text).unwrap_or_else(|e| panic!("catalog/signatures.toml: {e}"))
}

/// Short timings so T1 cases finish fast; the session deadlines come from the plan.
pub fn fast_timings() -> Timings {
    Timings {
        quiet_after_exit: Duration::from_millis(400),
        quiet_poll: Duration::from_millis(100),
        hung_after_crash: Duration::from_millis(800),
        drain_grace: Duration::from_millis(500),
        window_poll: Duration::from_millis(100),
        sweep_term_grace: Duration::from_millis(500),
        quiet_wait: Duration::from_secs(2),
        ..Timings::default()
    }
}

/// One T1 world: temp dirs, a fake Sikarugir tree, a scratch prefix, a supervisor.
pub struct World {
    pub dir: tempfile::TempDir,
    pub rt: InstalledRuntime,
    pub prefix: InstalledPrefix,
    pub sup: Supervisor,
    pub seq: AtomicU32,
}

pub fn bins() -> FakeWineBins {
    FakeWineBins::locate().unwrap_or_else(|e| panic!("fake wine binaries: {e:?}"))
}

pub fn config(root: &Path, timings: Timings) -> SupervisorConfig {
    let mut cfg = SupervisorConfig::new(
        fixtures::test_session(root),
        &root.join("data"),
        &root.join("logs"),
        signatures(),
    )
    .with_lock(DevLockPolicy::At(root.join("wine.lock")))
    .with_timings(timings);
    cfg.max_gui_sessions = 1;
    cfg
}

/// A supervisor on `os` whose displays never change (`SetDisplays::fixed`): what every world
/// and every "other process" of these tests uses unless its case sets the displays, so a suite
/// run does not depend on the Mac's own displays staying as they are.
pub fn supervisor_on(cfg: SupervisorConfig, os: Arc<dyn Os>) -> Supervisor {
    Supervisor::with_displays(cfg, os, wtm_supervisor::displays::SetDisplays::fixed())
}

/// Another supervisor over the world at `root` (the same journal, logs and prefixes: another
/// jmac process there), reading the displays from `displays`, with no dev lock.
pub fn supervisor_with_displays(
    root: &Path,
    displays: Arc<dyn wtm_supervisor::displays::DisplaySource>,
) -> Supervisor {
    Supervisor::with_displays(
        config(root, fast_timings()).with_lock(DevLockPolicy::None),
        Arc::new(FakeWindowsOs),
        displays,
    )
}

/// Ends every process this world started (their argv names the world's temp root), so a test that
/// panics before its own cleanup leaves no fake-wine process behind.
impl Drop for World {
    fn drop(&mut self) {
        let root = self.dir.path().display().to_string();
        for p in SystemOs.processes().unwrap_or_default() {
            if !p.zombie && p.args.contains(&root) {
                SystemOs.signal(p.pid, Sig::Kill);
            }
        }
    }
}

impl World {
    pub async fn new() -> World {
        World::with(fast_timings(), |c| c).await
    }

    pub async fn with(
        timings: Timings,
        tweak: impl FnOnce(SupervisorConfig) -> SupervisorConfig,
    ) -> World {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
        World::with_os_in(dir, timings, tweak, Arc::new(FakeWindowsOs)).await
    }

    /// A world whose supervisor sees `os` (built for the world's root: `dir`).
    pub async fn with_os_in(
        dir: tempfile::TempDir,
        timings: Timings,
        tweak: impl FnOnce(SupervisorConfig) -> SupervisorConfig,
        os: Arc<dyn Os>,
    ) -> World {
        World::built(dir, |root| supervisor_on(tweak(config(root, timings)), os)).await
    }

    /// A world whose supervisor reads the displays from `displays` (no dev lock: its cases run
    /// several supervisors over one root).
    pub async fn with_displays(
        displays: Arc<dyn wtm_supervisor::displays::DisplaySource>,
    ) -> World {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
        World::built(dir, |root| supervisor_with_displays(root, displays)).await
    }

    async fn built(dir: tempfile::TempDir, sup: impl FnOnce(&Path) -> Supervisor) -> World {
        let root = dir.path().to_path_buf();
        let rt = fixtures::sikarugir(&root.join("data"));
        fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins())
            .unwrap_or_else(|e| panic!("fake runtime tree: {e}"));
        let prefix = fixtures::scratch_prefix(&root.join("prefixes"), "t1", &rt, SyncMode::Msync)
            .unwrap_or_else(|e| panic!("{e:?}"));
        std::fs::create_dir_all(prefix.pfx.as_path()).unwrap_or_else(|e| panic!("{e}"));
        let sup = sup(&root);
        sup.attach(&prefix, &rt)
            .await
            .unwrap_or_else(|e| panic!("attach: {e:?}"));
        World {
            dir,
            rt,
            prefix,
            sup,
            seq: AtomicU32::new(0),
        }
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn id(&self) -> PrefixId {
        self.prefix.meta.id.clone()
    }

    pub fn io(&self) -> SessionIo {
        session_io_in(&self.root().join("sessions"), &self.seq)
    }

    pub fn io_with(&self, events: Arc<dyn EventSink>) -> SessionIo {
        SessionIo {
            events,
            ..self.io()
        }
    }

    /// A plan running `program` in the world's prefix with `deadlines`.
    pub fn plan(&self, program: Program, deadlines: Deadlines) -> LaunchPlan {
        let mut p = plan_for(
            &self.id(),
            EnvSet::new(),
            self.rt.spec.artifact.clone(),
            program,
        );
        p.deadlines = deadlines;
        p
    }

    pub fn lock_dir(&self) -> PathBuf {
        self.root().join("wine.lock")
    }

    pub fn lock_held(&self) -> bool {
        self.lock_dir().is_dir()
    }
}

/// Deadlines short enough for T1.
pub fn quick_deadlines() -> Deadlines {
    Deadlines {
        first_window: Millis::from_secs(20),
        early_exit: Millis::from_secs(20),
        exit_grace: Millis(1500),
        stop_graceful: Millis(1500),
        stop_term: Millis(1000),
        tool_default: Millis::from_secs(30),
    }
}

pub async fn eventually(what: &str, within: Duration, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < within,
            "{what} did not happen within {within:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Whether a pid is a live (non-zombie) process.
pub fn live(pid: i32) -> bool {
    matches!(SystemOs.process(pid), Ok(Some(p)) if !p.zombie)
}

/// The pids of live processes whose argv contains `needle` and whose cwd lies inside `pfx`
/// (tests run in parallel: other worlds' processes do not count).
pub fn pids_with(pfx: &Path, needle: &str) -> Vec<i32> {
    let pfx = std::fs::canonicalize(pfx).unwrap_or_else(|_| pfx.to_path_buf());
    let cwds = SystemOs.cwds().unwrap_or_default();
    SystemOs
        .processes()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| {
            !p.zombie
                && p.args.contains(needle)
                && cwds
                    .iter()
                    .any(|(pid, c)| *pid == p.pid && c.starts_with(&pfx))
        })
        .map(|p| p.pid)
        .collect()
}
