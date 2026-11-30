//! WP-3.2's composer cases over fake Wine (T1): the Steam gate before the prefix (`SteamNotReady`
//! with nothing spawned, the Steam prefix not created), a launch into the provisioned Steam
//! prefix (no `d:`, the slot let go), the reroute after a DRM outcome, `game_warm`, the "Stop X
//! and start Y?" prompt, and the client's shim.
//!
//! The world is the product's: Sikarugir (fake binaries) at its canonical store root through
//! the testkit's fake provider, the supervisor with this user's session, the library service's
//! planner, WP-1.2's prefix service (template built, prefixes cloned from it), and shims in the
//! tests' bundle-id namespace (never registered).

use super::steam::{
    ClientShimProcs, client_shim, gate, is_client_start, move_rerouted_saves, reroute_after_drm,
};
use super::warm::{Warmed, warm};
use super::*;
use crate::events::EventBus;
use crate::jobs::JobManager;
use crate::wiring::{DataRoot, Seams};
use std::sync::Mutex;
use wtm_model::{
    Deadlines, DriveLetter, EnvSet, ErrorKind, InstalledPrefix, JobCx, JobKindTag, Millis,
    PrefixHandle, PrefixProcesses, ProcClass, ProcessSpec, Program, Qos, ReadyProbe,
    StartedProcess, SteamClientState, SyncMode, ToolOutput, WineExec, WineTool,
};
use wtm_supervisor::steam::LaunchSlot;
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig, Timings};
use wtm_testkit::fakes::FakeSteamClientHost;
use wtm_testkit::fixtures;
use wtm_testkit::script::Script;

pub(super) struct Fx {
    pub(super) dir: tempfile::TempDir,
    pub(super) s: Services,
    pub(super) sup: Supervisor,
    pub(super) rt: InstalledRuntime,
    pub(super) host: Arc<FakeSteamClientHost>,
}

/// Ends every process this world started (their argv or cwd names its temp root), and removes
/// the server directories its lock-holding servers left in `/private/tmp` ([`real_server_locks`]).
impl Drop for Fx {
    fn drop(&mut self) {
        let root = self.dir.path().display().to_string();
        for p in SystemOs.processes().unwrap_or_default() {
            if !p.zombie && p.args.contains(&root) {
                SystemOs.signal(p.pid, wtm_supervisor::os::Sig::Kill);
            }
        }
        wtm_testkit::fakewine::remove_server_dirs(
            &self
                .dir
                .path()
                .join(wtm_testkit::fakewine::SERVER_LOCK_FILE),
        );
    }
}

/// A minimal x64 PE image whose strings name `dlls` (what the interim scan reads).
fn pe(dlls: &[&str]) -> Vec<u8> {
    let mut b = vec![0u8; 0x80];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b.extend_from_slice(b"PE\0\0");
    b.extend_from_slice(&0x8664u16.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&0x6000_0000u32.to_le_bytes());
    b.extend_from_slice(&[0u8; 8]);
    b.extend_from_slice(&240u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 2]);
    b.extend_from_slice(&[0u8; 240]);
    for d in dlls {
        b.push(0);
        b.extend_from_slice(d.as_bytes());
    }
    b.push(0);
    b
}

pub(super) fn scanfix() -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../wtm-pe/tests/fixtures/scanfix/scanfix.exe"),
    )
    .unwrap()
}

async fn fx(host: FakeSteamClientHost) -> Fx {
    fx_with(host, true).await
}

/// `inject`: the host goes into `Seams.steam_client`; without it the gate uses the product's
/// lazy host (`services::steam::client_host`).
async fn fx_with(host: FakeSteamClientHost, inject: bool) -> Fx {
    fx_locked(host, inject, true).await
}

/// `dev_lock`: the process holds a dev Wine lock of the world's own (`wine.lock` under its temp
/// root) while its Wine processes run, as a dev build does. Without it the world has no lock, as
/// in production, or as CLI calls inside one outer `cargo xtask with-lock wine` (they join it):
/// what a world of two processes ([`process`]) needs, where one's warm server lives on while the
/// other starts Wine.
async fn fx_locked(host: FakeSteamClientHost, inject: bool, dev_lock: bool) -> Fx {
    fx_built(host, inject, dev_lock, None).await
}

/// [`fx_locked`]; `displays`: where the world's supervisor reads the display topology (the
/// Mac's own when `None`; `displays_tests` sets one).
pub(super) async fn fx_built(
    host: FakeSteamClientHost,
    inject: bool,
    dev_lock: bool,
    displays: Option<Arc<dyn wtm_supervisor::displays::DisplaySource>>,
) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(host);
    let lock = if dev_lock {
        DevLockPolicy::At(dir.path().join("wine.lock"))
    } else {
        DevLockPolicy::None
    };
    let (s, sup, rt) = process_with(dir.path(), lock, inject.then(|| host.clone()), displays);
    let bins = fixtures::FakeWineBins::locate().unwrap();
    fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins).unwrap();
    // The runtime's template, ready (fake Wine passes the canaries only when `cargo xtask
    // testapps` built the programs it copies).
    let job = crate::services::prefix::template_build(&s, rt.spec.artifact.id.clone(), false)
        .await
        .unwrap();
    s.jobs.wait(job.job).await.unwrap();
    let template = wtm_runtime::template::template_id(&rt.spec.artifact);
    let tdir = wtm_runtime::template::template_dir(&s.root.data, &template);
    let mut report = wtm_prefix::template::read_report(&tdir).unwrap().unwrap();
    report.ready = true;
    wtm_prefix::template::write_report(&tdir, &report).unwrap();
    Fx {
        dir,
        s,
        sup,
        rt,
        host,
    }
}

/// One wintomac process of the world under `dir` (an [`Fx`]'s temp root): the product's services
/// over that world's data root, with a supervisor, an event bus and jobs of its own. A second one
/// over the same root stands for another process there (`wintomac game warm` before `wintomac
/// run`, a CLI beside the app): it shares the store, the prefixes, the journal and the logs, and
/// its supervisor knows only the prefixes it attached itself. `steam`: the host for
/// `Seams.steam_client`, if one is injected.
///
/// The limit: it is another supervisor, not another OS process. Every supervisor made here has
/// this test process's pid, so they share the journal's `Owner` (`Supervisor::owner`) and the
/// host claims' owner, and the first one stays alive and keeps the servers it started as its
/// children (a real `game warm` has exited, and its server is init's). So this is for what
/// depends on per-supervisor attach state, which is what root 2 turned on (and
/// `sessions_a_run_probes_after_the_warm_process_is_gone` drops the first one, for the half of
/// this that a test can undo). It is not for code that compares owners: `wtm_supervisor`'s
/// foreign sessions (`foreign_sessions_in`, `foreign_session`), a stop request to another
/// process and re-adoption all see the second "process" as this one.
fn process(
    dir: &Path,
    lock: DevLockPolicy,
    steam: Option<Arc<FakeSteamClientHost>>,
) -> (Services, Supervisor, InstalledRuntime) {
    process_with(dir, lock, steam, None)
}

/// [`process`] whose supervisor reads the displays from `displays` (one display that never
/// changes when `None`: these cases must not depend on the Mac's own displays staying put).
pub(super) fn process_with(
    dir: &Path,
    lock: DevLockPolicy,
    steam: Option<Arc<FakeSteamClientHost>>,
    displays: Option<Arc<dyn wtm_supervisor::displays::DisplaySource>>,
) -> (Services, Supervisor, InstalledRuntime) {
    let root = DataRoot::custom(dir.join("data"));
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let rt = fixtures::installed_runtime(&catalog, fixtures::SIKARUGIR, &|r| {
        Some(fixtures::artifact_root(&root.data, r))
    })
    .unwrap();
    let bins = fixtures::FakeWineBins::locate().unwrap();
    let cfg = SupervisorConfig::new(
        wtm_supervisor::config::current_session().unwrap(),
        &root.data,
        &root.logs,
        catalog.signatures.clone(),
    )
    .with_lock(lock)
    .with_timings(Timings {
        quiet_after_exit: Duration::from_millis(300),
        quiet_poll: Duration::from_millis(100),
        drain_grace: Duration::from_millis(500),
        quiet_wait: Duration::from_secs(2),
        ..Timings::default()
    });
    let sup = match displays {
        Some(d) => Supervisor::with_displays(cfg, Arc::new(SystemOs), d),
        None => Supervisor::with_displays(
            cfg,
            Arc::new(SystemOs),
            wtm_supervisor::displays::SetDisplays::fixed(),
        ),
    };
    let provider = wtm_testkit::fakes::FakeRuntimeProvider::with_catalog(
        catalog,
        &root.data,
        wtm_model::MacVersion::new(26, 6, 0),
    )
    .with_fake_binaries(bins);
    let mut seams = Seams::new()
        .with_launch_driver(Arc::new(sup.clone()))
        .with_prefix_processes(Arc::new(sup.clone()))
        .with_runtime_provider(Arc::new(provider));
    if let Some(host) = steam {
        seams = seams.with_steam_client(host);
    }
    let bus = EventBus::new();
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root,
        seams,
    };
    (s, sup, rt)
}

/// From now on the fake servers of `f`'s world hold Wine's server lock, as real ones do
/// (`wtm_testkit::fakewine::SERVER_LOCK_FILE`): `wtm_prefix` then sees a served prefix as served
/// (a clone of it is refused `busy`), and the supervisor finds a prefix's server by its lock.
pub(super) fn real_server_locks(f: &Fx) {
    std::fs::write(
        f.dir.path().join(wtm_testkit::fakewine::SERVER_LOCK_FILE),
        "",
    )
    .unwrap();
}

pub(super) fn steps(s: &Services) -> ProductSteps<'_> {
    ProductSteps {
        s,
        shims: ShimWriter::new(s.root.data.join("shims"))
            .with_namespace("io.github.dsgallups.wintomac.test")
            .without_registration(),
        gate: GatePolicy {
            timeout: Duration::from_secs(5),
            cancel_grace: Duration::from_secs(1),
        },
    }
}

/// A Steam title as the install job leaves it (§12.2 steps 6–7): files under
/// `steam/library/SteamLibrary/steamapps/common/<installdir>`, the acf beside them.
fn steam_install(data: &Path, appid: u32, name: &str, files: &[(&str, Vec<u8>)]) {
    let steamapps = wtm_model::default_steamapps(data);
    let root = steamapps.join("common").join(name);
    for (rel, bytes) in files {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    wtm_steam::acf::AppManifest {
        appid,
        name: name.into(),
        state_flags: 4,
        installdir: name.into(),
        last_updated: 1_793_000_000,
        size_on_disk: 1,
        buildid: 1_234,
        last_owner: "0".into(),
        auto_update_behavior: 1,
        installed_depots: Vec::new(),
        language: "english".into(),
    }
    .write_to(&steamapps)
    .unwrap();
}

/// A Steamworks title (it ships `steam_api64.dll`) whose program fake-wine runs as `crashtest`.
pub(super) fn steamworks_title(data: &Path) -> GameId {
    steam_install(
        data,
        588_430,
        "Crash Test",
        &[
            ("crashtest.exe", scanfix()),
            ("steam_api64.dll", b"MZ".to_vec()),
        ],
    );
    GameId::steam(588_430)
}

pub(super) fn play(id: &GameId) -> LaunchRequest {
    LaunchRequest {
        target: PlanTarget::Game(id.clone()),
        prefix: None,
        renderer: None,
        diagnostics: false,
        args: Vec::new(),
        timeout_s: None,
    }
}

pub(super) async fn wait(s: &Services, id: SessionId) -> RunReport {
    tokio::time::timeout(Duration::from_secs(60), session_wait(s, id))
        .await
        .expect("the session ended in time")
        .unwrap()
}

/// A Play whose attempt ends at the Steam gate (nothing spawned) is an attempt like the others:
/// `attempt=0` in its `outcome.json` and the report (review of WP-4.2), one attempt listed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_gate_attempt_of_the_loop_carries_its_index() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Stopped, false)).await;
    let s = &f.s;
    let game = steamworks_title(&s.root.data);
    let st = steps(s);
    let lp = ProductLoop {
        s: s.clone(),
        shims: st.shims.clone(),
        gate: st.gate,
    };
    let id = play_loop(&lp, play(&game)).await.unwrap();
    let r = wait(s, id.clone()).await;
    assert_eq!(r.outcome, Outcome::SteamNotReady);
    assert_eq!(r.session, id);
    assert_eq!(r.attempt, Some(0));
    let rec = journal(s).get(&id).unwrap().unwrap();
    assert_eq!(rec.outcome.unwrap().attempt, Some(0));
    assert_eq!(
        wtm_supervisor::journal::read_attempt(rec.dir.as_path()),
        Some(0)
    );
    // Its plan.json is the plan as planned.
    assert!(rec.dir.as_path().join(PLANNED_FILE).exists());
}

