//! T1 (ARCHITECTURE §19): the supervisor over `fake-wine` with real processes and real clocks:
//! deadlines, the stop ladder, classification, hand-off, server death, log caps, HUD, the dev
//! Wine lock (R27), re-adoption after `kill -9` of the host, and the sweep.

mod common;

use common::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};
use wtm_model::*;
use wtm_supervisor::Readopted;
use wtm_supervisor::journal::{FileJournal, HostClaims, Owner, SessionJournal, SessionRecord};
use wtm_supervisor::os::{
    AppIdentity, ChildProcess, GameModeStatus, Os, ProcInfo, Sig, SpawnRequest, SystemOs,
    WindowInfo,
};
use wtm_testkit::fakes::RecordingSink;
use wtm_testkit::script::Script;

const WAIT: Duration = Duration::from_secs(60);

async fn run(
    w: &World,
    script: Script,
    d: Deadlines,
) -> (SessionId, StartedProcess, Arc<RecordingSink>) {
    let sink = RecordingSink::new();
    let plan = w.plan(script.program(), d);
    let p = w
        .sup
        .start(&plan, &w.io_with(sink.clone()))
        .await
        .unwrap_or_else(|e| panic!("start: {e:?}"));
    let id = w.sup.session_of(p.pid).expect("a session for the leader");
    (id, p, sink)
}

async fn outcome(w: &World, id: &SessionId) -> OutcomeRecord {
    tokio::time::timeout(WAIT, w.sup.wait(id))
        .await
        .expect("the session ended in time")
        .expect("wait")
}

fn states(sink: &RecordingSink) -> Vec<&'static str> {
    sink.events()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Session(SessionEvent::State { state, .. }) => Some(state.key()),
            _ => None,
        })
        .collect()
}