/// §7.4 step 4 before step 3: a client that needs Valve's login stops the launch as a session
/// that ended `steam_not_ready`; nothing spawned, the Steam prefix is not created (it is the
/// client host's), Valve's window was never asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_steam_gate_not_ready_is_a_steam_not_ready_session() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Stopped, false)).await;
    let s = &f.s;
    let game = steamworks_title(&s.root.data);
    let id = compose(&steps(s), &play(&game)).await.unwrap();
    let r = wait(s, id.clone()).await;
    assert_eq!(r.outcome, Outcome::SteamNotReady);
    assert_eq!(r.spawn, Millis::ZERO);
    let note = r.note.clone().unwrap_or_default();
    assert!(
        note.starts_with("the Steam gate stopped this launch"),
        "{note}"
    );
    assert_eq!(
        crate::services::sessions::journal(s)
            .get(&id)
            .unwrap()
            .unwrap()
            .leader,
        None
    );
    let rec = journal(s).get(&id).unwrap().unwrap();
    assert_eq!(rec.prefix.kind(), PrefixIdKind::Steam);
    assert!(
        !s.root
            .data
            .join("prefixes")
            .join(rec.prefix.as_str())
            .exists(),
        "the Steam prefix is the client host's to create"
    );
    assert_eq!(f.host.starts(), 1, "one -silent start, no login window");
    let log = std::fs::read_to_string(rec.log.as_path()).unwrap();
    assert!(log.contains("Valve's window"), "{log}");
    assert_eq!(f.sup.live_processes(&rec.prefix), 0);
    // The game's own shim was written (step 1), on the Steam lane's runtime.
    assert!(
        s.root
            .data
            .join(format!(
                "shims/crash-test-{}.app",
                f.rt.spec.artifact.sha8()
            ))
            .join("Contents/Info.plist")
            .is_file()
    );
}

/// `game_get` reports the game's newest ended session from the journal, the frame percentiles
/// of its `hud.csv` when the HUD ran, and nothing before the first one (the first-launch Cloud
/// question keys on it, contract-changes "WP-3.5" item 7).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_game_get_reports_the_last_session() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Stopped, false)).await;
    let s = &f.s;
    let game = steamworks_title(&s.root.data);
    let get = || crate::services::library::game_get(s, game.clone());
    assert_eq!(get().await.unwrap().last_session, None);

    let first = compose(&steps(s), &play(&game)).await.unwrap();
    let second = compose(&steps(s), &play(&game)).await.unwrap();
    let last = get().await.unwrap().last_session.unwrap();
    assert_eq!(last.outcome, Outcome::SteamNotReady);
    assert_eq!((last.p50_milli, last.p99_milli), (None, None));

    // The newest session's frames, not an older one's.
    let dir = |id: &SessionId| journal(s).get(id).unwrap().unwrap().dir;
    let hud = |id: &SessionId, ms: &str| {
        let body = format!(
            "{}\n1,{ms},0.00,1.00,2.00\n",
            wtm_supervisor::hud::CSV_HEADER
        );
        std::fs::write(dir(id).as_path().join("hud.csv"), body).unwrap();
    };
    hud(&first, "33.33");
    hud(&second, "8.33");
    let last = get().await.unwrap().last_session.unwrap();
    assert_eq!((last.p50_milli, last.p99_milli), (Some(8330), Some(8330)));
}

/// A signed-in client: the launch goes into the provisioned Steam prefix without a `d:` (the
/// shared prefix is never re-scoped per launch), runs, ends by process class, and lets the
/// launch slot go.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_steam_launch_keeps_the_steam_prefix_and_frees_the_slot() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    let game = steamworks_title(&s.root.data);
    // The client host's part: the Steam prefix, provisioned from the template.
    let src = crate::services::prefix::steam_prefix_source(s, &f.rt.spec.artifact.id, false)
        .await
        .unwrap();
    let cp = src.create(&JobCx::detached()).await.unwrap();
    let before = cp.prefix.meta.drives.clone();
    let id = compose(&steps(s), &play(&game)).await.unwrap();
    let r = wait(s, id.clone()).await;
    assert!(matches!(r.outcome, Outcome::Crash { .. }), "{r:?}");
    let rec = journal(s).get(&id).unwrap().unwrap();
    assert_eq!(rec.prefix, cp.prefix.meta.id);
    let p = wtm_prefix::layout::load(cp.prefix.dir.as_path()).unwrap();
    assert_eq!(
        p.meta.drives, before,
        "no per-launch drive in the Steam prefix"
    );
    assert!(wtm_prefix::drives::target(p.pfx.as_path(), DriveLetter::D).is_none());
    assert_eq!(f.host.starts(), 0, "a ready client is not started again");
    let slot = LaunchSlot::acquire(
        &s.root.data,
        &rec.prefix,
        Duration::from_secs(5),
        &CancellationToken::new(),
    )
    .await
    .expect("the launch let its slot go when the session ended");
    drop(slot);
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// `-applaunch` (§12.2 step 10) starts the client through its alias (§9.6) on a route the client
/// host does not run, so the composer makes the link; a launch of the game itself leaves it be.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_an_applaunch_makes_the_clients_alias() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    let game = steamworks_title(&s.root.data);
    let src = crate::services::prefix::steam_prefix_source(s, &f.rt.spec.artifact.id, false)
        .await
        .unwrap();
    let cp = src.create(&JobCx::detached()).await.unwrap();
    let alias = cp.prefix.pfx.as_path().join(wtm_steam::health::STEAM_ALIAS);
    let st = steps(s);
    let mut c = st.plan(&play(&game), &None).await.unwrap();
    assert_eq!(c.plan.prefix, cp.prefix.meta.id);
    super::steam::ensure_client_alias(s, &c.plan).await.unwrap();
    assert!(
        std::fs::symlink_metadata(&alias).is_err(),
        "a direct launch does not go through it"
    );
    // The planner's `-applaunch` (crates/wtm-plan/tests/steam_planning.rs).
    c.plan.program = wtm_model::Program {
        exe: wtm_model::DosPath::new(wtm_model::STEAM_EXE_DOS).unwrap(),
        args: vec!["-applaunch".into(), "588430".into()],
        cwd: None,
    };
    c.plan.launch_model = wtm_model::LaunchModel::Plain;
    let steam = c.plan.steam.as_mut().unwrap();
    steam.launch = wtm_model::SteamLaunch::Applaunch;
    steam.cloud = wtm_model::CloudPolicy::ViaApplaunch;
    let id = st.start(&play(&game), &c).await.unwrap();
    assert_eq!(
        std::fs::read_link(&alias).unwrap(),
        Path::new("../Program Files (x86)/Steam")
    );
    f.sup.stop_session(&id, StopMode::Kill).await.unwrap();
    let _ = wait(s, id).await;
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// §7.6 "A game routed DRM-free needs Steam": after `SteamNotReady` in its own prefix, the next
/// launch (and `game explain`) plans into the Steam prefix.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_reroute_after_steam_not_ready_moves_the_title_to_the_steam_prefix() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    // No recipe: only the scan speaks for this title.
    steam_install(
        &s.root.data,
        4_000_001,
        "Crash Test",
        &[("crashtest.exe", pe(&["opengl32.dll"]))],
    );
    let game = GameId::steam(4_000_001);
    let req = play(&game);
    let from = crate::services::library::launch_plan(
        s,
        req.target.clone(),
        None,
        Vec::new(),
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        from.prefix.kind(),
        PrefixIdKind::Game,
        "DRM-free: its own prefix"
    );
    assert!(
        !reroute_after_drm(s, &req).await.unwrap(),
        "no DRM outcome yet"
    );
    // The game's session in its own prefix ended `SteamNotReady` (a DRM signature).
    let dir = s.root.logs.join("sessions/crash-test/0000000000001-000");
    let io = SessionIo {
        dir: fixtures::path(&dir),
        events: s.bus.clone(),
        cancel: CancellationToken::new(),
    };
    let pfx =
        fixtures::scratch_prefix(&s.root.data.join("x"), "x", &f.rt, SyncMode::Msync).unwrap();
    wtm_supervisor::steam::record_not_ready(
        &journal(s),
        &wtm_supervisor::steam::NotReady {
            plan: &from,
            io: &io,
            prefix: &pfx,
            runtime: &f.rt,
            waited: Duration::ZERO,
            reason: "SteamAPI_Init failed",
        },
    )
    .unwrap();
    assert!(reroute_after_drm(s, &req).await.unwrap());
    let next = crate::services::library::launch_plan(
        s,
        req.target.clone(),
        None,
        Vec::new(),
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(next.prefix.kind(), PrefixIdKind::Steam);
    assert!(next.steam.as_ref().is_some_and(|n| n.gate));
}

/// Red Eclipse 2's recipe (rev 2): it ships Steamworks but runs in its own prefix with its app id
/// set, starting from the exe's directory, and a `SteamNotReady` there does not learn a route.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_recipe_that_needs_no_client_keeps_a_steamworks_title_in_its_own_prefix() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    steam_install(
        &s.root.data,
        967_460,
        "Red Eclipse 2",
        &[
            (
                "bin/amd64/redeclipse.exe",
                pe(&["opengl32.dll", "steam_api64.dll"]),
            ),
            ("bin/amd64/steam_api64.dll", b"MZ".to_vec()),
        ],
    );
    let game = GameId::steam(967_460);
    let req = play(&game);
    let from = crate::services::library::launch_plan(
        s,
        req.target.clone(),
        None,
        Vec::new(),
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(from.prefix.kind(), PrefixIdKind::Game, "{}", from.prefix);
    assert_eq!(from.steam, None, "no client, no gate");
    assert_eq!(from.env.get("SteamAppId"), Some("967460"));
    assert_eq!(from.env.get("SteamGameId"), Some("967460"));
    assert_eq!(from.program.exe.as_str(), "D:\\bin\\amd64\\redeclipse.exe");
    let cwd = from.program.cwd.as_ref().unwrap();
    assert!(cwd.as_str().ends_with("/Red Eclipse 2/bin/amd64"), "{cwd}");

    let dir = s.root.logs.join("sessions/red-eclipse-2/0000000000001-000");
    let io = SessionIo {
        dir: fixtures::path(&dir),
        events: s.bus.clone(),
        cancel: CancellationToken::new(),
    };
    let pfx =
        fixtures::scratch_prefix(&s.root.data.join("x"), "x", &f.rt, SyncMode::Msync).unwrap();
    wtm_supervisor::steam::record_not_ready(
        &journal(s),
        &wtm_supervisor::steam::NotReady {
            plan: &from,
            io: &io,
            prefix: &pfx,
            runtime: &f.rt,
            waited: Duration::ZERO,
            reason: "SteamAPI_Init failed",
        },
    )
    .unwrap();
    assert!(
        !reroute_after_drm(s, &req).await.unwrap(),
        "the recipe's false stands against a learned route"
    );
    let next = crate::services::library::launch_plan(
        s,
        req.target.clone(),
        None,
        Vec::new(),
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(next.prefix, from.prefix);
}

/// §7.6, §9.5: the first launch in the Steam prefix after a DRM outcome moves the title's saves
/// there, past the gate and before it starts; a Steam prefix the client has not made yet moves
/// nothing and stops nothing; once a session ran there, no launch moves them again
/// (contract-changes "WP-3.3" item 2).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_the_first_launch_after_a_reroute_moves_the_saves() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    // DRM-free by its files, so it starts in its own prefix.
    steam_install(
        &s.root.data,
        4_000_001,
        "Crash Test",
        &[("crashtest.exe", pe(&["opengl32.dll"]))],
    );
    let game = GameId::steam(4_000_001);
    let req = play(&game);
    let plan_it = || async {
        crate::services::library::launch_plan(
            s,
            req.target.clone(),
            None,
            Vec::new(),
            None,
            LaunchOptions::default(),
        )
        .await
        .unwrap()
    };
    let from = plan_it().await;
    assert_eq!(from.prefix.kind(), PrefixIdKind::Game);
    let root = crate::services::library::launch_drive_root(s, &req.target)
        .await
        .unwrap();
    let own = crate::services::prefix::ensure_for_launch(s, &from, Some(&root))
        .await
        .unwrap();
    let user = std::env::var("USER").unwrap();
    let rel = format!("drive_c/users/{user}/Documents/My Games/crashtest/profile.cfg");
    let save = own.pfx.as_path().join(&rel);
    std::fs::create_dir_all(save.parent().unwrap()).unwrap();
    std::fs::write(&save, "name=me").unwrap();
    let io = SessionIo {
        dir: fixtures::path(s.root.logs.join("sessions/crash-test/0000000000001-000")),
        events: s.bus.clone(),
        cancel: CancellationToken::new(),
    };
    wtm_supervisor::steam::record_not_ready(
        &journal(s),
        &wtm_supervisor::steam::NotReady {
            plan: &from,
            io: &io,
            prefix: &own,
            runtime: &f.rt,
            waited: Duration::ZERO,
            reason: "SteamAPI_Init failed",
        },
    )
    .unwrap();
    let moves = || {
        s.jobs
            .snapshot()
            .iter()
            .filter(|j| j.kind == JobKindTag::MigrateSaves)
            .count()
    };

    // The route moved, and the client has not made the Steam prefix yet.
    assert!(reroute_after_drm(s, &req).await.unwrap());
    let rerouted = plan_it().await;
    assert_eq!(rerouted.prefix.kind(), PrefixIdKind::Steam);
    move_rerouted_saves(s, &req, &rerouted).await;
    assert_eq!(moves(), 0, "no Steam prefix yet: {:?}", s.jobs.snapshot());

    // The client host's part, then the launch.
    let src = crate::services::prefix::steam_prefix_source(s, &f.rt.spec.artifact.id, false)
        .await
        .unwrap();
    let cp = src.create(&JobCx::detached()).await.unwrap();
    let moved = cp.prefix.pfx.as_path().join(&rel);
    let id = compose(&steps(s), &req).await.unwrap();
    assert_eq!(moves(), 1, "{:?}", s.jobs.snapshot());
    assert_eq!(std::fs::read_to_string(&moved).unwrap(), "name=me");
    assert!(save.is_file(), "the old prefix keeps its saves");
    assert_eq!(
        journal(s).get(&id).unwrap().unwrap().prefix,
        cp.prefix.meta.id
    );
    wait(s, id).await;

    // That session is the title's newest now: a save written in the old prefix stays there.
    std::fs::write(&save, "name=later").unwrap();
    let id = compose(&steps(s), &req).await.unwrap();
    wait(s, id).await;
    assert_eq!(moves(), 1, "{:?}", s.jobs.snapshot());
    assert_eq!(std::fs::read_to_string(&moved).unwrap(), "name=me");
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// This Mac's passing verdict for the canary probe `id`'s plan owes (§10.6), as an earlier Play's
/// probe leaves it. A game whose renderer step is validated owes none, so its warm is the full
/// one (a `-p30` server and a client); one that owes a probe is warmed without a server
/// (`warm-skips-probe`, `sessions_a_play_inside_the_warm_window_runs_the_probe_it_owes`).
pub(super) async fn validated(s: &Services, id: &GameId) {
    let attempt = || {
        crate::services::library::launch_attempt(
            s,
            PlanTarget::Game(id.clone()),
            None,
            Vec::new(),
            None,
            LaunchOptions::default(),
            wtm_model::FallbackCursor::default(),
        )
    };
    if let Some(case) = attempt().await.unwrap().probe {
        let r = wtm_plan::ProbeRecord {
            key: case.key,
            canary: case.canary,
            app: case.app,
            passed: true,
            elapsed: Millis(4_000),
            at: 1_793_000_000,
        };
        crate::services::learned::record_probe(&s.root.data, r).unwrap();
    }
    assert!(
        attempt().await.unwrap().probe.is_none(),
        "{id} owes no probe"
    );
}

/// §11.5: `game_warm` readies the game's prefix (created, `d:`, reconciled), pre-warms its shim
/// and leaves its server up with `-p30`; Play then reuses that server. The game's renderer is
/// validated on this Mac (it owes no canary probe), as for the other full-warm cases here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_game_warm_readies_the_prefix_and_leaves_a_30s_server() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    let games = f.dir.path().join("games");
    std::fs::create_dir_all(&games).unwrap();
    let exe = games.join("hello64.exe");
    std::fs::write(&exe, scanfix()).unwrap();
    let g = crate::services::library::game_add_local(
        s,
        crate::api::AddLocalGame {
            exe: exe.display().to_string(),
            title: None,
        },
    )
    .await
    .unwrap();
    validated(s, &g.id).await;
    let st = steps(s);
    assert_eq!(warm(&st, g.id.clone()).await.unwrap(), Warmed::Prefix);
    let prefix = PrefixId::game("hello64", &f.rt.spec.artifact.sha8()).unwrap();
    let p = wtm_prefix::layout::load(&s.root.data.join("prefixes").join(prefix.as_str())).unwrap();
    assert_eq!(
        wtm_prefix::drives::target(p.pfx.as_path(), DriveLetter::D).as_deref(),
        Some(games.as_path())
    );
    let server = f.sup.server(&prefix).expect("the warm server");
    let args = SystemOs.process(server.pid).unwrap().unwrap().args;
    assert!(args.contains("-p30"), "{args}");
    let shim = st
        .shims
        .ensure(
            &ShimTarget::game("hello64", "hello64").unwrap(),
            &f.rt,
            None,
        )
        .unwrap();
    assert!(shim.prewarm.is_none(), "pre-warmed by the warm");
    // Play: the same server serves the session.
    let id = compose(&st, &play(&g.id)).await.unwrap();
    let rec = journal(s).get(&id).unwrap().unwrap();
    assert_eq!(rec.wineserver.map(|w| w.pid), Some(server.pid));
    // A warm while the game runs leaves it alone.
    let _ = warm(&st, g.id.clone()).await;
    let r = wait(s, id).await;
    assert!(
        matches!(r.outcome, Outcome::CleanExit { .. } | Outcome::NoWindow),
        "{r:?}"
    );
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// T2: a warm runs a Windows client even when the bundle has had its one-time pre-warm, because
/// the first client of a new server starts the prefix's system processes (1.1 s of a Play,
/// measured). A warm that only starts the server passes every test above and misses T2.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_warm_runs_a_client_on_a_bundle_already_prewarmed() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    let games = f.dir.path().join("games");
    std::fs::create_dir_all(&games).unwrap();
    let exe = games.join("hello64.exe");
    std::fs::write(&exe, scanfix()).unwrap();
    let g = crate::services::library::game_add_local(
        s,
        crate::api::AddLocalGame {
            exe: exe.display().to_string(),
            title: None,
        },
    )
    .await
    .unwrap();
    validated(s, &g.id).await;
    let st = steps(s);
    assert_eq!(warm(&st, g.id.clone()).await.unwrap(), Warmed::Prefix);
    let prefix = PrefixId::game("hello64", &f.rt.spec.artifact.sha8()).unwrap();
    let p = wtm_prefix::layout::load(&s.root.data.join("prefixes").join(prefix.as_str())).unwrap();
    // The bundle is marked, so nothing but the warm's own client can start `cmd` now, and this
    // one leaves a child behind to show it ran.
    let state = p.pfx.as_path().join(".fake-wine");
    std::fs::write(state.join("script"), "cmd child:hang\n").unwrap();
    assert_eq!(warm(&st, g.id.clone()).await.unwrap(), Warmed::Prefix);
    let clients = std::fs::read_dir(state.join("clients")).map_or(0, Iterator::count);
    assert_eq!(clients, 1, "the warm's client left its child");
    let _ = f.sup.shutdown().await;
}

/// The events logged while a future runs (`WithSubscriber`), as their message and their other
/// fields: the composer's "canary probe …" lines are logged by `start_attempt` itself, in that
/// future.
#[derive(Clone, Default)]
struct Logged(Arc<Mutex<Vec<(String, String)>>>);

impl Logged {
    fn has(&self, message: &str) -> bool {
        self.0.lock().unwrap().iter().any(|(m, _)| m == message)
    }

    /// The "canary probe …" lines, with their fields (a probe not run says why).
    fn probe_lines(&self) -> Vec<String> {
        let lines = self.0.lock().unwrap();
        lines
            .iter()
            .filter(|(m, _)| m.contains("canary probe"))
            .map(|(m, f)| format!("{m}{f}"))
            .collect()
    }
}

/// An event's message, and its other fields as ` name=value`.
struct Message<'a>(&'a mut String, &'a mut String);

impl tracing::field::Visit for Message<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            *self.0 = format!("{value:?}");
        } else {
            self.1.push_str(&format!(" {}={value:?}", field.name()));
        }
    }
}