fn session_dir(w: &World, id: &SessionId) -> std::path::PathBuf {
    w.sup
        .journal()
        .get(id)
        .unwrap()
        .expect("journaled")
        .dir
        .as_path()
        .to_path_buf()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_crash_is_classified_within_4s_with_the_windows_code() {
    let w = World::new().await;
    let (id, p, sink) = run(
        &w,
        Script::new()
            .print("crashtest: dereferencing NULL (read)")
            .crash(),
        quick_deadlines(),
    )
    .await;
    let o = outcome(&w, &id).await;
    assert_eq!(
        o.outcome,
        Outcome::Crash {
            code: -1_073_741_819,
            signature: Some(SignatureId::new("page-fault").unwrap()),
        },
        "the exception record's NTSTATUS, not the loader's 5"
    );
    assert!(
        o.elapsed_ms.0 <= 4000,
        "T8: classified in {} ms",
        o.elapsed_ms.0
    );
    assert!(o.spawn_ms.0 <= o.elapsed_ms.0);
    assert_eq!(o.leaks, 0);
    assert_eq!(o.focus, FocusState::Cli);
    assert_eq!(o.game_mode, GameModeState::NotEligible);
    let dir = session_dir(&w, &id);
    let on_disk: OutcomeRecord =
        serde_json::from_slice(&std::fs::read(dir.join("outcome.json")).unwrap()).unwrap();
    assert_eq!(on_disk, o);
    let json = std::fs::read_to_string(dir.join("outcome.json")).unwrap();
    assert!(json.contains("\"outcome\": \"crash\""), "{json}");
    assert!(dir.join("plan.json").is_file() && dir.join("env.redacted").is_file());
    let env = std::fs::read_to_string(dir.join("env.redacted")).unwrap();
    assert!(
        env.contains("WINEMSYNC=1") && env.contains("winedbg.exe"),
        "{env}"
    );
    let rec = w.sup.journal().get(&id).unwrap().unwrap();
    assert!(!rec.is_live());
    assert_eq!(rec.leader.unwrap().pid, p.pid);
    assert_eq!(rec.outcome.as_ref(), Some(&o));
    assert_eq!(
        states(&sink),
        ["starting", "waiting_window", "exited"],
        "{:?}",
        sink.events()
    );
    eventually(
        "the dev Wine lock to be released",
        Duration::from_secs(10),
        || !w.lock_held(),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_no_window_by_first_window_runs_the_ladder() {
    let w = World::new().await;
    let d = Deadlines {
        first_window: Millis(1200),
        ..quick_deadlines()
    };
    let start = Instant::now();
    let (id, p, sink) = run(&w, Script::hangs(), d).await;
    let o = outcome(&w, &id).await;
    assert_eq!(o.outcome, Outcome::NoWindow);
    assert!(o.elapsed_ms.0 >= 1200, "{}", o.elapsed_ms.0);
    assert!(start.elapsed() < Duration::from_secs(20));
    assert!(!live(p.pid), "the stop ladder ended it");
    assert_eq!(
        states(&sink),
        ["starting", "waiting_window", "stopping", "exited"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_window_then_a_clean_exit() {
    let w = World::new().await;
    let (id, _, sink) = run(
        &w,
        Script::new().window().sleep_ms(1200).exit(0),
        quick_deadlines(),
    )
    .await;
    let o = outcome(&w, &id).await;
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 });
    assert_eq!(
        states(&sink),
        ["starting", "waiting_window", "running", "exited"]
    );
    let rec = w.sup.journal().get(&id).unwrap().unwrap();
    assert!(rec.first_window_at_us.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_plain_exit_code_comes_from_the_loader() {
    let w = World::new().await;
    let (id, _, _) = run(&w, Script::exits_with(7), quick_deadlines()).await;
    assert_eq!(
        outcome(&w, &id).await.outcome,
        Outcome::Crash {
            code: 7,
            signature: None
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_winedbg_style_hang_is_hung_and_stopped() {
    let w = World::new().await;
    let (id, p, _) = run(&w, Script::new().window().winedbg_hang(), quick_deadlines()).await;
    let o = outcome(&w, &id).await;
    assert_eq!(o.outcome, Outcome::Hung);
    assert!(!live(p.pid));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_user_stop_walks_the_ladder_from_graceful() {
    let w = World::new().await;
    let (id, p, _) = run(&w, Script::new().window().hang(), quick_deadlines()).await;
    eventually("the window", Duration::from_secs(10), || {
        w.sup
            .journal()
            .get(&id)
            .ok()
            .flatten()
            .is_some_and(|r| r.first_window_at_us.is_some())
    })
    .await;
    let start = Instant::now();
    w.sup.stop_session(&id, StopMode::Graceful).await.unwrap();
    // fake-wine's `taskkill /im` sends SIGTERM: the graceful rung is enough.
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
    assert!(!live(p.pid));
    assert_eq!(outcome(&w, &id).await.outcome, Outcome::StoppedByUser);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_stop_request_from_another_process_is_honoured() {
    let w = World::new().await;
    let (id, p, _) = run(&w, Script::new().window().hang(), quick_deadlines()).await;
    wtm_supervisor::journal::request_stop(&session_dir(&w, &id), StopMode::Kill).unwrap();
    assert_eq!(outcome(&w, &id).await.outcome, Outcome::StoppedByUser);
    assert!(!live(p.pid));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_launcher_handoff_is_followed_until_the_game_ends() {
    let w = World::new().await;
    // The launcher starts the "game" (a child in drive_c/windows) and exits at once.
    let game = Script::new().sleep_ms(3500).exit(0);
    let (id, p, _) = run(&w, Script::new().child(game).exit(0), quick_deadlines()).await;
    let start = Instant::now();
    let o = outcome(&w, &id).await;
    assert_eq!(o.outcome, Outcome::LauncherHandoff);
    assert!(!live(p.pid));
    assert!(
        start.elapsed() >= Duration::from_millis(2500),
        "the session followed the child ({:?})",
        start.elapsed()
    );
    assert!(pids_with(w.prefix.pfx.as_path(), "fakechild.exe").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_server_death_kills_the_orphans_at_once() {
    let w = World::new().await;
    let state = w.prefix.pfx.as_path().join(".fake-wine");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("server-script"), "die-after-ms 1500\n").unwrap();
    let (id, leader, _) = run(&w, Script::new().window().hang(), quick_deadlines()).await;
    // A second client outside the session (as a Steam client would be).
    let other = w
        .sup
        .spawn(
            ProcessSpec {
                prefix: w.id(),
                program: Script::hangs().program(),
                extra_env: EnvSet::new(),
                launch_model: LaunchModel::Plain,
                class: ProcClass::Steam,
                qos: Qos::UserInteractive,
                log: wtm_testkit::fixtures::path(w.root().join("logs/other.log")),
                ready: ReadyProbe::None,
                ready_deadline: Millis::from_secs(10),
            },
            &w.io(),
        )
        .await
        .unwrap();
    let o = outcome(&w, &id).await;
    match &o.outcome {
        Outcome::Crash { signature, .. } => {
            assert_eq!(
                signature.as_ref().map(|s| s.as_str()),
                Some("wineserver-died")
            );
        }
        other => panic!("expected a wineserver-died crash, got {other:?}"),
    }
    assert!(!live(leader.pid));
    eventually(
        "the orphaned Steam-class client to be killed",
        Duration::from_secs(5),
        || !live(other.pid),
    )
    .await;
}

/// A process outside any session (as the Steam client host starts it) has no journal row: its
/// host publishes a claim with it, its group and the wineserver before `doctor` could look, and
/// removes the claim once the prefix is idle (review of int/m1: `doctor --kill-leaks` killed such
/// processes).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_process_outside_any_session_is_host_claimed_while_it_runs() {
    let w = World::new().await;
    let claims = HostClaims::at_data_root(&w.root().join("data"));
    assert!(claims.list().unwrap().is_empty());
    let p = w
        .sup
        .spawn(
            ProcessSpec {
                prefix: w.id(),
                program: Script::hangs().program(),
                extra_env: EnvSet::new(),
                launch_model: LaunchModel::Plain,
                class: ProcClass::Game,
                qos: Qos::UserInteractive,
                log: wtm_testkit::fixtures::path(w.root().join("logs/other.log")),
                ready: ReadyProbe::None,
                ready_deadline: Millis::from_secs(10),
            },
            &w.io(),
        )
        .await
        .unwrap();
    let c = claims.list().unwrap();
    assert_eq!(c.len(), 1, "{c:?}");
    assert_eq!(c[0].prefix, w.id());
    assert_eq!(c[0].owner.pid, i32::try_from(std::process::id()).unwrap());
    assert_eq!(
        c[0].procs,
        [ProcRef {
            pid: p.pid,
            start_time: p.start_time
        }]
    );
    assert_eq!(c[0].pgids, [p.pgid]);
    assert_eq!(c[0].wineserver, Some(p.wineserver));
    assert_eq!(c[0].pfx, w.prefix.pfx.as_path());
    assert!(c[0].server_dir.is_some(), "{c:?}");
    assert!(c[0].is_live(&|pid, _| live(pid)));
    // Once the process and the server are gone, so is the claim.
    SystemOs.signal(p.pid, Sig::Kill);
    eventually("the process to be reaped", Duration::from_secs(10), || {
        w.sup.live_processes(&w.id()) == 0
    })
    .await;
    w.sup.drain().await.unwrap();
    eventually("the claim to go", Duration::from_secs(10), || {
        claims.list().unwrap().is_empty()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_wine_log_is_capped_and_the_writer_carries_on() {
    let mut t = fast_timings();
    t.log_cap_poll = Duration::from_millis(100);
    let w = World::with(t, |mut c| {
        c.session_log_cap = 8 * 1024;
        c
    })
    .await;
    let (id, _, _) = run(
        &w,
        Script::new()
            .print("FIRST-LINE")
            .hud(20_000)
            .sleep_ms(1500)
            .print("AFTER-CUT")
            .exit(0),
        quick_deadlines(),
    )
    .await;
    assert_eq!(
        outcome(&w, &id).await.outcome,
        Outcome::CleanExit { code: 0 }
    );
    let dir = session_dir(&w, &id);
    let log = std::fs::read_to_string(dir.join("wine.log")).unwrap();
    assert!(
        log.len() <= 8 * 1024 + 512,
        "wine.log is {} bytes",
        log.len()
    );
    assert!(log.contains("FIRST-LINE"), "the head is kept");
    assert!(
        log.contains("--- wintomac: log capped at 8192 bytes"),
        "{log}"
    );
    assert!(
        log.contains("AFTER-CUT"),
        "the child kept writing after the cut"
    );
    // The HUD lines were parsed before the cut: hud.csv has every frame.
    let csv = std::fs::read_to_string(dir.join("hud.csv")).unwrap();
    assert!(csv.starts_with("frame,interval_ms,gpu_ms"));
    assert!(csv.lines().count() > 1000, "{} rows", csv.lines().count());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_max_gui_sessions_is_one() {
    let w = World::new().await;
    let (id, _, _) = run(&w, Script::new().window().hang(), quick_deadlines()).await;
    let plan = w.plan(Script::hangs().program(), quick_deadlines());
    let e = w.sup.start(&plan, &w.io()).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    assert!(
        e.message.starts_with("Stop fake and start fake?"),
        "{}",
        e.message
    );
    w.sup.stop_session(&id, StopMode::Kill).await.unwrap();
    assert_eq!(outcome(&w, &id).await.outcome, Outcome::StoppedByUser);
    // Once it ended, a new one starts.
    let p = w.sup.start(&plan, &w.io()).await.unwrap();
    assert!(live(p.pid));
    w.sup.shutdown().await.unwrap();
}

/// The limit follows what the composer passes at each Play (Settings allow 2, §7.5).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_max_gui_sessions_follows_the_limit_it_is_given() {
    let w = World::new().await;
    let (a, _, _) = run(&w, Script::new().window().hang(), quick_deadlines()).await;
    let plan = w.plan(Script::hangs().program(), quick_deadlines());
    assert!(w.sup.start(&plan, &w.io()).await.is_err());
    w.sup.set_max_gui_sessions(2);
    let (b, _, _) = run(&w, Script::new().window().hang(), quick_deadlines()).await;
    let e = w.sup.start(&plan, &w.io()).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    assert!(
        e.detail
            .unwrap_or_default()
            .contains("max_gui_sessions = 2"),
        "the refusal names the limit in force"
    );
    w.sup.stop_session(&a, StopMode::Kill).await.unwrap();
    assert_eq!(outcome(&w, &a).await.outcome, Outcome::StoppedByUser);
    w.sup.stop_session(&b, StopMode::Kill).await.unwrap();
    w.sup.shutdown().await.unwrap();
}

/// The GUI slot is checked and taken under one lock: of several starts racing on a
/// multi-threaded runtime, exactly one gets it, and a refused one leaves no journal row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_concurrent_starts_get_one_gui_slot() {
    let w = World::new().await;
    let plan = w.plan(Script::new().window().hang().program(), quick_deadlines());
    let starts: Vec<_> = (0..4)
        .map(|_| {
            let (sup, plan, io) = (w.sup.clone(), plan.clone(), w.io());
            tokio::spawn(async move { sup.start(&plan, &io).await })
        })
        .collect();
    let mut ok = Vec::new();
    for s in starts {
        match s.await.unwrap() {
            Ok(p) => ok.push(p),
            Err(e) => assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}"),
        }
    }
    assert_eq!(ok.len(), 1, "{ok:?}");
    assert_eq!(w.sup.journal().list().unwrap().len(), 1);
    w.sup.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_the_lock_lives_with_the_wine_tree_and_goes_after_a_clean_sweep() {
    let w = World::new().await;
    assert!(!w.lock_held());
    let (id, _, _) = run(&w, Script::new().window().hang(), quick_deadlines()).await;
    assert!(w.lock_held(), "taken before the first wineserver");
    let owner = std::fs::read_to_string(w.root().join("wine.lock.owner")).unwrap();
    assert!(
        owner.starts_with(&format!("{} ", std::process::id())),
        "{owner}"
    );
    w.sup.stop_session(&id, StopMode::Kill).await.unwrap();
    outcome(&w, &id).await;
    eventually(
        "the lock to go after the drain",
        Duration::from_secs(10),
        || !w.lock_held(),
    )
    .await;
    assert!(w.sup.server_of(&w.id()).is_none());
}

/// [`FakeWindowsOs`] whose process listing takes 1 s once `leader` (0: none yet) has exited: the
/// sweeps at a session's end (its drain, then the dev Wine lock's release) slow enough for a stop
/// to land between the supervisor dropping the session and journaling `Exited`.
struct SlowListingAfterExit {
    leader: AtomicI32,
}

impl Os for SlowListingAfterExit {
    fn spawn(&self, req: &SpawnRequest<'_>) -> std::io::Result<Box<dyn ChildProcess>> {
        FakeWindowsOs.spawn(req)
    }
    fn processes(&self) -> std::io::Result<Vec<ProcInfo>> {
        let leader = self.leader.load(Ordering::SeqCst);
        if leader > 0 && !live(leader) {
            std::thread::sleep(Duration::from_secs(1));
        }
        FakeWindowsOs.processes()
    }
    fn process(&self, pid: i32) -> std::io::Result<Option<ProcInfo>> {
        FakeWindowsOs.process(pid)
    }
    fn cwds(&self) -> std::io::Result<Vec<(i32, std::path::PathBuf)>> {
        FakeWindowsOs.cwds()
    }
    fn mappings(&self) -> std::io::Result<Vec<(i32, std::path::PathBuf)>> {
        FakeWindowsOs.mappings()
    }
    fn mappings_of(&self, pids: &[i32]) -> std::io::Result<Vec<(i32, std::path::PathBuf)>> {
        FakeWindowsOs.mappings_of(pids)
    }
    fn signal(&self, pid: i32, sig: Sig) -> bool {
        FakeWindowsOs.signal(pid, sig)
    }
    fn signal_group(&self, pgid: i32, sig: Sig) -> bool {
        FakeWindowsOs.signal_group(pgid, sig)
    }
    fn alive(&self, pid: i32) -> bool {
        FakeWindowsOs.alive(pid)
    }
    fn windows(&self) -> std::io::Result<Vec<WindowInfo>> {
        FakeWindowsOs.windows()
    }
    fn screen_locked(&self) -> Option<bool> {
        FakeWindowsOs.screen_locked()
    }
    fn frontmost_pid(&self) -> Option<i32> {
        FakeWindowsOs.frontmost_pid()
    }
    fn app_identity(&self, pid: i32) -> Option<AppIdentity> {
        FakeWindowsOs.app_identity(pid)
    }
    fn game_mode_status(&self) -> Option<GameModeStatus> {
        FakeWindowsOs.game_mode_status()
    }
    fn server_lock_owner(&self, lock_file: &std::path::Path) -> Option<i32> {
        FakeWindowsOs.server_lock_owner(lock_file)
    }
}

/// fix/m4-supervisor-drop-journal-window: a session's end drops it from the supervisor's live
/// sessions, gives the dev Wine lock back (a sweep of each touched prefix, up to 2 s) and only
/// then journals `Exited`. A `PrefixProcesses::stop` of it in between (any caller's, not only the
/// core's ladder, which waits the window out) found a live row of this very supervisor that
/// nobody watched and that cannot be re-adopted, and answered `Busy` ("runs with no process
/// watching it"). Its processes are gone: the stop succeeds, the journal still ends `Exited`, and
/// the lock still goes before the outcome.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_stop_between_a_session_s_drop_and_its_exited_write_succeeds() {
    let os = Arc::new(SlowListingAfterExit {
        leader: AtomicI32::new(0),
    });
    let dir = tempfile::tempdir().unwrap();
    let w = World::with_os_in(dir, fast_timings(), |c| c, os.clone()).await;
    let (id, p, _) = run(
        &w,
        Script::new().window().sleep_ms(2000).exit(0),
        quick_deadlines(),
    )
    .await;
    os.leader.store(p.pid, Ordering::SeqCst);
    let row_live = || {
        w.sup
            .journal()
            .get(&id)
            .unwrap()
            .expect("journaled")
            .is_live()
    };
    eventually("the session's drop", WAIT, || {
        !w.sup.sessions().iter().any(|s| s.id == id)
    })
    .await;
    assert!(
        row_live(),
        "the stop below lands after the drop and before the Exited write"
    );
    let stopped = PrefixProcesses::stop(
        &w.sup,
        &w.id(),
        StopTarget::Session {
            session: id.clone(),
        },
        StopMode::Graceful,
    )
    .await;
    assert!(row_live(), "and is answered before it");
    assert!(
        stopped.is_ok(),
        "a session whose processes are gone stops at once: {stopped:?}"
    );
    let o = outcome(&w, &id).await;
    assert!(!w.lock_held(), "the dev Wine lock goes before the outcome");
    assert_eq!(
        o.outcome,
        Outcome::CleanExit { code: 0 },
        "it ended by itself"
    );
    let rec = w.sup.journal().get(&id).unwrap().unwrap();
    assert_eq!(
        rec.state,
        SessionState::Exited {
            outcome: o.outcome.clone()
        }
    );
    assert_eq!(rec.outcome.as_ref(), Some(&o));
    assert!(!live(p.pid));
}

/// A process outside any session in `w`'s prefix (the Steam client's shape: `SteamClient` spawns
/// `steam.exe` this way, class `Steam`, with no journal row).
async fn spawn_unsessioned(w: &World, class: ProcClass) -> StartedProcess {
    w.sup
        .spawn(
            ProcessSpec {
                prefix: w.id(),
                program: Script::hangs().program(),
                extra_env: EnvSet::new(),
                launch_model: LaunchModel::Plain,
                class,
                qos: Qos::UserInitiated,
                log: wtm_testkit::fixtures::path(w.root().join("logs/client.log")),
                ready: ReadyProbe::None,
                ready_deadline: Millis::from_secs(10),
            },
            &w.io(),
        )
        .await
        .unwrap()
}

/// The world's timings with the dev lock's idle grace set to `grace`.
async fn world_with_idle_grace(grace: Duration) -> World {
    World::with(
        wtm_supervisor::Timings {
            lock_idle_grace: grace,
            ..fast_timings()
        },
        |c| c,
    )
    .await
}

/// The lock directory's inode: a lock given back and taken again is a new directory.
fn lock_ino(w: &World) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(w.lock_dir()).unwrap().ino()
}

/// fix/m3-small item 4 (M3 sitting rows 33, 37, 45): the Steam client's idle stop in the app
/// (`PrefixProcesses::stop(All, Kill)`, as `SteamClient::stop_prefix` sends it) ends the last
/// wineserver itself, and the stop's own waits saw the client and the server go before the
/// monitor could. The app kept the dev lock until it quit. Now the monitor gives it back once
/// nothing of ours has run for the idle grace (level, not edge), and not before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_the_lock_goes_after_the_idle_grace_when_a_stop_ended_the_last_wineserver() {
    let grace = Duration::from_secs(4);
    let w = world_with_idle_grace(grace).await;
    let p = spawn_unsessioned(&w, ProcClass::Steam).await;
    assert!(w.lock_held(), "taken before the first wineserver");
    PrefixProcesses::stop(&w.sup, &w.id(), StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let stopped = Instant::now();
    assert!(!live(p.pid));
    assert!(w.sup.server_of(&w.id()).is_none());
    // Well inside the grace, and longer than a release's sweep right after a kill takes.
    tokio::time::sleep(grace * 5 / 8).await;
    assert!(w.lock_held(), "kept inside the grace");
    eventually(
        "the lock to go after the grace",
        Duration::from_secs(15),
        || !w.lock_held(),
    )
    .await;
    // The stop counts as an op in flight, so the grace starts once it has returned (a tick may
    // land between its end and `stopped`, hence the small allowance).
    assert!(
        stopped.elapsed() >= grace.saturating_sub(Duration::from_millis(50)),
        "given back {:?} after the stop, inside the grace",
        stopped.elapsed()
    );
}

/// Review of fix/m3-small item 4: a stop of everything no longer gives the dev lock back by
/// itself. The operation that sent it may start Wine again next (`SteamClient`'s bootstrap and
/// its one restart, `repair`, the dependencies stage after `end_idle_server`, a template build),
/// and a release in that gap let another holder take the lock, leaving the next step waiting up
/// to 30 min, which neither the job's deadline nor its cancellation bounds. The lock stays
/// through the gap and the next start (the very same lock directory). A process about to end gives
/// it back at once with `release_idle` (the core's `stop_idle_steam_client`, the app's quit),
/// but only once nothing of ours runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_stop_keeps_the_lock_for_the_operation_s_next_step() {
    let w = world_with_idle_grace(Duration::from_secs(30)).await;
    let p = spawn_unsessioned(&w, ProcClass::Steam).await;
    assert!(w.lock_held(), "taken before the first wineserver");
    let taken = lock_ino(&w);
    PrefixProcesses::stop(&w.sup, &w.id(), StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    assert!(!live(p.pid));
    assert!(w.sup.server_of(&w.id()).is_none());
    // Several monitor ticks with nothing of ours running, inside the grace.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(w.lock_held(), "kept for the operation's next step");
    // The next step (the client's restart) runs under the same lock, never given back between.
    let p = spawn_unsessioned(&w, ProcClass::Steam).await;
    assert_eq!(lock_ino(&w), taken, "the same lock directory");
    PrefixProcesses::stop(&w.sup, &w.id(), StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    assert!(!live(p.pid));
    assert!(w.lock_held());
    // The process is about to end: the lock goes now, not after the grace.
    PrefixProcesses::release_idle(&w.sup).await;
    assert!(
        !w.lock_held(),
        "given back by the time release_idle returned"
    );
    // Not while something of ours runs.
    let p = spawn_unsessioned(&w, ProcClass::Steam).await;
    PrefixProcesses::release_idle(&w.sup).await;
    assert!(w.lock_held(), "kept while the client runs");
    SystemOs.signal(p.pid, Sig::Kill);
    w.sup.shutdown().await.unwrap();
    assert!(!w.lock_held());
}

/// fix/m3-small item 4: whoever sees the last process or the wineserver end (here a server
/// probe polled faster than the monitor's tick, as a `PrefixProcesses::server` caller polls it:
/// the dependencies stage's `end_idle_server`, every 100 ms), the monitor gives the lock back once
/// nothing of ours has run for the idle grace (level, not edge).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_the_lock_goes_once_idle_whoever_saw_the_server_end() {
    let w = world_with_idle_grace(Duration::from_millis(300)).await;
    let p = spawn_unsessioned(&w, ProcClass::Game).await;
    assert!(w.lock_held());
    SystemOs.signal(p.pid, Sig::Kill);
    // The server lingers (`-p3`), then exits; the probe forgets it as soon as it is gone, before
    // the monitor's next tick in nearly every run.
    let start = Instant::now();
    while w.sup.server(&w.id()).is_some() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the server never ended"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    eventually("the lock to go once idle", Duration::from_secs(10), || {
        !w.lock_held()
    })
    .await;
}

/// The cwd of the live process `pid`, canonicalised.
fn cwd_of(pid: i32) -> Option<std::path::PathBuf> {
    SystemOs
        .cwds()
        .ok()?
        .into_iter()
        .find(|(p, _)| *p == pid)
        .and_then(|(_, c)| std::fs::canonicalize(c).ok())
}

/// fix/m3-small item 5 (M3 sitting row 46a): a tool runs on the prefix's `C:` (`drive_c`), not
/// in the prefix's own Unix path, which a Scoped prefix (no `z:`) maps to no drive: Wine printed
/// "could not open working directory" for `SteamSetup.exe` there. That is the change. The rest is
/// a regression guard of what held before: a spawned process that names no working directory
/// starts on `C:` too, and one that names its own keeps it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_wine_processes_start_on_a_mapped_drive() {
    let w = World::new().await;
    let drive_c = w.prefix.pfx.as_path().join("drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    let drive_c = std::fs::canonicalize(&drive_c).unwrap();
    let h = w.sup.ensure_server(&w.id(), Linger::GAME).await.unwrap();
    // A tool that hangs until its deadline, so its cwd can be read while it runs.
    let marker = format!("cwd-probe-{}", std::process::id());
    let program = Script::new().print(&marker).hang().program();
    let sup = w.sup.clone();
    let tool = tokio::spawn(async move {
        sup.run_tool(
            &h,
            WineTool::Exe {
                program: program.exe,
                args: program.args,
            },
            Duration::from_secs(5),
        )
        .await
    });
    let mut pid = None;
    eventually("the tool to run", Duration::from_secs(20), || {
        pid = SystemOs.processes().ok().and_then(|ps| {
            ps.into_iter()
                .find(|p| !p.zombie && p.args.contains(&marker))
                .map(|p| p.pid)
        });
        pid.is_some()
    })
    .await;
    assert_eq!(cwd_of(pid.unwrap()), Some(drive_c.clone()), "a tool's cwd");
    let out = tool.await.unwrap().unwrap();
    assert!(out.timed_out, "{out:?}");

    // A spawned program without a cwd starts on `C:` too; one with its own keeps it.
    let spec = |program: Program| ProcessSpec {
        prefix: w.id(),
        program,
        extra_env: EnvSet::new(),
        launch_model: LaunchModel::Plain,
        class: ProcClass::Game,
        qos: Qos::UserInteractive,
        log: wtm_testkit::fixtures::path(w.root().join("logs/cwd.log")),
        ready: ReadyProbe::None,
        ready_deadline: Millis::from_secs(10),
    };
    let p = w
        .sup
        .spawn(spec(Script::hangs().program()), &w.io())
        .await
        .unwrap();
    assert_eq!(cwd_of(p.pid), Some(drive_c.clone()), "no cwd of its own");
    let game_dir = w.root().join("games/app");
    std::fs::create_dir_all(&game_dir).unwrap();
    let mut own = Script::hangs().program();
    own.cwd = Some(wtm_testkit::fixtures::path(&game_dir));
    let q = w.sup.spawn(spec(own), &w.io()).await.unwrap();
    assert_eq!(cwd_of(q.pid), std::fs::canonicalize(&game_dir).ok());
    w.sup.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_fresh_lock_holder_refuses_a_busy_machine() {
    // R27: a free lock is not a quiet machine. A process whose image is a `wineserver` under the
    // lock's directory blocks a fresh holder, which gives the lock back and fails Busy.
    let w = World::new().await;
    // A copy (not a link: lsof reports the image path) of fake-wineserver named `wineserver`,
    // serving a stray prefix of its own, as an earlier holder's leftover would.
    let fake_server = w.root().join("stray/bin/wineserver");
    std::fs::create_dir_all(fake_server.parent().unwrap()).unwrap();
    std::fs::copy(&bins().wineserver, &fake_server).unwrap();
    let stray_pfx = w.root().join("stray/pfx");
    std::fs::create_dir_all(&stray_pfx).unwrap();
    let mut stray = std::process::Command::new(&fake_server)
        .args(["-f", "-p"])
        .env("WINEPREFIX", &stray_pfx)
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // The first exec of a fresh copy can take seconds on a loaded Mac (seen: over 5 s).
    eventually("the stray server to run", Duration::from_secs(30), || {
        stray_pfx.join(".fake-wine/server").is_file()
    })
    .await;
    let start = Instant::now();
    let e = w
        .sup
        .ensure_server(&w.id(), Linger::GAME)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Busy, "{e:?}");
    assert!(e.message.contains("still running"), "{}", e.message);
    assert!(
        start.elapsed() >= Duration::from_secs(2),
        "waited the quiet period"
    );
    assert!(!w.lock_held(), "the lock was given back");
    let _ = stray.kill();
    let _ = stray.wait();
    w.sup.ensure_server(&w.id(), Linger::GAME).await.unwrap();
    assert!(w.lock_held());
    w.sup.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_the_drain_sweeps_a_leaked_child() {
    let w = World::new().await;
    let h = w.sup.ensure_server(&w.id(), Linger::GAME).await.unwrap();
    // A tool that leaves a detached Wine child behind: a client of the server, so the drain's
    // `wineserver -k` ends it.
    let out = w
        .sup
        .run_tool(
            &h,
            Script::new().child(Script::hangs()).exit(0).tool(),
            Duration::from_secs(20),
        )
        .await
        .unwrap();
    assert_eq!(out.code, 0);
    let child = pids_with(w.prefix.pfx.as_path(), "fakechild.exe");
    assert_eq!(child.len(), 1, "{child:?}");
    // And a process the server does not know, running in the prefix (an unregistered helper,
    // with Wine's rewritten argv): only the sweep's cwd attribution finds it.
    use std::os::unix::process::CommandExt as _;
    let windows = w.prefix.pfx.as_path().join("drive_c/windows");
    std::fs::create_dir_all(&windows).unwrap();
    let mut stray = std::process::Command::new("/bin/sleep")
        .arg0("C:\\windows\\system32\\helper.exe")
        .arg("60")
        .current_dir(&windows)
        .spawn()
        .unwrap();
    let stray_pid = i32::try_from(stray.id()).unwrap();
    // A user's process with its cwd in the prefix that is not Wine's is neither swept nor
    // counted as a leak.
    let mut bystander = std::process::Command::new("/bin/sleep")
        .arg("60")
        .current_dir(&windows)
        .spawn()
        .unwrap();
    let bystander_pid = i32::try_from(bystander.id()).unwrap();
    let report = w.sup.drain().await.unwrap();
    let pids: Vec<i32> = report.leaked.iter().map(|a| a.pid).collect();
    let bystander_alive = live(bystander_pid);
    let _ = bystander.kill();
    let _ = bystander.wait();
    assert_eq!(pids, [stray_pid], "{report:?}");
    assert!(report.survivors.is_empty());
    assert!(
        bystander_alive,
        "a non-Wine process in the prefix was swept"
    );
    let _ = stray.wait();
    assert!(!live(child[0]) && !live(stray_pid));
    eventually("the lock to go", Duration::from_secs(10), || !w.lock_held()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_hud_lines_become_hud_csv() {
    let w = World::new().await;
    let (id, _, _) = run(&w, Script::new().hud(120).exit(0), quick_deadlines()).await;
    outcome(&w, &id).await;
    let csv = std::fs::read_to_string(session_dir(&w, &id).join("hud.csv")).unwrap();
    let rows: Vec<&str> = csv.lines().collect();
    assert_eq!(rows[0], "frame,interval_ms,gpu_ms,gfx_mem_mb,proc_mem_mb");
    assert!(rows[1].starts_with("50,8.33,0.08"), "{csv}");
    assert!(rows.len() >= 7, "{csv}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_journaled_session_without_a_live_process_is_orphaned() {
    let w = World::new().await;
    let dead = {
        let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let pid = i32::try_from(c.id()).unwrap();
        c.wait().unwrap();
        pid
    };
    let journal = FileJournal::new(w.sup.config().journal.clone());
    let dir = w.root().join("sessions/orphan");
    std::fs::create_dir_all(&dir).unwrap();
    let id = wtm_supervisor::ulid::new_session_id();
    let rec = SessionRecord {
        schema: SessionRecord::SCHEMA,
        id: id.clone(),
        state: SessionState::Running {
            game_mode: GameModeState::NotEligible,
        },
        kind: SessionKind::Game,
        game: None,
        title: "gone".into(),
        exe: "C:\\gone.exe".into(),
        prefix: w.id(),
        renderer: None,
        launch_model: LaunchModel::Plain,
        dir: wtm_testkit::fixtures::path(&dir),
        log: wtm_testkit::fixtures::path(dir.join("wine.log")),
        leader: Some(ProcRef {
            pid: dead,
            start_time: wtm_supervisor::os::now_micros(),
        }),
        pgid: Some(dead),
        wineserver: None,
        owner: Owner {
            pid: dead,
            start_time: 1,
        },
        plan_inputs_hash: Digest([0; 32]),
        started_at_us: wtm_supervisor::os::now_micros() - 5_000_000,
        spawned_at_us: None,
        first_window_at_us: None,
        ended_at_us: None,
        installed_prefix: w.prefix.clone(),
        runtime: w.rt.clone(),
        outcome: None,
    };
    journal.put(&rec).unwrap();
    let sink = RecordingSink::new();
    w.sup.set_events(sink.clone());
    let r = w.sup.readopt().await.unwrap();
    assert_eq!(r, [Readopted::Orphaned(id.clone())]);
    let o: OutcomeRecord =
        serde_json::from_slice(&std::fs::read(dir.join("outcome.json")).unwrap()).unwrap();
    assert_eq!(o.outcome, Outcome::Orphaned);
    assert!(o.elapsed_ms.0 >= 5000);
    assert!(!journal.get(&id).unwrap().unwrap().is_live());
    // A UI that listed the row sees it end (fix/m3-app-quit).
    assert_eq!(
        session_events(&sink, &id),
        ["state:exited", "exited:Orphaned"],
        "{:?}",
        sink.events()
    );
    // Idempotent: nothing left to re-adopt.
    assert!(w.sup.readopt().await.unwrap().is_empty());
}

/// A journal row for the re-adoption cases: a session in this world's prefix whose owner is
/// `owner` and whose leader is `leader`.
fn readopt_row(w: &World, name: &str, owner: Owner, leader: ProcRef) -> SessionRecord {
    let dir = w.root().join("sessions").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    SessionRecord {
        schema: SessionRecord::SCHEMA,
        id: wtm_supervisor::ulid::new_session_id(),
        state: SessionState::Running {
            game_mode: GameModeState::NotEligible,
        },
        kind: SessionKind::Game,
        game: None,
        title: name.into(),
        exe: format!("C:\\{name}.exe"),
        prefix: w.id(),
        renderer: None,
        launch_model: LaunchModel::Plain,
        dir: wtm_testkit::fixtures::path(&dir),
        log: wtm_testkit::fixtures::path(dir.join("wine.log")),
        leader: Some(leader),
        pgid: Some(leader.pid),
        wineserver: None,
        owner,
        plan_inputs_hash: Digest([0; 32]),
        started_at_us: wtm_supervisor::os::now_micros() - 1_000_000,
        spawned_at_us: None,
        first_window_at_us: None,
        ended_at_us: None,
        installed_prefix: w.prefix.clone(),
        runtime: w.rt.clone(),
        outcome: None,
    }
}

/// Re-adoption while another live process holds the dev Wine lock (WP-1.10 review): the claiming
/// holder does not queue, so the adoption fails `busy`, and that refusal leaves no trace (nothing
/// tracked, nothing watched, the row still live), retries do not pile up duplicates, and the other
/// rows of the same journal are still handled (the orphan is closed). Once the lock is free, the
/// next re-adoption takes the session over exactly once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_refused_readoption_leaves_nothing_behind_and_closes_the_other_rows() {
    use std::os::unix::process::CommandExt as _;
    use wtm_store::devlock::{Host as _, LockPath, Owner as LockOwner, SystemHost};
    /// SIGKILLs its pids on drop, so a failing run leaves no `sleep` behind.
    struct KillOnDrop(Vec<i32>);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            for p in &self.0 {
                SystemOs.signal(*p, wtm_supervisor::os::Sig::Kill);
            }
        }
    }
    let w = World::new().await;
    let dead = {
        let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let pid = i32::try_from(c.id()).unwrap();
        c.wait().unwrap();
        pid
    };
    let dead_owner = Owner {
        pid: dead,
        start_time: 1,
    };
    // The game a killed host left running: its own process group; reaped here once it dies.
    let game = std::process::Command::new("/bin/sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .unwrap();
    let game_pid = i32::try_from(game.id()).unwrap();
    let mut cleanup = KillOnDrop(vec![game_pid]);
    let reaper = std::thread::spawn(move || {
        let mut game = game;
        game.wait()
    });
    let game_start = SystemOs.process(game_pid).unwrap().unwrap().start_time;
    let journal = FileJournal::new(w.sup.config().journal.clone());
    let live_row = readopt_row(
        &w,
        "alive",
        dead_owner,
        ProcRef {
            pid: game_pid,
            start_time: game_start,
        },
    );
    let gone_row = readopt_row(
        &w,
        "gone",
        dead_owner,
        ProcRef {
            pid: dead,
            start_time: 1,
        },
    );
    journal.put(&live_row).unwrap();
    journal.put(&gone_row).unwrap();
    // Another live process (another worktree's Wine run) holds the lock.
    let mut other = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .unwrap();
    cleanup.0.push(i32::try_from(other.id()).unwrap());
    let path = LockPath::new("wine", w.lock_dir()).unwrap();
    std::fs::create_dir(path.dir()).unwrap();
    let holder = LockOwner {
        pid: other.id(),
        boot: SystemHost::new().boot_time().unwrap(),
        worktree: "/elsewhere".into(),
        cmd: Some("cargo xtask it (another worktree)".into()),
        started: None,
    };
    std::fs::write(path.owner_file(), holder.render()).unwrap();
    for attempt in 0..2 {
        let e = w.sup.readopt().await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Busy, "attempt {attempt}: {e:?}");
        assert_eq!(
            w.sup.live_processes(&w.id()),
            0,
            "attempt {attempt}: a refused adoption tracks nothing"
        );
        assert!(w.sup.sessions().is_empty(), "attempt {attempt}");
        let row = journal.get(&live_row.id).unwrap().unwrap();
        assert!(
            row.is_live() && row.owner == dead_owner,
            "attempt {attempt}"
        );
        // The orphan of the same journal was closed anyway.
        assert!(!journal.get(&gone_row.id).unwrap().unwrap().is_live());
    }
    assert!(live(game_pid), "a refusal never touches the game");
    // The other holder is done.
    let _ = other.kill();
    let _ = other.wait();
    cleanup.0.retain(|p| *p == game_pid);
    std::fs::remove_file(path.owner_file()).unwrap();
    std::fs::remove_dir(path.dir()).unwrap();
    let r = w.sup.readopt().await.unwrap();
    assert_eq!(r, [Readopted::Adopted(live_row.id.clone())]);
    assert_eq!(w.sup.live_processes(&w.id()), 1, "tracked exactly once");
    assert!(w.sup.readopt().await.unwrap().is_empty());
    w.sup
        .stop_session(&live_row.id, StopMode::Terminate)
        .await
        .unwrap();
    let o = outcome(&w, &live_row.id).await;
    assert_eq!(o.outcome, Outcome::StoppedByUser);
    let _ = reaper.join();
    cleanup.0.clear();
    assert!(!live(game_pid));
    eventually("the lock to go", Duration::from_secs(15), || !w.lock_held()).await;
}

/// The helper of the re-adoption case: run as a separate process (the test binary re-executes
/// itself), it starts a session and then waits to be `kill -9`ed. Without its env it does
/// nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t1_readopt_helper_host() {
    let Some(root) = std::env::var_os("WTM_SUP_READOPT_ROOT") else {
        return;
    };
    let root = std::path::PathBuf::from(root);
    let rt = wtm_testkit::fixtures::sikarugir(&root.join("data"));
    let prefix =
        wtm_testkit::fixtures::scratch_prefix(&root.join("prefixes"), "t1", &rt, SyncMode::Msync)
            .unwrap();
    let sup = supervisor_on(config(&root, fast_timings()), Arc::new(FakeWindowsOs));
    sup.attach(&prefix, &rt).await.unwrap();
    let mut plan = wtm_testkit::contract::harnesses::plan_for(
        &prefix.meta.id,
        EnvSet::new(),
        rt.spec.artifact.clone(),
        Script::new().window().hang().program(),
    );
    plan.deadlines = quick_deadlines();
    let io = SessionIo {
        dir: wtm_testkit::fixtures::path(root.join("sessions/readopt")),
        events: Arc::new(NullSink),
        cancel: CancellationToken::new(),
    };
    let p = sup.start(&plan, &io).await.unwrap();
    std::fs::write(root.join("helper-started.tmp"), p.pid.to_string()).unwrap();
    std::fs::rename(root.join("helper-started.tmp"), root.join("helper-started")).unwrap();
    tokio::time::sleep(Duration::from_secs(120)).await;
    panic!("the helper was not killed");
}

/// A session whose host was `kill -9`ed, re-adopted by the world's supervisor, which reports
/// re-adopted sessions to `sink`: its id and its leader's pid.
async fn readopted_after_kill_9(w: &World, sink: Arc<RecordingSink>) -> (SessionId, i32) {
    let root = w.root().to_path_buf();
    let exe = std::env::current_exe().unwrap();
    let mut helper = std::process::Command::new(exe)
        .args([
            "--exact",
            "t1_readopt_helper_host",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("WTM_SUP_READOPT_ROOT", &root)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let marker = root.join("helper-started");
    eventually("the helper's session", Duration::from_secs(60), || {
        marker.is_file()
    })
    .await;
    let leader: i32 = std::fs::read_to_string(&marker)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(live(leader));
    // kill -9 of the host: the game keeps running (own process group), its lock goes stale.
    assert!(SystemOs.signal(
        i32::try_from(helper.id()).unwrap(),
        wtm_supervisor::os::Sig::Kill
    ));
    helper.wait().unwrap();
    assert!(live(leader), "the game survived its host");
    let journal = FileJournal::new(w.sup.config().journal.clone());
    let rec = journal
        .list()
        .unwrap()
        .into_iter()
        .find(|r| r.is_live())
        .expect("journaled live");
    let id = rec.id.clone();
    // A new host re-adopts it (the world's supervisor shares the journal and the lock path). The
    // core gives its supervisor the bus when it is built (`LaunchModelDriver::set_events`).
    w.sup.set_events(sink);
    let r = w.sup.readopt().await.unwrap();
    assert_eq!(r, [Readopted::Adopted(id.clone())]);
    assert!(w.sup.sessions().iter().any(|s| s.id == id));
    assert_eq!(
        w.sup.journal().get(&id).unwrap().unwrap().owner.pid,
        i32::try_from(std::process::id()).unwrap()
    );
    (id, leader)
}

/// The session events `sink` got for `id`, as (kind, state key or outcome).
fn session_events(sink: &RecordingSink, id: &SessionId) -> Vec<String> {
    sink.events()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Session(SessionEvent::State { session, state, .. }) if session == id => {
                Some(format!("state:{}", state.key()))
            }
            CoreEvent::Session(SessionEvent::Exited { session, outcome }) if session == id => {
                Some(format!("exited:{outcome:?}"))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_kill_9_of_the_host_mid_session_then_readopt() {
    let w = World::new().await;
    let sink = RecordingSink::new();
    let (id, leader) = readopted_after_kill_9(&w, sink.clone()).await;
    w.sup.stop_session(&id, StopMode::Terminate).await.unwrap();
    let o = outcome(&w, &id).await;
    assert_eq!(o.outcome, Outcome::StoppedByUser);
    assert!(!live(leader));
    // fix/m3-app-quit: the re-adopted session reports its stop and its end, so a UI that shows
    // it leaves "Running" (its events went to a null sink, and the game page kept "Stop").
    let seen = session_events(&sink, &id);
    assert!(
        seen.first().is_some_and(|e| e.starts_with("state:")),
        "the adoption names its state: {seen:?}"
    );
    assert!(
        seen.ends_with(&[
            "state:stopping".to_owned(),
            "state:exited".to_owned(),
            "exited:StoppedByUser".to_owned(),
        ]),
        "{seen:?}"
    );
    eventually("the lock to go", Duration::from_secs(15), || !w.lock_held()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_readopted_game_that_ends_by_itself_reports_its_end() {
    let w = World::new().await;
    let sink = RecordingSink::new();
    let (id, leader) = readopted_after_kill_9(&w, sink.clone()).await;
    // The game ends on its own (no stop asked): SIGTERM to the leader.
    assert!(SystemOs.signal(leader, Sig::Term));
    let o = outcome(&w, &id).await;
    assert_ne!(o.outcome, Outcome::StoppedByUser, "nobody asked it to stop");
    let seen = session_events(&sink, &id);
    assert!(
        seen.ends_with(&["state:exited".to_owned(), format!("exited:{:?}", o.outcome)]),
        "{seen:?}"
    );
    eventually("the lock to go", Duration::from_secs(15), || !w.lock_held()).await;
}

#[test]
fn t1_fake_window_scripts_are_seen() {
    assert!(fake_window(
        "/x/fake-wine C:\\windows\\system32\\fake.exe --fake window;hang"
    ));
    assert!(!fake_window(
        "/x/fake-wine C:\\windows\\system32\\fake.exe --fake hang"
    ));
    assert!(!fake_window("C:\\windows\\system32\\services.exe"));
}