impl tracing::Subscriber for Logged {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let (mut m, mut f) = (String::new(), String::new());
        event.record(&mut Message(&mut m, &mut f));
        self.0.lock().unwrap().push((m, f));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// The store roots of the D3D11 x64 chain (DXMT first), as an install leaves them, so a D3D11
/// game's plan owes the DXMT probe (`learned`'s T1 worlds put down the same).
async fn put_d3d11_artifacts(s: &Services) {
    // Opened first: the store's startup cleanup (once per root and process) then leaves these be.
    crate::services::artifacts::open_store(s).await.unwrap();
    let loaded = wtm_catalog::compiled().unwrap();
    let c = loaded.catalog();
    for id in [
        "renderer/dxmt-0.80",
        "renderer/dxvk-macos-1.10.3-repack-builtin",
        "renderer/moltenvk-1.4.2",
    ] {
        let r = c
            .artifact_ref(&wtm_model::ArtifactId::new(id).unwrap())
            .unwrap();
        let root = s
            .root
            .data
            .join("artifacts")
            .join(r.id.kind().dir())
            .join(format!("{}-{}", r.id.name(), r.sha8()));
        std::fs::create_dir_all(root).unwrap();
    }
}

/// The attempt's own end in the journal (`session_wait` waits for the loop, which only
/// `play_loop` drives).
async fn attempt_end(s: &Services, id: &SessionId) -> OutcomeRecord {
    let t0 = std::time::Instant::now();
    loop {
        let rec = journal(s).get(id).unwrap().expect("journaled");
        if let Some(o) = rec.outcome {
            return o;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "{rec:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Open item `warm-skips-probe` (contract-changes "M4: follow-up canary-game-needs-prefix" §2,
/// option (c)): a page view's warm on a game whose plan owes a canary probe (§10.6; a D3D11 game
/// that never ran, DXMT unvalidated) readies the prefix but leaves its server down, so the Play
/// right after it, inside the warm's 30 s window, runs the probe it owes in a throwaway clone
/// ("canary probe before the launch", one passing verdict, no clone left) and never logs "canary
/// probe not run". Before, the warm's `-p30` server made the clone refuse `busy` and the Play
/// skipped the probe. With the verdict recorded the game owes none, and its warm is the full one
/// again: a `-p30` server that the next Play (no probe) reuses.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_play_inside_the_warm_window_runs_the_probe_it_owes() {
    use tracing::instrument::WithSubscriber as _;
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    put_d3d11_artifacts(s).await;
    let g = d3d11_game(s, f.dir.path()).await;
    let case = owed_probe(s, &g).await.expect("a first Play owes a probe");
    assert_eq!(case.key.renderer.as_str(), "dxmt-0.80");
    let st = steps(s);
    let prefix = st.plan(&play(&g), &None).await.unwrap().plan.prefix;
    let lp = ProductLoop {
        s: s.clone(),
        shims: st.shims.clone(),
        gate: st.gate,
    };

    // The page view's warm, then Play at once.
    let warmed = warm(&st, g.clone()).await.unwrap();
    let served = f.sup.server(&prefix).map(|h| h.pid);
    let made =
        wtm_prefix::layout::read_meta(&wtm_prefix::layout::prefix_dir(&s.root.data, &prefix))
            .unwrap();
    let logged = Logged::default();
    let first = lp
        .start(&play(&g), wtm_model::FallbackCursor::default(), 0, None)
        .with_subscriber(logged.clone())
        .await
        .unwrap();
    assert!(
        !logged.has("canary probe not run"),
        "the Play skipped its probe: {:?}",
        logged.probe_lines()
    );
    assert!(
        logged.has("canary probe before the launch"),
        "{:?}",
        logged.probe_lines()
    );
    let probes = crate::services::learned::load_probes(&s.root.data).unwrap();
    assert_eq!(probes.len(), 1, "the probe ran: {probes:?}");
    assert!(probes[0].passed, "{probes:?}");
    assert_eq!(probes[0].key, case.key);
    assert!(
        probe_clones(s).is_empty(),
        "the clone went: {:?}",
        probe_clones(s)
    );
    assert_eq!(warmed, Warmed::ProbeOwed);
    assert_eq!(served, None, "the warm left the server down");
    assert!(logged.has("no warm server to end: no server runs there"));
    assert!(
        made.is_some_and(|m| m.role == wtm_model::PrefixRole::Game { game: g.clone() }),
        "the warm still made the game's prefix"
    );
    assert_eq!(first.plan.prefix, prefix);
    assert_eq!(
        first.plan.chosen_choice().map(|c| c.renderer.as_str()),
        Some("dxmt-0.80")
    );
    let ended = attempt_end(s, &first.session).await;
    assert_eq!(ended.outcome, Outcome::CleanExit { code: 0 }, "{ended:?}");

    // The verdict holds: the game owes no probe, so its warm leaves a `-p30` server and the next
    // Play reuses it without a probe.
    assert_eq!(warm(&st, g.clone()).await.unwrap(), Warmed::Prefix);
    let server = f.sup.server(&prefix).expect("the warm server");
    let args = SystemOs.process(server.pid).unwrap().unwrap().args;
    assert!(args.contains("-p30"), "{args}");
    let logged = Logged::default();
    let second = lp
        .start(&play(&g), wtm_model::FallbackCursor::default(), 0, None)
        .with_subscriber(logged.clone())
        .await
        .unwrap();
    assert!(
        logged.probe_lines().is_empty(),
        "{:?}",
        logged.probe_lines()
    );
    let rec = journal(s).get(&second.session).unwrap().unwrap();
    assert_eq!(rec.wineserver.map(|w| w.pid), Some(server.pid));
    let ended = attempt_end(s, &second.session).await;
    assert_eq!(ended.outcome, Outcome::CleanExit { code: 0 }, "{ended:?}");
    assert_eq!(
        crate::services::learned::load_probes(&s.root.data)
            .unwrap()
            .len(),
        1
    );
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// A D3D11 game (`game.exe` importing `d3d11.dll`) added from `dir/games`: its chain's head is
/// DXMT, whose probe it owes until this Mac has a verdict.
async fn d3d11_game(s: &Services, dir: &Path) -> GameId {
    let games = dir.join("games");
    std::fs::create_dir_all(&games).unwrap();
    let exe = games.join("game.exe");
    std::fs::write(&exe, pe(&["d3d11.dll"])).unwrap();
    crate::services::library::game_add_local(
        s,
        crate::api::AddLocalGame {
            exe: exe.display().to_string(),
            title: Some("Probed Game".into()),
        },
    )
    .await
    .unwrap()
    .id
}

/// The probe `id`'s Play would run first (`library::LaunchAttempt::probe`), if one is owed.
async fn owed_probe(s: &Services, id: &GameId) -> Option<wtm_plan::probe::ProbeCase> {
    owed_probe_on(s, id, None).await
}

/// [`owed_probe`] for a Play on `renderer` (`run --renderer`).
async fn owed_probe_on(
    s: &Services,
    id: &GameId,
    renderer: Option<RendererId>,
) -> Option<wtm_plan::probe::ProbeCase> {
    crate::services::library::launch_attempt(
        s,
        PlanTarget::Game(id.clone()),
        renderer,
        Vec::new(),
        None,
        LaunchOptions::default(),
        wtm_model::FallbackCursor::default(),
    )
    .await
    .unwrap()
    .probe
}

/// The `s-probe-*` clones under the data root.
fn probe_clones(s: &Services) -> Vec<String> {
    std::fs::read_dir(s.root.data.join("prefixes"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("s-probe-"))
        .collect()
}

/// Whether the process `p` still runs.
pub(super) fn alive(p: wtm_model::ProcRef) -> bool {
    SystemOs
        .process(p.pid)
        .unwrap()
        .is_some_and(|i| !i.zombie && same_start(i.start_time, p.start_time))
}

/// Open item `warm-skips-probe`, the review's residual: the warm decides from its own plan, so a
/// plan that comes to owe a probe inside the warm's 30 s found the warm's `-p30` server, and the
/// Play skipped its probe ("canary probe not run"). Here DXMT is validated, so the page view's
/// warm is the full one; then the user drags DXVK to the head of the game's chain
/// (`game_overrides_set`, "drag to reorder"), and the Play owes DXVK's probe. The Play ends the
/// warm's idle server (no session runs there), clones the prefix and runs the probe ("canary
/// probe before the launch", a passing verdict for DXVK, no clone left), then launches on DXVK
/// on a server of its own. The world's servers hold Wine's server lock ([`real_server_locks`]),
/// so without the fix the clone of the served prefix is refused `busy`, as on real Wine: "canary
/// probe not run". The warm and the Play are one process here (the app's shape); for two, see
/// `sessions_a_run_ends_another_processes_warm_server_for_the_probe_it_owes`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_play_whose_plan_came_to_owe_a_probe_ends_the_warm_server_for_it() {
    use tracing::instrument::WithSubscriber as _;
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    real_server_locks(&f);
    let s = &f.s;
    put_d3d11_artifacts(s).await;
    let g = d3d11_game(s, f.dir.path()).await;
    validated(s, &g).await;
    let st = steps(s);
    let lp = ProductLoop {
        s: s.clone(),
        shims: st.shims.clone(),
        gate: st.gate,
    };
    assert_eq!(warm(&st, g.clone()).await.unwrap(), Warmed::Prefix);
    let prefix = st.plan(&play(&g), &None).await.unwrap().plan.prefix;
    let warm_server = f.sup.server(&prefix).expect("the warm's server");

    crate::services::library::game_overrides_set(
        s,
        g.clone(),
        crate::api::UserOverridesDto {
            chain: Some(vec![
                RendererId::new("dxvk-macos-1.10.3").unwrap(),
                RendererId::new("dxmt-0.80").unwrap(),
            ]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let owed = owed_probe(s, &g).await.expect("DXVK's probe is owed now");
    assert_eq!(owed.key.renderer.as_str(), "dxvk-macos-1.10.3");
    assert!(alive(warm_server), "still inside the warm's window");

    let logged = Logged::default();
    let first = lp
        .start(&play(&g), wtm_model::FallbackCursor::default(), 0, None)
        .with_subscriber(logged.clone())
        .await
        .unwrap();
    assert!(
        !logged.has("canary probe not run"),
        "the Play skipped its probe: {:?}",
        logged.probe_lines()
    );
    assert!(
        logged.has("canary probe before the launch"),
        "{:?}",
        logged.probe_lines()
    );
    assert!(logged.has("ending an idle server"));
    let probes = crate::services::learned::load_probes(&s.root.data).unwrap();
    assert!(
        probes.iter().any(|r| r.key == owed.key && r.passed),
        "{probes:?}"
    );
    assert!(probe_clones(s).is_empty(), "{:?}", probe_clones(s));
    assert!(!alive(warm_server), "the warm's server went");
    assert_eq!(first.plan.prefix, prefix);
    assert_eq!(
        first.plan.chosen_choice().map(|c| c.renderer.as_str()),
        Some("dxvk-macos-1.10.3")
    );
    let rec = journal(s).get(&first.session).unwrap().unwrap();
    assert!(
        rec.wineserver.is_some_and(|w| w.pid != warm_server.pid),
        "{rec:?}"
    );
    let ended = attempt_end(s, &first.session).await;
    assert_eq!(ended.outcome, Outcome::CleanExit { code: 0 }, "{ended:?}");
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// Sitting block 1.2 (k), root 2 (2026-11-11, real Wine): `wintomac game warm`, then `wintomac
/// run <game> --renderer dxvk-macos-1.10.3` inside the warm's 30 s. They are two processes, so
/// the run's supervisor has not attached the game's prefix when its probe looks for a server
/// there (a launch attaches at its prefix step, after the probe): it saw none and ended nothing,
/// while the clone, which reads the server's lock itself, refused the served prefix. The run
/// logged "canary probe not run … busy" and the game ran unprobed. Every other case here warms
/// and plays through one supervisor (the app's shape), where the warm has attached the prefix,
/// which is why they passed. Here the warm is another process's ([`process`]) and the world's
/// servers hold Wine's server lock ([`real_server_locks`]), as in the sitting; the run attaches
/// the prefix before it asks (`prefix::attach_existing`), ends the other process's idle `-p30`
/// server, probes DXVK in a clone and launches on a server of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_run_ends_another_processes_warm_server_for_the_probe_it_owes() {
    use tracing::instrument::WithSubscriber as _;
    // No dev lock: the sitting's CLI calls join one outer `with-lock wine` (and production has
    // none), so the warm's server lives on while the run starts Wine.
    let f = fx_locked(
        FakeSteamClientHost::new(SteamClientState::Ready, true),
        true,
        false,
    )
    .await;
    real_server_locks(&f);
    let s = &f.s;
    put_d3d11_artifacts(s).await;
    let g = d3d11_game(s, f.dir.path()).await;
    validated(s, &g).await;

    // `wintomac game warm <game>`: DXMT is validated, so the warm is the full one.
    let (warm_s, warm_sup, _) = process(f.dir.path(), DevLockPolicy::None, Some(f.host.clone()));
    assert_eq!(
        warm(&steps(&warm_s), g.clone()).await.unwrap(),
        Warmed::Prefix
    );
    let st = steps(s);
    let prefix = st.plan(&play(&g), &None).await.unwrap().plan.prefix;
    let warm_server = warm_sup.server(&prefix).expect("the warm's server");
    let args = SystemOs.process(warm_server.pid).unwrap().unwrap().args;
    assert!(args.contains("-p30"), "{args}");
    let pfx = wtm_prefix::layout::load(&wtm_prefix::layout::prefix_dir(&s.root.data, &prefix))
        .unwrap()
        .pfx;
    assert_eq!(
        wtm_prefix::server::server_pid(pfx.as_path()),
        u32::try_from(warm_server.pid).ok(),
        "the warm's server holds the prefix's server lock"
    );
    // What the sitting met: this process has not attached the prefix, so its host knows no
    // server there, while the prefix is served.
    assert!(f.sup.server(&prefix).is_none());

    // `wintomac run <game> --renderer dxvk-macos-1.10.3`, in this process.
    let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
    let owed = owed_probe_on(s, &g, Some(dxvk.clone()))
        .await
        .expect("DXVK's probe is owed");
    assert_eq!(owed.key.renderer, dxvk);
    let req = LaunchRequest {
        renderer: Some(dxvk.clone()),
        ..play(&g)
    };
    let lp = ProductLoop {
        s: s.clone(),
        shims: st.shims.clone(),
        gate: st.gate,
    };
    assert!(alive(warm_server), "still inside the warm's window");
    let logged = Logged::default();
    let first = lp
        .start(&req, wtm_model::FallbackCursor::default(), 0, None)
        .with_subscriber(logged.clone())
        .await
        .unwrap();
    assert!(
        !logged.has("canary probe not run"),
        "the run skipped its probe: {:?}",
        logged.probe_lines()
    );
    assert!(
        logged.has("canary probe before the launch"),
        "{:?}",
        logged.probe_lines()
    );
    assert!(logged.has("ending an idle server"));
    let probes = crate::services::learned::load_probes(&s.root.data).unwrap();
    assert!(
        probes.iter().any(|r| r.key == owed.key && r.passed),
        "{probes:?}"
    );
    assert!(probe_clones(s).is_empty(), "{:?}", probe_clones(s));
    assert!(!alive(warm_server), "the warm's server went");
    assert_eq!(first.plan.prefix, prefix);
    assert_eq!(
        first.plan.chosen_choice().map(|c| c.renderer.as_str()),
        Some("dxvk-macos-1.10.3")
    );
    let rec = journal(s).get(&first.session).unwrap().unwrap();
    assert!(
        rec.wineserver.is_some_and(|w| w.pid != warm_server.pid),
        "{rec:?}"
    );
    let ended = attempt_end(s, &first.session).await;
    assert_eq!(ended.outcome, Outcome::CleanExit { code: 0 }, "{ended:?}");
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
    let drained = warm_sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// Root 2 once more, closer to two CLI calls than [`process`] alone gets: the warm's process is
/// gone when the run starts (its services and supervisor are dropped, as after `wintomac game
/// warm` has exited), so nothing tracks the warm's server or reaps it; it serves the prefix and
/// holds its server lock, and that is all. The run finds it by that lock, ends it, probes DXVK
/// and launches on a server of its own. (From the review of 2026-11-14, which ran this shape to
/// see that the two-supervisor fixture had not hidden anything on the tested path.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_run_probes_after_the_warm_process_is_gone() {
    use tracing::instrument::WithSubscriber as _;
    let f = fx_locked(
        FakeSteamClientHost::new(SteamClientState::Ready, true),
        true,
        false,
    )
    .await;
    real_server_locks(&f);
    let s = &f.s;
    put_d3d11_artifacts(s).await;
    let g = d3d11_game(s, f.dir.path()).await;
    validated(s, &g).await;
    let st = steps(s);
    let prefix = st.plan(&play(&g), &None).await.unwrap().plan.prefix;

    // `wintomac game warm <game>`, start to exit.
    let warm_server = {
        let (warm_s, warm_sup, _) =
            process(f.dir.path(), DevLockPolicy::None, Some(f.host.clone()));
        assert_eq!(
            warm(&steps(&warm_s), g.clone()).await.unwrap(),
            Warmed::Prefix
        );
        warm_sup.server(&prefix).expect("the warm's server")
    };
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(alive(warm_server), "the warm's server outlives its process");
    assert!(f.sup.server(&prefix).is_none());

    // `wintomac run <game> --renderer dxvk-macos-1.10.3`.
    let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
    let owed = owed_probe_on(s, &g, Some(dxvk.clone()))
        .await
        .expect("DXVK's probe is owed");
    let req = LaunchRequest {
        renderer: Some(dxvk),
        ..play(&g)
    };
    let lp = ProductLoop {
        s: s.clone(),
        shims: st.shims.clone(),
        gate: st.gate,
    };
    let logged = Logged::default();
    let first = lp
        .start(&req, wtm_model::FallbackCursor::default(), 0, None)
        .with_subscriber(logged.clone())
        .await
        .unwrap();
    assert!(
        !logged.has("canary probe not run"),
        "the run skipped its probe: {:?}",
        logged.probe_lines()
    );
    assert!(
        logged.has("canary probe before the launch"),
        "{:?}",
        logged.probe_lines()
    );
    assert!(logged.has("ending an idle server"));
    assert!(!alive(warm_server), "the warm's server went");
    let probes = crate::services::learned::load_probes(&s.root.data).unwrap();
    assert!(
        probes.iter().any(|r| r.key == owed.key && r.passed),
        "{probes:?}"
    );
    assert!(probe_clones(s).is_empty(), "{:?}", probe_clones(s));
    let rec = journal(s).get(&first.session).unwrap().unwrap();
    assert!(
        rec.wineserver.is_some_and(|w| w.pid != warm_server.pid),
        "{rec:?}"
    );
    let ended = attempt_end(s, &first.session).await;
    assert_eq!(ended.outcome, Outcome::CleanExit { code: 0 }, "{ended:?}");
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// The other side of `end_warm_server`: a probe ends only a warm's server. Here the game owes
/// DXMT's probe, so its warm leaves the prefix cold, and then a program that is not a session runs
/// there on a `-p3` server, as the dependencies stage's installers do (no journal row). The Play's
/// probe (`run_probe`, which `start_attempt` runs first) leaves that server and its program alone
/// and is not run (no verdict, no clone left), so the launch goes on without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_probe_never_ends_a_server_that_is_not_a_warms() {
    use tracing::instrument::WithSubscriber as _;
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    real_server_locks(&f);
    let s = &f.s;
    put_d3d11_artifacts(s).await;
    let g = d3d11_game(s, f.dir.path()).await;
    let case = owed_probe(s, &g).await.expect("DXMT's probe is owed");
    let st = steps(s);
    assert_eq!(warm(&st, g.clone()).await.unwrap(), Warmed::ProbeOwed);
    let prefix = st.plan(&play(&g), &None).await.unwrap().plan.prefix;
    assert!(f.sup.server(&prefix).is_none());

    // An installer that runs until the drain, through the host as the stage runs one.
    let p =
        wtm_prefix::layout::load(&wtm_prefix::layout::prefix_dir(&s.root.data, &prefix)).unwrap();
    let state = p.pfx.as_path().join(".fake-wine");
    std::fs::write(state.join("script"), "installer.exe hang\n").unwrap();
    let handle = f.sup.attach(&p, &f.rt).await.unwrap();
    let sup = f.sup.clone();
    let installer = tokio::spawn(async move {
        sup.run_tool(
            &handle,
            WineTool::Exe {
                program: wtm_model::DosPath::new("C:\\installer.exe").unwrap(),
                args: Vec::new(),
            },
            Duration::from_secs(60),
        )
        .await
    });
    let t0 = std::time::Instant::now();
    while std::fs::read_dir(state.join("clients")).map_or(0, Iterator::count) == 0 {
        assert!(t0.elapsed() < Duration::from_secs(20), "the installer runs");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let server = f.sup.server(&prefix).expect("the installer's server");
    let args = SystemOs.process(server.pid).unwrap().unwrap().args;
    assert!(args.contains("-p3"), "{args}");

    // The clone of the served prefix is refused `busy` (the installer's server holds the
    // prefix's server lock, `real_server_locks`).
    let logged = Logged::default();
    let r = run_probe(s, &play(&g), case, &prefix)
        .with_subscriber(logged.clone())
        .await;
    assert!(
        matches!(&r, Err(e) if e.kind == ErrorKind::Busy && e.message.contains("is in use")),
        "{r:?}"
    );
    assert!(!logged.has("ending an idle server"));
    assert!(logged.has("no warm server to end: the server there is not a warm's"));
    assert!(alive(server), "the installer's server stays");
    assert!(!installer.is_finished(), "the installer still runs");
    assert!(
        crate::services::learned::load_probes(&s.root.data)
            .unwrap()
            .is_empty()
    );
    assert!(probe_clones(s).is_empty(), "{:?}", probe_clones(s));
    let _ = f.sup.shutdown().await;
    let _ = installer.await;
}

/// And a server with a live session is never ended, a warm's `-p30` one included. The page view's
/// warm leaves its server, the game starts on it and keeps running, and then another process (a
/// CLI `run --renderer` beside the app) comes to owe DXVK's probe for the same game. Its probe
/// reads the journal first and touches nothing: the prefix is not even attached there, the server
/// and the game stay, and the probe is not run (`busy`: the clone refuses the served prefix).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_probe_never_ends_the_server_of_a_running_game() {
    use tracing::instrument::WithSubscriber as _;
    let f = fx_locked(
        FakeSteamClientHost::new(SteamClientState::Ready, true),
        true,
        false,
    )
    .await;
    real_server_locks(&f);
    let s = &f.s;
    put_d3d11_artifacts(s).await;
    let g = d3d11_game(s, f.dir.path()).await;
    validated(s, &g).await;
    let st = steps(s);
    assert_eq!(warm(&st, g.clone()).await.unwrap(), Warmed::Prefix);
    let prefix = st.plan(&play(&g), &None).await.unwrap().plan.prefix;
    let warm_server = f.sup.server(&prefix).expect("the warm's server");
    let args = SystemOs.process(warm_server.pid).unwrap().unwrap().args;
    assert!(args.contains("-p30"), "{args}");

    // The game runs until it is stopped, on the warm's server.
    let p =
        wtm_prefix::layout::load(&wtm_prefix::layout::prefix_dir(&s.root.data, &prefix)).unwrap();
    std::fs::write(
        p.pfx.as_path().join(".fake-wine/script"),
        format!("game.exe {}\n", Script::new().window().hang().encode()),
    )
    .unwrap();
    let lp = ProductLoop {
        s: s.clone(),
        shims: st.shims.clone(),
        gate: st.gate,
    };
    let running = lp
        .start(&play(&g), wtm_model::FallbackCursor::default(), 0, None)
        .await
        .unwrap();
    let rec = journal(s).get(&running.session).unwrap().unwrap();
    assert!(rec.is_live(), "{rec:?}");
    assert_eq!(rec.wineserver.map(|w| w.pid), Some(warm_server.pid));

    // Another process's Play of the game on DXVK owes that probe.
    let (cli_s, cli_sup, _) = process(f.dir.path(), DevLockPolicy::None, Some(f.host.clone()));
    let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
    let case = owed_probe_on(&cli_s, &g, Some(dxvk.clone()))
        .await
        .expect("DXVK's probe is owed");
    let req = LaunchRequest {
        renderer: Some(dxvk),
        ..play(&g)
    };
    let logged = Logged::default();
    let r = run_probe(&cli_s, &req, case, &prefix)
        .with_subscriber(logged.clone())
        .await;
    assert!(
        matches!(&r, Err(e) if e.kind == ErrorKind::Busy && e.message.contains("is in use")),
        "{r:?}"
    );
    assert!(!logged.has("ending an idle server"));
    assert!(logged.has("no warm server to end: a session is live there"));
    assert!(
        cli_sup.server(&prefix).is_none(),
        "the prefix was not attached"
    );
    assert!(alive(warm_server), "the game's server stays");
    let rec = journal(s).get(&running.session).unwrap().unwrap();
    assert!(rec.is_live(), "the game still runs: {rec:?}");
    assert!(
        crate::services::learned::load_probes(&s.root.data)
            .unwrap()
            .iter()
            .all(|r| r.key.renderer.as_str() != "dxvk-macos-1.10.3")
    );
    assert!(probe_clones(s).is_empty(), "{:?}", probe_clones(s));

    session_stop(s, running.session.clone(), StopModeDto::Force)
        .await
        .unwrap();
    let _ = attempt_end(s, &running.session).await;
    let _ = f.sup.shutdown().await;
    let _ = cli_sup.shutdown().await;
}

/// The review of `end_warm_server` (2026-11-14): its one journal read came before the attach, the
/// attach waits for the prefix lock (up to 60 s, while another process's prefix step holds it),
/// and nothing looked again before the stop. A game that started on the warm's `-p30` server
/// during that wait lost its server and ended `Crash { code: 137 }`.
///
/// Here the test holds the game's prefix lock, as a launch's prefix step does. Another process's
/// probe for DXVK reads the journal (no session), says so and waits in the attach. The game then
/// starts on the warm's server (its row is live), and the lock is let go. The probe reads the
/// journal again as its last step before the stop: it ends nothing, the clone refuses the served
/// prefix (`busy`, no verdict), and the game runs on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_probe_reads_the_journal_again_after_its_wait_for_the_prefix_lock() {
    use tracing::instrument::WithSubscriber as _;
    let f = fx_locked(
        FakeSteamClientHost::new(SteamClientState::Ready, true),
        true,
        false,
    )
    .await;
    real_server_locks(&f);
    let s = &f.s;
    put_d3d11_artifacts(s).await;
    let g = d3d11_game(s, f.dir.path()).await;
    validated(s, &g).await;
    let st = steps(s);
    assert_eq!(warm(&st, g.clone()).await.unwrap(), Warmed::Prefix);
    let planned = st.plan(&play(&g), &None).await.unwrap().plan;
    let prefix = planned.prefix.clone();
    let warm_server = f.sup.server(&prefix).expect("the warm's server");
    let args = SystemOs.process(warm_server.pid).unwrap().unwrap().args;
    assert!(args.contains("-p30"), "{args}");
    // The game runs until it is stopped.
    let p =
        wtm_prefix::layout::load(&wtm_prefix::layout::prefix_dir(&s.root.data, &prefix)).unwrap();
    std::fs::write(
        p.pfx.as_path().join(".fake-wine/script"),
        format!("game.exe {}\n", Script::new().window().hang().encode()),
    )
    .unwrap();

    // Another process's Play of the game on DXVK owes that probe.
    let (cli_s, cli_sup, _) = process(f.dir.path(), DevLockPolicy::None, Some(f.host.clone()));
    let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
    let case = owed_probe_on(&cli_s, &g, Some(dxvk.clone()))
        .await
        .expect("DXVK's probe is owed");
    let req = LaunchRequest {
        renderer: Some(dxvk),
        ..play(&g)
    };

    // A launch's prefix step holds the prefix lock (`ensure_for_launch`).
    let held = wtm_prefix::lock::PrefixLock::acquire_blocking(
        &s.root.data,
        &format!("prefix-{prefix}"),
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    let logged = Logged::default();
    let probe = {
        let (cli_s, req, prefix, logged) =
            (cli_s.clone(), req.clone(), prefix.clone(), logged.clone());
        tokio::spawn(async move {
            run_probe(&cli_s, &req, case, &prefix)
                .with_subscriber(logged)
                .await
        })
    };
    // The probe has read the journal, found no session and gone on to the attach, which waits.
    let t0 = std::time::Instant::now();
    while !logged.has("looking for a warm server to end: no session is live there") {
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "the probe's first read"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!probe.is_finished(), "the probe waits for the prefix lock");
    assert!(
        cli_sup.server(&prefix).is_none(),
        "the prefix is not attached there yet"
    );

    // That launch's game starts on the warm's server, and its row is in the journal.
    let plan = LaunchPlan {
        prefix_ops: Vec::new(),
        ..planned
    };
    let session = start_spawn(s, &play(&g), &plan).await.unwrap();
    let rec = journal(s).get(&session).unwrap().unwrap();
    assert!(rec.is_live(), "{rec:?}");
    assert_eq!(rec.wineserver.map(|w| w.pid), Some(warm_server.pid));
    assert!(!probe.is_finished(), "the probe still waits");

    drop(held);
    let r = tokio::time::timeout(Duration::from_secs(60), probe)
        .await
        .expect("the probe returns once the lock is free")
        .unwrap();
    assert!(
        !logged.has("ending an idle server"),
        "the probe ended the server of a game that started during its wait"
    );
    assert!(
        logged.has("no warm server to end: a session went live there meanwhile"),
        "the journal is read again after the wait"
    );
    assert!(!logged.has("no warm server to end: a session is live there"));
    assert!(
        matches!(&r, Err(e) if e.kind == ErrorKind::Busy && e.message.contains("is in use")),
        "{r:?}"
    );
    assert!(alive(warm_server), "the game's server stays");
    // A game whose server was killed is `Exited` well within this.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let rec = journal(s).get(&session).unwrap().unwrap();
    assert!(rec.is_live(), "the game still runs: {rec:?}");
    assert!(
        crate::services::learned::load_probes(&s.root.data)
            .unwrap()
            .iter()
            .all(|r| r.key.renderer.as_str() != "dxvk-macos-1.10.3")
    );
    assert!(probe_clones(s).is_empty(), "{:?}", probe_clones(s));

    session_stop(s, session.clone(), StopModeDto::Force)
        .await
        .unwrap();
    let _ = attempt_end(s, &session).await;
    let _ = f.sup.shutdown().await;
    let _ = cli_sup.shutdown().await;
}

/// A `PrefixProcesses` that passes everything on to `inner` and notes, at each stop, whether the
/// stopped prefix's lock (`prefix-<id>`) was held at that moment.
struct LockWatch {
    inner: Arc<dyn PrefixProcesses>,
    data: PathBuf,
    stops: Mutex<Vec<(PrefixId, bool)>>,
}

impl LockWatch {
    fn held(&self, prefix: &PrefixId) -> bool {
        wtm_store::locks::Locks::new(wtm_store::Paths::custom(&self.data).locks())
            .is_held(&format!("prefix-{prefix}"))
            .unwrap()
    }
}

#[async_trait]
impl WineExec for LockWatch {
    async fn run_tool(
        &self,
        p: &PrefixHandle,
        t: WineTool,
        d: Duration,
    ) -> Result<ToolOutput, CoreError> {
        self.inner.run_tool(p, t, d).await
    }
}

#[async_trait]
impl PrefixProcesses for LockWatch {
    async fn attach(
        &self,
        p: &InstalledPrefix,
        r: &InstalledRuntime,
    ) -> Result<PrefixHandle, CoreError> {
        self.inner.attach(p, r).await
    }
    async fn ensure_server(&self, p: &PrefixId, l: Linger) -> Result<PrefixHandle, CoreError> {
        self.inner.ensure_server(p, l).await
    }
    async fn spawn(&self, spec: ProcessSpec, io: &SessionIo) -> Result<StartedProcess, CoreError> {
        self.inner.spawn(spec, io).await
    }
    async fn reg_import(&self, p: &PrefixId, o: &[wtm_model::PrefixOp]) -> Result<(), CoreError> {
        self.inner.reg_import(p, o).await
    }
    async fn stop(&self, p: &PrefixId, t: StopTarget, m: StopMode) -> Result<(), CoreError> {
        let held = self.held(p);
        self.stops.lock().unwrap().push((p.clone(), held));
        self.inner.stop(p, t, m).await
    }
    async fn server(&self, p: &PrefixId) -> Result<Option<wtm_model::ProcRef>, CoreError> {
        self.inner.server(p).await
    }
    async fn release_idle(&self) {
        self.inner.release_idle().await;
    }
}

/// The other half of the review's fix: the probe keeps the prefix lock, which its attach took,
/// until the warm's server is gone, so no other process is inside its prefix step (a launch's
/// reconcile, whose registry import runs through that server) while the server is ended. Root
/// 2's shape again, with the run's host watched: at its stop of the game's prefix the prefix
/// lock is held, and it is free again by the time the clone needs it (the probe runs and
/// passes).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_probe_keeps_the_prefix_lock_while_it_ends_the_warm_server() {
    use tracing::instrument::WithSubscriber as _;
    let f = fx_locked(
        FakeSteamClientHost::new(SteamClientState::Ready, true),
        true,
        false,
    )
    .await;
    real_server_locks(&f);
    let s = &f.s;
    put_d3d11_artifacts(s).await;
    let g = d3d11_game(s, f.dir.path()).await;
    validated(s, &g).await;
    let st = steps(s);
    assert_eq!(warm(&st, g.clone()).await.unwrap(), Warmed::Prefix);
    let prefix = st.plan(&play(&g), &None).await.unwrap().plan.prefix;
    let warm_server = f.sup.server(&prefix).expect("the warm's server");

    // Another process's `run --renderer dxvk-macos-1.10.3`, its host watched.
    let (mut cli_s, cli_sup, _) = process(f.dir.path(), DevLockPolicy::None, Some(f.host.clone()));
    let watch = Arc::new(LockWatch {
        inner: Arc::new(cli_sup.clone()),
        data: s.root.data.clone(),
        stops: Mutex::new(Vec::new()),
    });
    cli_s.seams.prefix_processes = Some(watch.clone());
    let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
    let case = owed_probe_on(&cli_s, &g, Some(dxvk.clone()))
        .await
        .expect("DXVK's probe is owed");
    let req = LaunchRequest {
        renderer: Some(dxvk),
        ..play(&g)
    };
    assert!(!watch.held(&prefix));
    let logged = Logged::default();
    let record = run_probe(&cli_s, &req, case, &prefix)
        .with_subscriber(logged.clone())
        .await
        .unwrap();
    assert!(record.passed, "{record:?}");
    assert!(logged.has("ending an idle server"));
    assert!(!alive(warm_server), "the warm's server went");
    let stops: Vec<bool> = watch
        .stops
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, _)| *p == prefix)
        .map(|(_, held)| *held)
        .collect();
    assert_eq!(
        stops,
        [true],
        "one stop of the game's prefix, under its prefix lock"
    );
    assert!(!watch.held(&prefix), "the lock is free after the probe");
    assert!(probe_clones(s).is_empty(), "{:?}", probe_clones(s));
    let _ = cli_sup.shutdown().await;
    let _ = f.sup.shutdown().await;
}

/// `prefix_live` fails closed: a sessions journal that cannot be read counts as a live session,
/// so a probe ends nothing while it cannot know that no game runs on the server (before, an
/// unreadable journal read as "no session" and the warm's server went). Here the journal's
/// directory is replaced by a file after the warm; the probe says so at `warn`, leaves the
/// server, and is refused `busy` by the clone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_probe_ends_nothing_while_the_journal_cannot_be_read() {
    use tracing::instrument::WithSubscriber as _;
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    real_server_locks(&f);
    let s = &f.s;
    put_d3d11_artifacts(s).await;
    let g = d3d11_game(s, f.dir.path()).await;
    validated(s, &g).await;
    let st = steps(s);
    assert_eq!(warm(&st, g.clone()).await.unwrap(), Warmed::Prefix);
    let prefix = st.plan(&play(&g), &None).await.unwrap().plan.prefix;
    let warm_server = f.sup.server(&prefix).expect("the warm's server");
    let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
    let case = owed_probe_on(s, &g, Some(dxvk.clone()))
        .await
        .expect("DXVK's probe is owed");
    let req = LaunchRequest {
        renderer: Some(dxvk),
        ..play(&g)
    };

    let dir = journal(s).dir().to_path_buf();
    let aside = dir.with_extension("aside");
    if dir.exists() {
        std::fs::rename(&dir, &aside).unwrap();
    }
    std::fs::write(&dir, "not a directory").unwrap();
    assert!(journal(s).list().is_err());

    let logged = Logged::default();
    let r = run_probe(s, &req, case, &prefix)
        .with_subscriber(logged.clone())
        .await;
    std::fs::remove_file(&dir).unwrap();
    if aside.exists() {
        std::fs::rename(&aside, &dir).unwrap();
    }
    assert!(!logged.has("ending an idle server"));
    assert!(alive(warm_server), "the server stays");
    assert!(
        logged.has("the sessions journal could not be read: the prefix counts as in use"),
        "said at warn"
    );
    assert!(logged.has("no warm server to end: a session is live there"));
    assert!(
        matches!(&r, Err(e) if e.kind == ErrorKind::Busy && e.message.contains("is in use")),
        "{r:?}"
    );
    assert!(probe_clones(s).is_empty(), "{:?}", probe_clones(s));
    let _ = f.sup.shutdown().await;
}

/// Every way out of `end_warm_server` that ends nothing says which it was (the sitting could not
/// tell which return a run had taken). The two that said nothing: a prefix that is not a game's
/// own (a Steam-prefix title's probe), and a game's prefix that does not exist. The others are
/// asserted where they happen: "a session is live there", "a session went live there
/// meanwhile", "no server runs there", "the server there is not a warm's".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_probe_that_ends_no_server_says_which_way_out_it_took() {
    use tracing::instrument::WithSubscriber as _;
    let dir = tempfile::tempdir().unwrap();
    let (s, sup, rt) = process(dir.path(), DevLockPolicy::None, None);
    let rt8 = rt.spec.artifact.sha8();

    let logged = Logged::default();
    end_warm_server(&s, &PrefixId::steam_local(&rt8).unwrap())
        .with_subscriber(logged.clone())
        .await
        .unwrap();
    assert!(logged.has("no warm server to end: not a game's own prefix"));
    assert!(!logged.has("looking for a warm server to end: no session is live there"));

    let logged = Logged::default();
    let absent = PrefixId::game("no-such-game", &rt8).unwrap();
    end_warm_server(&s, &absent)
        .with_subscriber(logged.clone())
        .await
        .unwrap();
    assert!(logged.has("looking for a warm server to end: no session is live there"));
    assert!(logged.has("no warm server to end: no such prefix"));
    assert!(
        sup.server(&absent).is_none(),
        "nothing was attached or started"
    );
    assert!(!logged.has("ending an idle server"));
}

/// Steps whose plan hangs in an attached scratch prefix (a running game).
struct Hang<'a> {
    s: &'a Services,
    prefix: PrefixId,
    rt: &'a InstalledRuntime,
}

#[async_trait]
impl LaunchSteps for Hang<'_> {
    type Shim = ();
    type Plan = LaunchPlan;

    async fn ensure_shim(&self, _req: &LaunchRequest) -> Result<(), CoreError> {
        Ok(())
    }

    async fn plan(&self, _req: &LaunchRequest, _shim: &()) -> Result<LaunchPlan, CoreError> {
        let mut p = wtm_testkit::contract::harnesses::plan_for(
            &self.prefix,
            EnvSet::new(),
            self.rt.spec.artifact.clone(),
            Script::new().window().hang().program(),
        );
        p.game = None;
        p.deadlines = Deadlines {
            first_window: Millis::from_secs(30),
            ..Deadlines::default()
        };
        Ok(p)
    }

    async fn start(&self, req: &LaunchRequest, plan: &LaunchPlan) -> Result<SessionId, CoreError> {
        start_planned(self.s, req, plan).await
    }
}

/// §7.5 "Concurrency": with a game running (here or in another process: the journal), a second
/// Play is the "Stop X and start Y?" prompt, refused before anything is written; once X is
/// stopped, Y may start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_second_play_is_the_stop_x_and_start_y_prompt() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    let p = fixtures::scratch_prefix(
        &f.dir.path().join("prefixes"),
        "hang",
        &f.rt,
        SyncMode::Msync,
    )
    .unwrap();
    std::fs::create_dir_all(p.pfx.as_path()).unwrap();
    f.sup.attach(&p, &f.rt).await.unwrap();
    let steps = Hang {
        s,
        prefix: p.meta.id.clone(),
        rt: &f.rt,
    };
    let running = compose(&steps, &play(&GameId::steam(1))).await.unwrap();
    let y = LaunchRequest {
        target: PlanTarget::Exe("/x/crashtest.exe".into()),
        ..play(&GameId::steam(1))
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    s.bus
        .add(Arc::new(move |e: CoreEvent| sink.lock().unwrap().push(e)));
    let e = concurrency(s, &y).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict);
    assert_eq!(e.message, "Stop fake and start crashtest?");
    let detail = e.detail.clone().unwrap_or_default();
    assert!(detail.contains("max_gui_sessions=1"), "{detail}");
    assert!(
        detail.contains(&format!("running={running} title=fake")),
        "{detail}"
    );
    // The same facts as an event, so the app need not parse the detail (CCR-3.2-1).
    assert_eq!(
        *seen.lock().unwrap(),
        vec![CoreEvent::Session(SessionEvent::ConcurrencyPrompt {
            running: vec![running.clone()],
            running_titles: vec!["fake".to_owned()],
            wanted: None,
            wanted_title: "crashtest".to_owned(),
            limit: 1,
        })]
    );
    // `run` refuses at once, writing nothing (no shim, no prefix for crashtest).
    let e = run(
        s,
        RunRequest {
            target: y.target.clone(),
            prefix: None,
            renderer: None,
            diagnostics: false,
            timeout_s: None,
            args: Vec::new(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict);
    assert!(!s.root.data.join("shims").exists());
    session_stop(s, running.clone(), StopModeDto::Force)
        .await
        .unwrap();
    let _ = wait(s, running).await;
    concurrency(s, &y).await.unwrap();
}

/// Settings reach the supervisor at each Play (contract-changes "WP-3.2" item 13): at 2, a second
/// session passes `concurrency` and the supervisor's own slot, and a third is the prompt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_settings_reach_the_supervisors_gui_limit() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    let p = fixtures::scratch_prefix(
        &f.dir.path().join("prefixes"),
        "hang",
        &f.rt,
        SyncMode::Msync,
    )
    .unwrap();
    std::fs::create_dir_all(p.pfx.as_path()).unwrap();
    f.sup.attach(&p, &f.rt).await.unwrap();
    let steps = Hang {
        s,
        prefix: p.meta.id.clone(),
        rt: &f.rt,
    };
    let req = play(&GameId::steam(1));
    let first = compose(&steps, &req).await.unwrap();
    let e = compose(&steps, &req).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "the supervisor's limit is 1");

    crate::services::system::settings_set(
        s,
        crate::api::SettingsPatch {
            max_gui_sessions: Some(2),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    concurrency(s, &req).await.unwrap();
    let second = compose(&steps, &req).await.unwrap();

    let e = concurrency(s, &req).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict);
    let detail = e.detail.clone().unwrap_or_default();
    assert!(detail.contains("max_gui_sessions=2"), "{detail}");
    assert_eq!(detail.matches("running=").count(), 2, "{detail}");

    for id in [first, second] {
        session_stop(s, id.clone(), StopModeDto::Force)
            .await
            .unwrap();
        let _ = wait(s, id).await;
    }
}

/// A `PrefixProcesses` that records what it is asked to spawn and stop.
#[derive(Default)]
struct Recorder {
    spawned: Mutex<Vec<ProcessSpec>>,
    stopped: Mutex<Vec<(PrefixId, StopTarget, StopMode)>>,
}

#[async_trait]
impl WineExec for Recorder {
    async fn run_tool(
        &self,
        _p: &PrefixHandle,
        _t: WineTool,
        _d: Duration,
    ) -> Result<ToolOutput, CoreError> {
        Err(CoreError::unsupported("recorder"))
    }
}

#[async_trait]
impl PrefixProcesses for Recorder {
    async fn attach(
        &self,
        _p: &InstalledPrefix,
        _r: &InstalledRuntime,
    ) -> Result<PrefixHandle, CoreError> {
        Err(CoreError::unsupported("recorder"))
    }
    async fn ensure_server(&self, _p: &PrefixId, _l: Linger) -> Result<PrefixHandle, CoreError> {
        Err(CoreError::unsupported("recorder"))
    }
    async fn spawn(&self, spec: ProcessSpec, _io: &SessionIo) -> Result<StartedProcess, CoreError> {
        self.spawned.lock().unwrap().push(spec);
        Err(CoreError::unsupported("recorder"))
    }
    async fn reg_import(&self, _p: &PrefixId, _o: &[wtm_model::PrefixOp]) -> Result<(), CoreError> {
        Ok(())
    }
    async fn stop(&self, p: &PrefixId, t: StopTarget, m: StopMode) -> Result<(), CoreError> {
        self.stopped.lock().unwrap().push((p.clone(), t, m));
        Ok(())
    }
}

fn spec(exe: &str, class: ProcClass) -> ProcessSpec {
    ProcessSpec {
        prefix: PrefixId::steam_local("67e29fb3").unwrap(),
        program: Program {
            exe: wtm_model::DosPath::new(exe).unwrap(),
            args: vec!["-silent".into()],
            cwd: None,
        },
        extra_env: EnvSet::new(),
        launch_model: wtm_model::LaunchModel::Plain,
        class,
        qos: Qos::UserInitiated,
        log: fixtures::path(std::env::temp_dir().join("client.log")),
        ready: ReadyProbe::None,
        ready_deadline: Millis::from_secs(30),
    }
}

/// §11.2 "The Steam client runs through a non-game shim": `steam-client-<rt8>.app` ("Steam
/// (Windows)", no Game Mode keys), and the client's own start (`steam.exe`, Steam-class) goes
/// through it; nothing else does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_the_steam_client_starts_through_its_shim() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    let st = steps(s);
    let shim = client_shim(s, &f.rt.spec.artifact, &st.shims)
        .await
        .unwrap();
    assert!(
        shim.bundle
            .as_str()
            .ends_with(&format!("/steam-client-{}.app", f.rt.spec.artifact.sha8())),
        "{}",
        shim.bundle
    );
    assert!(
        shim.bundle_id.ends_with(".steam-client"),
        "{}",
        shim.bundle_id
    );
    let plist = std::fs::read_to_string(shim.bundle.as_path().join("Contents/Info.plist")).unwrap();
    assert!(plist.contains("Steam (Windows)"), "{plist}");
    assert!(!plist.contains("LSApplicationCategoryType"), "{plist}");
    assert!(!plist.contains("LSSupportsGameMode"), "{plist}");

    let rec = Arc::new(Recorder::default());
    let procs = ClientShimProcs {
        inner: rec.clone(),
        shim: Some(shim.clone()),
    };
    let io = SessionIo {
        dir: fixtures::path(f.dir.path()),
        events: s.bus.clone(),
        cancel: CancellationToken::new(),
    };
    let client = spec(wtm_model::STEAM_EXE_DOS, ProcClass::Steam);
    assert!(is_client_start(&client));
    let helper = spec(
        "C:\\Tools\\Launcher.exe\\bin\\cef\\cef.win64\\steamwebhelper.exe",
        ProcClass::Steam,
    );
    let game = spec(
        "S:\\SteamLibrary\\steamapps\\common\\X\\Game.exe",
        ProcClass::Game,
    );
    for sp in [client, helper, game] {
        let _ = procs.spawn(sp, &io).await;
    }
    let spawned = rec.spawned.lock().unwrap().clone();
    assert_eq!(
        spawned[0].launch_model,
        wtm_model::LaunchModel::DirectShim {
            bundle: shim.bundle.clone()
        }
    );
    assert_eq!(spawned[1].launch_model, wtm_model::LaunchModel::Plain);
    assert_eq!(spawned[2].launch_model, wtm_model::LaunchModel::Plain);
}

/// Without an injected host the gate takes the product's lazy host: with no `SteamSetup.exe` to
/// provision from, the launch ends `steam_not_ready` with the reason, and no Wine runs (the
/// client is never started, nothing is provisioned).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_steam_gate_through_the_steam_client_service() {
    let f = fx_with(
        FakeSteamClientHost::new(SteamClientState::Ready, true),
        false,
    )
    .await;
    let s = &f.s;
    assert!(s.seams.steam_client.is_none());
    let game = steamworks_title(&s.root.data);
    let id = compose(&steps(s), &play(&game)).await.unwrap();
    let r = wait(s, id.clone()).await;
    assert_eq!(r.outcome, Outcome::SteamNotReady);
    let rec = journal(s).get(&id).unwrap().unwrap();
    let log = std::fs::read_to_string(rec.log.as_path()).unwrap();
    assert!(
        log.contains("provision") || log.contains("is not installed"),
        "the service's reason: {log}"
    );
    assert!(
        !s.root
            .data
            .join("prefixes")
            .join(rec.prefix.as_str())
            .exists()
    );
    assert_eq!(f.sup.live_processes(&rec.prefix), 0);
}

/// `SteamSetup.exe` in the store (hashed only when it runs).
fn install_setup(s: &Services) {
    let c = wtm_catalog::compiled().unwrap().catalog();
    let setup = &c.steam.components.setup;
    let entry = c
        .components
        .components
        .iter()
        .find(|a| &a.id == setup)
        .unwrap();
    let dir = s.root.data.join("artifacts/components").join(format!(
        "{}-{}",
        setup.name(),
        entry.archive.sha256.sha8()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = entry
        .entry
        .as_ref()
        .map_or("SteamSetup.exe", |e| e.as_str());
    std::fs::write(dir.join(file), b"not the installer").unwrap();
}

/// A client as `steam client provision` leaves it, on fake Wine: the runtime with its receipt
/// (the client's fast-verify), `SteamSetup.exe` in the store (hashed only when it runs), the
/// Steam prefix and the bootstrap's marks. Fake Wine's `steam.exe` exits at once and never signs
/// in, so the run keeps waiting on the `-p30` server it started. The services it returns keep the
/// tree as it is (`Fx`'s provider links fake Wine into it again at each lookup, and the
/// fast-verify wants its critical binaries inside the tree).
async fn provisioned_client(f: &Fx) -> (Services, wtm_steam::client::prefix::ClientPrefix) {
    use wtm_steam::client::cfg::{ClientRecord, write_steam_cfg};
    use wtm_steam::health::SteamFiles;
    let rt = &f.rt;
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let keeps_the_tree = wtm_testkit::fakes::FakeRuntimeProvider::with_catalog(
        catalog,
        &f.s.root.data,
        wtm_model::MacVersion::new(26, 6, 0),
    );
    let s = Services {
        bus: f.s.bus.clone(),
        jobs: f.s.jobs.clone(),
        root: f.s.root.clone(),
        seams: Seams {
            runtime_providers: vec![Arc::new(keeps_the_tree)],
            ..f.s.seams.clone()
        },
    };
    let root = rt.root.as_path();
    for bin in [&rt.loader, &rt.wineserver] {
        let target = std::fs::read_link(bin.as_path()).unwrap();
        std::fs::remove_file(bin.as_path()).unwrap();
        std::fs::copy(target, bin.as_path()).unwrap();
    }
    let manifest = wtm_store::TreeManifest::hash_tree(root, &|| false).unwrap();
    manifest.write(root).unwrap();
    wtm_store::Receipt {
        schema: wtm_store::Receipt::SCHEMA,
        artifact: rt.spec.artifact.clone(),
        kind: wtm_model::ArtifactKind::Runtime,
        installed_at: 1_793_600_000,
        catalog_rev: None,
        source: wtm_store::ReceiptSource::ImportLocal,
        archive_size: 1,
        unix_arch: None,
        tree: manifest.summary(),
        provenance: rt.spec.provenance.clone(),
        transform: None,
    }
    .write(root)
    .unwrap();
    install_setup(&s);
    let src = crate::services::prefix::steam_prefix_source(&s, &rt.spec.artifact.id, false)
        .await
        .unwrap();
    let cp = src.create(&wtm_model::JobCx::detached()).await.unwrap();
    let files = SteamFiles::new(cp.prefix.pfx.as_path());
    std::fs::create_dir_all(files.installed_marker().parent().unwrap()).unwrap();
    std::fs::write(files.installed_marker(), b"").unwrap();
    std::fs::write(files.dir().join("steam.exe"), b"MZ").unwrap();
    write_steam_cfg(&files.steam_cfg()).unwrap();
    ClientRecord {
        schema: ClientRecord::SCHEMA,
        provisioned: true,
        ..ClientRecord::default()
    }
    .write(cp.prefix.dir.as_path())
    .unwrap();
    (s, cp)
}

/// A gate that gives up stops the client its start ran (hard rule 6), through the product's own
/// `steam client` service: the launch ends `steam_not_ready`, and neither the client nor its
/// `-p30` server is left for a CLI that exits next.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_gate_timeout_stops_the_client_it_started() {
    let f = fx_with(
        FakeSteamClientHost::new(SteamClientState::Ready, true),
        false,
    )
    .await;
    let (s, cp) = provisioned_client(&f).await;
    let s = &s;
    let prefix = cp.prefix.meta.id.clone();
    let game = steamworks_title(&s.root.data);
    let st = ProductSteps {
        gate: GatePolicy {
            timeout: Duration::from_secs(2),
            cancel_grace: Duration::from_secs(20),
        },
        ..steps(s)
    };
    let id = compose(&st, &play(&game)).await.unwrap();
    let r = wait(s, id.clone()).await;
    assert_eq!(r.outcome, Outcome::SteamNotReady);
    let rec = journal(s).get(&id).unwrap().unwrap();
    let log = std::fs::read_to_string(rec.log.as_path()).unwrap();
    assert!(log.contains("not signed in within 2 s"), "{log}");
    // The start did run the client.
    let logs = std::fs::read_dir(s.root.logs.join("steam-client").join(prefix.as_str()))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(logs.iter().any(|n| n.ends_with("-start.log")), "{logs:?}");
    assert_eq!(f.sup.server(&prefix), None, "the client's server is gone");
    assert_eq!(f.sup.live_processes(&prefix), 0);
}

/// A cancelled job's Wine goes with it: the job waits for its body, and the body stops the client
/// it ran (hard rule 6). The next provision would otherwise fail `busy`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_cancelled_client_job_leaves_no_wine() {
    use wtm_steam::client::StartRequest;

    let f = fx_with(
        FakeSteamClientHost::new(SteamClientState::Ready, true),
        false,
    )
    .await;
    let (s, cp) = provisioned_client(&f).await;
    let prefix = cp.prefix.meta.id.clone();
    let client = crate::services::steam::manage::test_client(&s).await;
    let job = s.jobs.start(
        &wtm_model::JobKind::SteamProvisionClient,
        "t",
        move |cx: JobCx| {
            let client = client.clone();
            async move {
                client.start(&StartRequest::default(), &cx).await?;
                Ok(crate::api::JobResult::None)
            }
        },
    );
    let t0 = std::time::Instant::now();
    while f.sup.server(&prefix).is_none() {
        assert!(t0.elapsed() < Duration::from_secs(20), "the client ran");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    s.jobs.cancel(job).unwrap();
    assert!(s.jobs.wait(job).await.unwrap_err().is_cancellation());
    assert_eq!(f.sup.server(&prefix), None, "the client's server is gone");
    assert_eq!(f.sup.live_processes(&prefix), 0);
}

/// A host that takes `took` to get ready while it is in `state`.
struct SlowHost {
    state: Mutex<SteamClientState>,
    took: Duration,
}

#[wtm_model::async_trait]
impl wtm_model::SteamClientHost for SlowHost {
    async fn state(&self) -> SteamClientState {
        *self.state.lock().unwrap()
    }

    async fn ensure_ready(&self, _show_login: bool, cx: &JobCx) -> Result<(), CoreError> {
        tokio::select! {
            () = cx.cancel.cancelled() => return Err(CoreError::cancelled()),
            () = tokio::time::sleep(self.took) => {}
        }
        *self.state.lock().unwrap() = SteamClientState::Ready;
        Ok(())
    }
}

/// The first launch of a Steamworks title provisions the client (§12.2 step 9), which takes
/// minutes. The gate's 60 s is for a client that exists: under it the job was cancelled partway
/// through every launch and the client never came up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_the_gates_timeout_leaves_room_to_provision_an_absent_client() {
    let mut f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let game = steamworks_title(&f.s.root.data);
    let req = play(&game);
    let policy = GatePolicy {
        timeout: Duration::from_millis(100),
        cancel_grace: Duration::from_millis(100),
    };
    let seam = |state| {
        Arc::new(SlowHost {
            state: Mutex::new(state),
            took: Duration::from_millis(600),
        })
    };
    f.s.seams =
        f.s.seams
            .clone()
            .with_steam_client(seam(SteamClientState::Absent));
    let s = &f.s;
    let st = steps(s);
    let shim = st.ensure_shim(&req).await.unwrap();
    let c = st.plan(&req, &shim).await.unwrap();
    assert_eq!(
        gate(s, &req, &c.plan, &policy, None).await.unwrap(),
        None,
        "provisioning is not bound by the 100 ms"
    );
    // A client that exists keeps the plain bound.
    let mut f2 = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    f2.s.seams =
        f2.s.seams
            .clone()
            .with_steam_client(seam(SteamClientState::Stopped));
    let s = &f2.s;
    let game = steamworks_title(&s.root.data);
    let req = play(&game);
    let st = steps(s);
    let shim = st.ensure_shim(&req).await.unwrap();
    let c = st.plan(&req, &shim).await.unwrap();
    let id = gate(s, &req, &c.plan, &policy, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(wait(s, id).await.outcome, Outcome::SteamNotReady);
}

/// The dependencies stage comes before the gate (contract-changes "WP-3.1" item 5): the stage
/// snapshots the prefix, a served prefix refuses that, and the gate leaves the client running.
/// So it has run even when the gate then stops the launch.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_the_dependencies_stage_runs_before_the_gate() {
    use wtm_model::DownloaderKind;
    use wtm_steam::installs::{DepsState, InstallRecord};
    let f =
        fx(FakeSteamClientHost::new(SteamClientState::Stopped, false).user_never_logs_in()).await;
    let s = &f.s;
    let game = steamworks_title(&s.root.data);
    let appid = game.steam_appid().unwrap();
    let mut record =
        InstallRecord::new(appid, DownloaderKind::Steamroom, "english", None, "Game", 0);
    record.deps = DepsState {
        pending: Some("the client was starting".into()),
        ..DepsState::default()
    };
    record.write(&s.root.data).unwrap();
    let id = compose(&steps(s), &play(&game)).await.unwrap();
    assert_eq!(wait(s, id).await.outcome, Outcome::SteamNotReady);
    let deps = InstallRecord::read(&s.root.data, appid)
        .unwrap()
        .unwrap()
        .deps;
    assert_eq!(deps.pending, None, "the title ships no redistributable");
}

/// A page view's warm leaves a server up for 30 s, and a Play in that time must still get its
/// dependencies stage: the server goes, the snapshot is taken and the stage runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_warm_server_does_not_keep_the_dependencies_stage_out() {
    use crate::services::steam::manage::ensure_dependencies;

    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    let (appid, game) = (967_460, GameId::steam(967_460));
    steam_install(
        &s.root.data,
        appid,
        "Red Eclipse 2",
        &[
            ("redeclipse.exe", pe(&["opengl32.dll"])),
            ("_CommonRedist/vcredist/2022/VC_redist.x64.exe", vec![1, 2]),
        ],
    );
    validated(s, &game).await;
    let st = steps(s);
    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::Prefix);
    let prefix = st.plan(&play(&game), &None).await.unwrap().plan.prefix;
    let warm_server = f.sup.server(&prefix).expect("the warm's server").pid;

    let cx = JobCx::detached();
    let d = ensure_dependencies(s, appid, &prefix, &cx).await;
    assert_eq!(d.pending, None, "the stage ran: {d:?}");
    assert_eq!(d.prefix.as_deref(), Some(prefix.as_str()));
    // Fake Wine keeps no lock for the snapshot's check to see (`steam_deps_` has the real one).
    assert_ne!(
        f.sup.server(&prefix).map(|p| p.pid),
        Some(warm_server),
        "the warm's server went first"
    );
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// Files must not change under a running game, and a launch is the other half of that: it is
/// refused while a job writes the title, and writes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_launch_waits_for_the_job_writing_its_files() {
    let f = fx(FakeSteamClientHost::new(SteamClientState::Ready, true)).await;
    let s = &f.s;
    let (appid, game) = (967_460, GameId::steam(967_460));
    steam_install(
        &s.root.data,
        appid,
        "Red Eclipse 2",
        &[("redeclipse.exe", pe(&["opengl32.dll"]))],
    );
    let writer = wtm_steam::download::AppLock::try_acquire(&s.root.data, appid).unwrap();
    let e = compose(&steps(s), &play(&game)).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Busy, "{e:?}");
    assert!(journal(s).list().unwrap().is_empty(), "no session");
    drop(writer);
    let id = compose(&steps(s), &play(&game)).await.unwrap();
    assert!(
        wtm_steam::download::AppLock::try_acquire(&s.root.data, appid).is_ok(),
        "the launch lets go once its session is journaled"
    );
    let _ = wait(s, id).await;
}

/// A speculative warm never provisions (§11.5 item 4): `SteamSetup.exe` is there, so the lazy
/// host would start the job; a page view must not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_warm_never_provisions_an_absent_client() {
    let f = fx_with(
        FakeSteamClientHost::new(SteamClientState::Ready, true),
        false,
    )
    .await;
    let s = &f.s;
    install_setup(s);
    let game = steamworks_title(&s.root.data);
    let e = warm(&steps(s), game).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction, "{e:?}");
    assert!(
        !s.jobs
            .snapshot()
            .iter()
            .any(|j| j.kind == JobKindTag::SteamProvisionClient),
        "{:?}",
        s.jobs.snapshot()
    );
    assert!(
        !crate::services::steam::manage::steam_prefix_on_disk(&s.root.data),
        "no Steam prefix was made"
    );
}
