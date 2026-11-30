//! T1 for Steam-aware launching (MILESTONES WP-3.2 task 1, ARCHITECTURE §7.4 steps 4 and 9,
//! §7.5 "Drain (Steam prefix)", §7.6, §12.2 step 10): the Steam gate over fake client hosts (a
//! gate timeout, a client that needs Valve's login, no Steam prefix, a signed-in client →
//! `SteamNotReady` or a pass), the gated-out session record, the launch slot of the shared prefix
//! (serialised until the first window), a session's end in the Steam prefix over fake Wine (the
//! client and its server stay, also when another supervisor started them), an orphaned row there
//! (the same), and the `-applaunch` session, tracked by process class.

mod common;

use common::*;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wtm_model::*;
use wtm_supervisor::journal::SessionJournal;
use wtm_supervisor::os::Os as _;
use wtm_supervisor::steam::{
    GatePolicy, GateVerdict, LaunchSlot, NotReady, SlotRelease, pass_gate, record_not_ready,
};
use wtm_supervisor::{DevLockPolicy, Readopted, Supervisor, Timings};
use wtm_testkit::fakes::{FakeSteamClientHost, RecordingSink};
use wtm_testkit::fixtures;
use wtm_testkit::script::Script;

const WAIT: Duration = Duration::from_secs(60);

/// A client host whose start never reaches `ActiveUser != 0` (a client stuck starting, or
/// waiting on Valve's servers): `ensure_ready` runs until it is cancelled, and records how it
/// was called.
#[derive(Default)]
struct StuckHost {
    calls: AtomicU32,
    shown: AtomicBool,
    cancelled: AtomicBool,
    /// An error to fail with at once instead.
    fail: Mutex<Option<CoreError>>,
}

#[async_trait]
impl SteamClientHost for StuckHost {
    async fn state(&self) -> SteamClientState {
        if self.cancelled.load(Ordering::Acquire) {
            SteamClientState::Stopped
        } else {
            SteamClientState::Starting
        }
    }

    async fn ensure_ready(&self, show_login: bool, cx: &JobCx) -> Result<(), CoreError> {
        self.calls.fetch_add(1, Ordering::AcqRel);
        if show_login {
            self.shown.store(true, Ordering::Release);
        }
        if let Some(e) = self.fail.lock().unwrap().take() {
            return Err(e);
        }
        cx.cancel.cancelled().await;
        // The host stops what it started before it returns (bounded by the gate's grace).
        tokio::time::sleep(Duration::from_millis(50)).await;
        self.cancelled.store(true, Ordering::Release);
        Err(CoreError::cancelled())
    }
}

fn policy(timeout_ms: u64) -> GatePolicy {
    GatePolicy {
        timeout: Duration::from_millis(timeout_ms),
        cancel_grace: Duration::from_secs(2),
    }
}

fn job() -> (JobCx, Arc<RecordingSink>) {
    let sink = RecordingSink::new();
    (
        JobCx::new(CancellationToken::new(), ProgressSink::null(), sink.clone()),
        sink,
    )
}

/// A plan with Steam needs for the world's prefix.
fn steam_plan(w: &World, prefix: &PrefixId, script: Script) -> LaunchPlan {
    let mut p = w.plan(script.program(), quick_deadlines());
    p.prefix = prefix.clone();
    p.game = Some(GameId::steam(588_430));
    p.steam = Some(SteamNeeds {
        appid: 588_430,
        gate: true,
        launch: SteamLaunch::Direct,
        cloud: CloudPolicy::ViaApi,
    });
    p
}

/// The acceptance case (MILESTONES WP-3.2: "fake client host: gate timeout → SteamNotReady"):
/// a client that is not signed in within the gate's timeout is cancelled (never shown), and the
/// launch is recorded as a session that ended `steam_not_ready` with nothing spawned.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steam_gate_timeout_is_steam_not_ready() {
    let w = World::new().await;
    let host = StuckHost::default();
    let (cx, _) = job();
    let t0 = Instant::now();
    let v = pass_gate(&host, &policy(300), &cx).await.unwrap();
    let GateVerdict::NotReady {
        waited,
        state,
        reason,
    } = &v
    else {
        panic!("{v:?}");
    };
    assert!(
        *waited >= Duration::from_millis(300) && t0.elapsed() < Duration::from_secs(3),
        "{waited:?}"
    );
    assert!(reason.contains("not signed in"), "{reason}");
    assert_eq!(
        *state,
        SteamClientState::Stopped,
        "the host stopped its start"
    );
    assert!(
        host.cancelled.load(Ordering::Acquire),
        "the attempt was cancelled"
    );
    assert!(
        !host.shown.load(Ordering::Acquire),
        "Valve's window is never shown"
    );
    assert_eq!(host.calls.load(Ordering::Acquire), 1);

    // The gated-out session: journaled `Exited { SteamNotReady }`, nothing spawned.
    let sink = RecordingSink::new();
    let io = w.io_with(sink.clone());
    let prefix = w.prefix.clone();
    let plan = steam_plan(&w, &prefix.meta.id, Script::new().window().hang());
    let rec = record_not_ready(
        w.sup.journal(),
        &NotReady {
            plan: &plan,
            io: &io,
            prefix: &prefix,
            runtime: &w.rt,
            waited: v.waited(),
            reason,
        },
    )
    .unwrap();
    assert!(!rec.is_live());
    assert!(rec.leader.is_none() && rec.spawned_at_us.is_none());
    let o = tokio::time::timeout(WAIT, w.sup.wait(&rec.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::SteamNotReady);
    assert_eq!(o.spawn_ms, Millis::ZERO);
    assert!(o.elapsed_ms.0 >= 300, "{o:?}");
    let dir = io.dir.as_path();
    let on_disk: OutcomeRecord =
        serde_json::from_slice(&std::fs::read(dir.join("outcome.json")).unwrap()).unwrap();
    assert_eq!(on_disk, o);
    assert!(dir.join("plan.json").is_file());
    let log = std::fs::read_to_string(dir.join("wine.log")).unwrap();
    assert!(
        log.starts_with("--- wintomac: the Steam gate stopped this launch"),
        "{log}"
    );
    let kinds: Vec<String> = sink
        .events()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Session(SessionEvent::State { state, .. }) => Some(state.key().to_owned()),
            CoreEvent::Session(SessionEvent::Exited { outcome, .. }) => {
                Some(format!("exited:{}", outcome.key()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(kinds, ["starting", "exited", "exited:steam_not_ready"]);
    // Nothing is live, nothing runs in the prefix.
    assert!(w.sup.sessions().is_empty());
    assert_eq!(w.sup.live_processes(&prefix.meta.id), 0);
}

#[tokio::test]
async fn steam_gate_needs_login_is_steam_not_ready_without_valves_window() {
    let host = FakeSteamClientHost::new(SteamClientState::Stopped, false);
    let (cx, sink) = job();
    let v = pass_gate(&host, &policy(5_000), &cx).await.unwrap();
    let GateVerdict::NotReady { state, reason, .. } = &v else {
        panic!("{v:?}");
    };
    assert_eq!(*state, SteamClientState::NeedsLogin);
    assert!(reason.contains("Valve's window"), "{reason}");
    assert_eq!(host.starts(), 1, "started once, -silent");
    assert!(sink.events().iter().any(|e| matches!(
        e,
        CoreEvent::Steam(SteamEvent::ClientState {
            state: SteamClientState::NeedsLogin
        })
    )));
}

#[tokio::test]
async fn steam_gate_passes_a_signed_in_client() {
    let ready = FakeSteamClientHost::new(SteamClientState::Ready, true);
    let (cx, _) = job();
    assert!(
        pass_gate(&ready, &policy(5_000), &cx)
            .await
            .unwrap()
            .is_ready()
    );
    assert_eq!(ready.starts(), 0, "a ready client is not started again");
    let stopped = FakeSteamClientHost::new(SteamClientState::Stopped, true);
    let v = pass_gate(&stopped, &policy(5_000), &cx).await.unwrap();
    assert!(v.is_ready(), "{v:?}");
    assert_eq!(stopped.starts(), 1);
}

#[tokio::test]
async fn steam_gate_without_a_steam_prefix_or_with_a_broken_client_is_steam_not_ready() {
    for (state, needle) in [
        (SteamClientState::Absent, "provision"),
        (SteamClientState::Broken, "repair"),
    ] {
        let host = FakeSteamClientHost::new(state, true);
        let (cx, _) = job();
        let v = pass_gate(&host, &policy(5_000), &cx).await.unwrap();
        match v {
            GateVerdict::NotReady { reason, .. } => assert!(reason.contains(needle), "{reason}"),
            other => panic!("{state:?}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn steam_gate_cancellation_and_wintomacs_own_errors_fail() {
    // The caller cancels (the user pressed Stop on a launch waiting for Steam).
    let host = Arc::new(StuckHost::default());
    let (cx, _) = job();
    let cancel = cx.cancel.clone();
    let h2 = host.clone();
    let gate = tokio::spawn(async move { pass_gate(&*h2, &policy(30_000), &cx).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    cancel.cancel();
    let e = tokio::time::timeout(Duration::from_secs(5), gate)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    assert!(host.cancelled.load(Ordering::Acquire));
    // A failure that is not "not ready" stays an error.
    let host = StuckHost::default();
    *host.fail.lock().unwrap() = Some(CoreError::integrity("the runtime tree was modified"));
    let (cx, _) = job();
    let e = pass_gate(&host, &policy(5_000), &cx).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity);
}

/// The world's prefix as the shared Steam prefix (role `SteamClient`, a `steam-local-…` id).
async fn steam_prefix(w: &World, sup: &Supervisor) -> InstalledPrefix {
    let mut p = fixtures::scratch_prefix(
        &w.root().join("prefixes"),
        "steamclient",
        &w.rt,
        SyncMode::Msync,
    )
    .unwrap();
    p.meta.id = PrefixId::steam_local(&w.rt.spec.artifact.sha8()).unwrap();
    p.meta.role = PrefixRole::SteamClient { account: None };
    std::fs::create_dir_all(p.pfx.as_path()).unwrap();
    sup.attach(&p, &w.rt).await.unwrap();
    p
}

/// A stand-in Windows client: `C:\Program Files (x86)\Steam\steam.exe` (Steam-class by its
/// name, §7.4 step 9), started like `wtm-steam` starts the client (`spawn`, class Steam, linger
/// 30 s).
async fn start_client(w: &World, sup: &Supervisor, prefix: &PrefixId) -> StartedProcess {
    start_client_with(w, sup, prefix, Script::hangs()).await
}

/// [`start_client`] running `script`.
async fn start_client_with(
    w: &World,
    sup: &Supervisor,
    prefix: &PrefixId,
    script: Script,
) -> StartedProcess {
    let spec = ProcessSpec {
        prefix: prefix.clone(),
        program: Program {
            exe: DosPath::new(wtm_model::STEAM_EXE_DOS).unwrap(),
            args: script.to_args(),
            cwd: None,
        },
        extra_env: EnvSet::new(),
        launch_model: LaunchModel::Plain,
        class: ProcClass::Steam,
        qos: Qos::UserInitiated,
        log: fixtures::path(w.root().join("logs/steam-client.log")),
        ready: ReadyProbe::None,
        ready_deadline: Millis::from_secs(10),
    };
    sup.spawn(spec, &w.io()).await.unwrap()
}

/// A game session in the Steam prefix ends by process class while the client runs; its end
/// leaves the client and the prefix's server alone (§7.5 "Drain (Steam prefix)").
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steam_prefix_session_end_keeps_the_client_and_its_server() {
    let w = World::new().await;
    let p = steam_prefix(&w, &w.sup).await;
    let id = p.meta.id.clone();
    assert!(w.sup.is_steam_prefix(&id));
    let client = start_client(&w, &w.sup, &id).await;
    let server = w.sup.server(&id).expect("the client's server");
    assert_eq!(server.pid, client.wineserver.pid);
    // The seam answers the same (CCR-3.2-4).
    assert_eq!(
        PrefixProcesses::server(&w.sup, &id).await.unwrap(),
        Some(server)
    );

    let plan = steam_plan(
        &w,
        &id,
        Script::new().window().sleep_ms(300).print("bye").exit(0),
    );
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 });
    assert_eq!(o.leaks, 0);
    assert!(live(client.pid), "the client outlives the game's session");
    assert_eq!(w.sup.server(&id), Some(server), "and so does its server");

    // A user stop that reaches the kill rung ends the game, never the client.
    let plan = steam_plan(&w, &id, Script::new().window().hang());
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    w.sup
        .stop(
            &id,
            StopTarget::Session {
                session: sid.clone(),
            },
            StopMode::Kill,
        )
        .await
        .unwrap();
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::StoppedByUser);
    assert!(!live(started.pid));
    assert!(
        live(client.pid),
        "the kill rung of a session spares the client"
    );
    assert_eq!(w.sup.server(&id), Some(server));

    // "Everything" (`steam client stop`) still ends it all.
    w.sup
        .stop(&id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    eventually("the client is gone", Duration::from_secs(10), || {
        !live(client.pid)
    })
    .await;
    let r = w.sup.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// The client was started by another wintomac process (here: another supervisor; the app while
/// a CLI plays, or a client `steam client start` left running): this supervisor tracks none of
/// it, and still neither its drain nor its kill rung ends the client or its server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steam_prefix_spares_a_client_another_process_started() {
    let w = World::with(fast_timings(), |c| c.with_lock(DevLockPolicy::None)).await;
    let other = supervisor_on(
        config(&w.root().join("other"), fast_timings()).with_lock(DevLockPolicy::None),
        Arc::new(FakeWindowsOs),
    );
    let p = steam_prefix(&w, &other).await;
    w.sup.attach(&p, &w.rt).await.unwrap();
    let id = p.meta.id.clone();
    let client = start_client(&w, &other, &id).await;
    let server = other.server(&id).unwrap();
    assert_eq!(
        w.sup.server(&id),
        Some(server),
        "found as `wineserver -k` finds it, though another process started it"
    );

    let plan = steam_plan(&w, &id, Script::new().window().sleep_ms(200).exit(0));
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 });
    assert!(
        live(client.pid),
        "the other process's client survives the drain"
    );
    assert!(live(server.pid), "and its server");

    let plan = steam_plan(&w, &id, Script::new().window().hang());
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    w.sup
        .stop(
            &id,
            StopTarget::Session {
                session: sid.clone(),
            },
            StopMode::Kill,
        )
        .await
        .unwrap();
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::StoppedByUser);
    assert!(
        live(client.pid),
        "a kill rung runs no `wineserver -k` in the Steam prefix"
    );
    assert!(live(server.pid));

    other
        .stop(&id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let r = other.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
    let _ = w.sup.shutdown().await;
    assert!(!live(client.pid));
}

/// §7.4 step 7: the Steam client holds the shared prefix's server, so its windows are tied to
/// the game's server, and they are still not the game's first window. (One that was would let
/// the launch slot go at once and turn the `first_window` deadline off.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clients_window_is_not_the_games_first_window() {
    let w = World::new().await;
    let p = steam_prefix(&w, &w.sup).await;
    let id = p.meta.id.clone();
    *SERVER_DIR_MAPPING.lock().unwrap() =
        wtm_supervisor::procs::server_dir(p.pfx.as_path()).map(|d| (w.root().to_path_buf(), d));
    let client = start_client_with(&w, &w.sup, &id, Script::new().window().hang()).await;

    // Windowless, and alive through several 100 ms window probes.
    let plan = steam_plan(&w, &id, Script::new().sleep_ms(1000).exit(0));
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 });
    assert_eq!(
        w.sup
            .journal()
            .get(&sid)
            .unwrap()
            .unwrap()
            .first_window_at_us,
        None,
        "the client's window was taken for the game's"
    );
    assert!(live(client.pid));
    w.sup
        .stop(&id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let r = w.sup.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// A journal row never carries an outcome while its state is live. `session_wait` returns on the
/// outcome, and the next launch reads the state at once: a Play right after the last one ended
/// failed `conflict` ("Stop X and start X?", or the `d:` check) in the window between two writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_outcome_is_never_journaled_on_a_live_row() {
    let w = World::new().await;
    let plan = w.plan(
        Script::new().sleep_ms(100).exit(0).program(),
        quick_deadlines(),
    );
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    let journal = wtm_supervisor::FileJournal::at_data_root(&w.root().join("data"));
    let id = sid.clone();
    let reader = tokio::task::spawn_blocking(move || {
        let t0 = Instant::now();
        while t0.elapsed() < WAIT {
            if let Ok(Some(r)) = journal.get(&id)
                && r.outcome.is_some()
            {
                return Some(r.is_live());
            }
        }
        None
    });
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 });
    assert_eq!(
        reader.await.unwrap(),
        Some(false),
        "the first row with an outcome must already be exited"
    );
    let r = w.sup.drain().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// `game warm`, then a CLI `run` (§11.5, T7): the warm server is another process's, so this
/// supervisor adopts it. Its `-p30` is what its argv says, and the session's drain ends it at
/// once instead of waiting a game prefix's linger out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_adopted_warm_server_ends_with_the_sessions_drain() {
    let w = World::with(
        Timings {
            drain_grace: Duration::from_secs(5),
            ..fast_timings()
        },
        |c| c.with_lock(DevLockPolicy::None),
    )
    .await;
    let other = supervisor_on(
        config(&w.root().join("other"), fast_timings()).with_lock(DevLockPolicy::None),
        Arc::new(FakeWindowsOs),
    );
    other.attach(&w.prefix, &w.rt).await.unwrap();
    let id = w.id();
    other.ensure_server(&id, Linger::WARM).await.unwrap();
    let server = other.server(&id).unwrap();

    let plan = w.plan(
        Script::new().window().sleep_ms(200).exit(0).program(),
        quick_deadlines(),
    );
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    assert_eq!(
        w.sup.journal().get(&sid).unwrap().unwrap().wineserver,
        Some(server),
        "the session runs on the warm server"
    );
    let t0 = Instant::now();
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "not a hand-off");
    assert!(!live(server.pid), "the warm server went with the drain");
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "a game prefix's linger + grace is 8 s here: {:?}",
        t0.elapsed()
    );
    let r = other.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// A game prefix can be shared (`run --exe`'s `s-exe-<rt8>`, `max_gui_sessions = 2`): while
/// another wintomac process journals a live session there, a session's end does not drain the
/// prefix, whose `wineserver -k` would end that session too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_game_prefix_another_process_runs_in_is_not_drained() {
    let w = World::with(fast_timings(), |c| c.with_lock(DevLockPolicy::None)).await;
    let id = w.id();
    // The other wintomac process: a live pid and start time that are not ours, and its row.
    let mut foreign = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let pid = i32::try_from(foreign.id()).unwrap();
    let start_time = wtm_supervisor::os::SystemOs
        .process(pid)
        .unwrap()
        .unwrap()
        .start_time;
    let plan = w.plan(
        Script::new().window().sleep_ms(200).exit(0).program(),
        quick_deadlines(),
    );
    let mut row = record_not_ready(
        w.sup.journal(),
        &NotReady {
            plan: &plan,
            io: &w.io(),
            prefix: &w.prefix,
            runtime: &w.rt,
            waited: Duration::ZERO,
            reason: "a stand-in row",
        },
    )
    .unwrap();
    row.state = SessionState::Running {
        game_mode: GameModeState::NotEligible,
    };
    row.owner = wtm_supervisor::journal::Owner { pid, start_time };
    row.ended_at_us = None;
    row.outcome = None;
    w.sup.journal().put(&row).unwrap();

    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    let server = w.sup.server(&id).unwrap();
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 });
    assert_eq!(o.leaks, 0);
    assert!(
        live(server.pid),
        "no drain: the server stays for the other process's session"
    );

    foreign.kill().unwrap();
    foreign.wait().unwrap();
    let r = w.sup.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// §9.6: launches into the shared prefix run one at a time until the first window; the slot
/// follows the journal, and also lets go when a session ends without a window or at its
/// deadline.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steam_launch_slot_serialises_launches_until_the_first_window() {
    let w = World::new().await;
    let data = w.root().join("data");
    let id = w.id();
    let cancel = CancellationToken::new();
    let first = LaunchSlot::acquire(&data, &id, Duration::from_secs(1), &cancel)
        .await
        .unwrap();
    assert_eq!(first.resource(), format!("launch-{id}"));
    // Busy while held (another process sees the same flock).
    let e = LaunchSlot::acquire(&data, &id, Duration::from_millis(200), &cancel)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Busy);

    // A game that shows its window after ~1 s holds the slot until then.
    let plan = w.plan(
        Script::new().sleep_ms(1000).window().hang().program(),
        quick_deadlines(),
    );
    // `FakeWindowsOs` sees a `window` step at once, so the session's first window is the first
    // probe after the start; the start itself is what the second launch waits behind.
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    let held = first.release_at_first_window(
        wtm_supervisor::FileJournal::at_data_root(&data),
        sid.clone(),
        Duration::from_secs(20),
    );
    let t0 = Instant::now();
    let second = LaunchSlot::acquire(&data, &id, Duration::from_secs(20), &cancel)
        .await
        .unwrap();
    let waited = t0.elapsed();
    assert_eq!(held.await.unwrap(), SlotRelease::FirstWindow);
    let rec = w.sup.journal().get(&sid).unwrap().unwrap();
    assert!(
        rec.first_window_at_us.is_some(),
        "released at the first window"
    );
    assert!(waited < Duration::from_secs(10), "{waited:?}");
    w.sup.stop_session(&sid, StopMode::Kill).await.unwrap();
    let _ = tokio::time::timeout(WAIT, w.sup.wait(&sid)).await;

    // A session that ends without a window lets go at its end; a cancelled waiter stops.
    let plan = w.plan(
        Script::new().sleep_ms(200).exit(3).program(),
        quick_deadlines(),
    );
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    let held = second.release_at_first_window(
        wtm_supervisor::FileJournal::at_data_root(&data),
        sid.clone(),
        Duration::from_secs(20),
    );
    assert_eq!(held.await.unwrap(), SlotRelease::Ended);
    let third = LaunchSlot::acquire(&data, &id, Duration::from_secs(1), &cancel)
        .await
        .unwrap();
    let c2 = CancellationToken::new();
    let c3 = c2.clone();
    let waiter = tokio::spawn({
        let data = data.clone();
        let id = id.clone();
        async move { LaunchSlot::acquire(&data, &id, Duration::from_secs(20), &c3).await }
    });
    tokio::time::sleep(Duration::from_millis(150)).await;
    c2.cancel();
    let e = waiter.await.unwrap().unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    // A session the journal does not know is not waited for.
    let none = wtm_supervisor::steam::wait_first_window(
        Arc::new(w.sup.journal().clone()),
        &SessionId::new("01JC0000000000000000000ZZZ").unwrap(),
        Duration::from_millis(100),
    )
    .await;
    assert_eq!(
        none,
        SlotRelease::Ended,
        "an unknown session is not waited for"
    );
    drop(third);
    let _ = tokio::time::timeout(WAIT, w.sup.wait(&sid)).await;
    let r = w.sup.drain().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// Every product data root lives under `~/Library/Application Support/`, so the wineserver's
/// argv has a space in its path. It must still read as the wineserver (system class): in the
/// Steam prefix the client keeps it alive, and a session that took it for a game-class
/// process would follow it as a launcher hand-off for as long as the client runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steam_prefix_session_ends_with_a_server_under_a_spaced_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Application Support");
    let rt = fixtures::sikarugir(&root.join("data"));
    fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins()).unwrap();
    let sup = supervisor_on(config(&root, fast_timings()), Arc::new(FakeWindowsOs));
    let mut p =
        fixtures::scratch_prefix(&root.join("prefixes"), "steamclient", &rt, SyncMode::Msync)
            .unwrap();
    p.meta.id = PrefixId::steam_local(&rt.spec.artifact.sha8()).unwrap();
    p.meta.role = PrefixRole::SteamClient { account: None };
    std::fs::create_dir_all(p.pfx.as_path()).unwrap();
    sup.attach(&p, &rt).await.unwrap();
    let id = p.meta.id.clone();
    let io = |n: &str| SessionIo {
        dir: fixtures::path(root.join("sessions").join(n)),
        events: Arc::new(NullSink),
        cancel: CancellationToken::new(),
    };
    let client = sup
        .spawn(
            ProcessSpec {
                prefix: id.clone(),
                program: Program {
                    exe: DosPath::new(wtm_model::STEAM_EXE_DOS).unwrap(),
                    args: Script::hangs().to_args(),
                    cwd: None,
                },
                extra_env: EnvSet::new(),
                launch_model: LaunchModel::Plain,
                class: ProcClass::Steam,
                qos: Qos::UserInitiated,
                log: fixtures::path(root.join("logs/steam-client.log")),
                ready: ReadyProbe::None,
                ready_deadline: Millis::from_secs(10),
            },
            &io("client"),
        )
        .await
        .unwrap();
    let server = sup.server(&id).unwrap();
    let args = wtm_supervisor::os::SystemOs
        .process(server.pid)
        .unwrap()
        .unwrap()
        .args;
    assert!(args.contains("Application Support"), "{args}");
    assert!(wtm_supervisor::procs::is_wineserver(&args), "{args}");
    let mut plan = wtm_testkit::contract::harnesses::plan_for(
        &id,
        EnvSet::new(),
        rt.spec.artifact.clone(),
        Script::new().window().sleep_ms(200).exit(0).program(),
    );
    plan.deadlines = quick_deadlines();
    let t0 = Instant::now();
    let started = sup.start(&plan, &io("game")).await.unwrap();
    let sid = sup.session_of(started.pid).unwrap();
    let o = tokio::time::timeout(Duration::from_secs(20), sup.wait(&sid))
        .await
        .expect("the session ends while the client (and its server) runs")
        .unwrap();
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "not a hand-off");
    assert!(t0.elapsed() < Duration::from_secs(10), "{:?}", t0.elapsed());
    assert!(live(client.pid));
    sup.stop(&id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let r = sup.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
    // Every process of this test is gone (its argv names the temp root).
    let rootname = dir.path().display().to_string();
    for p in wtm_supervisor::os::SystemOs.processes().unwrap_or_default() {
        if !p.zombie && p.args.contains(&rootname) {
            wtm_supervisor::os::SystemOs.signal(p.pid, wtm_supervisor::os::Sig::Kill);
        }
    }
}

/// `/bin/sleep`: a live process that is no process of this test's supervisors. Killed on drop.
struct OtherProcess(std::process::Child);

impl OtherProcess {
    fn new() -> OtherProcess {
        OtherProcess(
            std::process::Command::new("/bin/sleep")
                .arg("120")
                .spawn()
                .unwrap(),
        )
    }

    fn owner(&self) -> wtm_supervisor::journal::Owner {
        let pid = i32::try_from(self.0.id()).unwrap();
        let start_time = wtm_supervisor::os::SystemOs
            .process(pid)
            .unwrap()
            .unwrap()
            .start_time;
        wtm_supervisor::journal::Owner { pid, start_time }
    }
}

impl Drop for OtherProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A process that is gone: re-adoption compares pid and start time.
fn gone_process() -> ProcRef {
    let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let pid = i32::try_from(c.id()).unwrap();
    c.wait().unwrap();
    ProcRef { pid, start_time: 1 }
}

/// A live journal row in `prefix`, as a session of `owner` leaves it.
fn journal_row(
    w: &World,
    sup: &Supervisor,
    prefix: &InstalledPrefix,
    plan: &LaunchPlan,
    owner: wtm_supervisor::journal::Owner,
    leader: ProcRef,
    wineserver: Option<ProcRef>,
) -> SessionId {
    let mut row = record_not_ready(
        sup.journal(),
        &NotReady {
            plan,
            io: &w.io(),
            prefix,
            runtime: &w.rt,
            waited: Duration::ZERO,
            reason: "a stand-in row",
        },
    )
    .unwrap();
    row.state = SessionState::Running {
        game_mode: GameModeState::NotEligible,
    };
    row.owner = owner;
    row.leader = Some(leader);
    row.pgid = Some(leader.pid);
    row.wineserver = wineserver;
    row.ended_at_us = None;
    row.outcome = None;
    sup.journal().put(&row).unwrap();
    row.id
}

/// §7.6 in the shared prefix: closing an orphaned row runs no `wineserver -k` and no full sweep.
/// A launch re-adopts after its gate passed, so the client it gated on (here another process's)
/// must outlive the row, and only what the session left is ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_orphaned_row_in_the_steam_prefix_spares_the_client_and_its_server() {
    let w = World::with(fast_timings(), |c| c.with_lock(DevLockPolicy::None)).await;
    let other = supervisor_on(
        config(&w.root().join("other"), fast_timings()).with_lock(DevLockPolicy::None),
        Arc::new(FakeWindowsOs),
    );
    let p = steam_prefix(&w, &other).await;
    w.sup.attach(&p, &w.rt).await.unwrap();
    let id = p.meta.id.clone();
    let client = start_client(&w, &other, &id).await;
    let server = other.server(&id).unwrap();
    // What the dead session left: a game-class process in the prefix that nobody tracks here.
    let left = other
        .spawn(
            ProcessSpec {
                prefix: id.clone(),
                program: Script::hangs().program(),
                extra_env: EnvSet::new(),
                launch_model: LaunchModel::Plain,
                class: ProcClass::Game,
                qos: Qos::UserInitiated,
                log: fixtures::path(w.root().join("logs/left.log")),
                ready: ReadyProbe::None,
                ready_deadline: Millis::from_secs(10),
            },
            &w.io(),
        )
        .await
        .unwrap();
    let plan = steam_plan(&w, &id, Script::new().window().sleep_ms(200).exit(0));
    let orphan = journal_row(
        &w,
        &w.sup,
        &p,
        &plan,
        wtm_supervisor::journal::Owner {
            pid: gone_process().pid,
            start_time: 1,
        },
        gone_process(),
        Some(server),
    );

    // The launch's own re-adoption, after the gate, on the way to the spawn.
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    assert_ne!(sid, orphan);
    let rec = w.sup.journal().get(&orphan).unwrap().unwrap();
    assert!(
        matches!(
            rec.state,
            SessionState::Exited {
                outcome: Outcome::Orphaned
            }
        ),
        "{:?}",
        rec.state
    );
    assert!(live(client.pid), "the launch killed the client it gated on");
    assert!(live(server.pid), "and its server");
    eventually("what the session left is ended", WAIT, || !live(left.pid)).await;
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 });
    assert!(live(client.pid) && live(server.pid));

    other
        .stop(&id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let r = other.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
    let _ = w.sup.shutdown().await;
}

/// §7.6 "if the prefix is unused" counts another live process's session: `wineserver -k` for an
/// orphan's sake would end that session too (`run --exe`'s shared `s-exe-<rt8>`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_orphaned_row_leaves_a_prefix_another_process_runs_in_alone() {
    let w = World::with(fast_timings(), |c| c.with_lock(DevLockPolicy::None)).await;
    let other = supervisor_on(
        config(&w.root().join("other"), fast_timings()).with_lock(DevLockPolicy::None),
        Arc::new(FakeWindowsOs),
    );
    other.attach(&w.prefix, &w.rt).await.unwrap();
    let id = w.id();
    let plan = w.plan(Script::new().window().hang().program(), quick_deadlines());
    let game = other.start(&plan, &w.io()).await.unwrap();
    let sid = other.session_of(game.pid).unwrap();
    let server = other.server(&id).unwrap();
    // That session as this data root's journal has it: another live wintomac process's.
    let owner = OtherProcess::new();
    journal_row(
        &w,
        &w.sup,
        &w.prefix,
        &plan,
        owner.owner(),
        ProcRef {
            pid: game.pid,
            start_time: game.start_time,
        },
        Some(server),
    );
    let orphan = journal_row(
        &w,
        &w.sup,
        &w.prefix,
        &plan,
        wtm_supervisor::journal::Owner {
            pid: gone_process().pid,
            start_time: 1,
        },
        gone_process(),
        Some(server),
    );
    let r = w.sup.readopt().await.unwrap();
    assert_eq!(r, [Readopted::Orphaned(orphan)]);
    assert!(live(game.pid), "the other process's session survives");
    assert!(live(server.pid), "and its server");

    other.stop_session(&sid, StopMode::Kill).await.unwrap();
    let _ = tokio::time::timeout(WAIT, other.wait(&sid)).await;
    let r = other.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
    let _ = w.sup.shutdown().await;
}

/// `steam.exe -applaunch <id>` as the planner writes it (§12.2 step 10): the hand-off, `Plain`.
fn applaunch_plan(w: &World, prefix: &PrefixId, handoff: Script) -> LaunchPlan {
    let mut p = steam_plan(w, prefix, Script::new());
    p.program = Program {
        exe: DosPath::new(wtm_model::STEAM_EXE_DOS).unwrap(),
        args: handoff.to_args(),
        cwd: None,
    };
    p.launch_model = LaunchModel::Plain;
    p.steam = Some(SteamNeeds {
        appid: 588_430,
        gate: true,
        launch: SteamLaunch::Applaunch,
        cloud: CloudPolicy::ViaApplaunch,
    });
    p
}

/// §12.2 step 10, "the session is then tracked by process class": the hand-off exits at once, and
/// a client that takes longer than `quiet_after_exit` to start the game (its Cloud sync) does not
/// end the session. It stays live (so `max_gui_sessions` holds), follows the game, shows its
/// window, and ends with the game; the client and its server stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn applaunch_session_follows_the_game_the_client_starts() {
    let w = World::new().await;
    let p = steam_prefix(&w, &w.sup).await;
    let id = p.meta.id.clone();
    let game = Script::new().window().sleep_ms(1500).exit(0);
    let client = start_client_with(
        &w,
        &w.sup,
        &id,
        Script::new().sleep_ms(3500).child(game).hang(),
    )
    .await;
    let server = w.sup.server(&id).unwrap();

    let plan = applaunch_plan(&w, &id, Script::new().exit(0));
    let t0 = Instant::now();
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    eventually("the hand-off exits", WAIT, || !live(started.pid)).await;
    // Well past `quiet_after_exit` (400 ms here), with the game not started yet.
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(
        pids_with(p.pfx.as_path(), "fakechild.exe").is_empty(),
        "the client started the game too early for this check ({:?})",
        t0.elapsed()
    );
    let rec = w.sup.journal().get(&sid).unwrap().unwrap();
    assert!(rec.is_live(), "the hand-off's exit ended it: {rec:?}");
    assert_eq!(rec.state, SessionState::WaitingWindow);
    let e = w
        .sup
        .start(&steam_plan(&w, &id, Script::hangs()), &w.io())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "max_gui_sessions: {e:?}");

    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::LauncherHandoff);
    assert_eq!(o.leaks, 0);
    assert!(
        o.elapsed_ms.0 >= 4000,
        "the session ended with the game: {o:?}"
    );
    let rec = w.sup.journal().get(&sid).unwrap().unwrap();
    assert!(rec.first_window_at_us.is_some(), "the game's window");
    assert!(pids_with(p.pfx.as_path(), "fakechild.exe").is_empty());
    assert!(live(client.pid), "the client outlives the game");
    assert_eq!(w.sup.server(&id), Some(server), "and so does its server");

    w.sup
        .stop(&id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let r = w.sup.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// A hand-off that shows a window of its own (`steam.exe` is the client's class) has not started
/// the game: the session stays live past its exit and ends with the game. Taking that window for
/// the game's ended the session with `LauncherHandoff` at the hand-off's exit
/// (`launch_steam_shared_prefix_standin_sik`, on any screen where the stand-in's window shows).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn applaunch_a_window_of_the_hand_off_is_not_the_games() {
    let w = World::new().await;
    let p = steam_prefix(&w, &w.sup).await;
    let id = p.meta.id.clone();
    let game = Script::new().window().sleep_ms(1500).exit(0);
    let client = start_client_with(
        &w,
        &w.sup,
        &id,
        Script::new().sleep_ms(4000).child(game).hang(),
    )
    .await;
    let plan = applaunch_plan(&w, &id, Script::new().window().sleep_ms(800).exit(0));
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    eventually("the hand-off exits", WAIT, || !live(started.pid)).await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    let rec = w.sup.journal().get(&sid).unwrap().unwrap();
    assert!(rec.is_live(), "the hand-off's exit ended it: {rec:?}");
    assert_eq!(rec.state, SessionState::WaitingWindow);
    assert!(rec.first_window_at_us.is_none(), "{rec:?}");

    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::LauncherHandoff);
    let rec = w.sup.journal().get(&sid).unwrap().unwrap();
    assert!(rec.first_window_at_us.is_some(), "the game's window");
    assert!(live(client.pid), "the client outlives the game");
    w.sup
        .stop(&id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let r = w.sup.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// The `first_window` deadline holds after the hand-off's exit: a client that never starts the
/// game, and a game-class process that never shows a window (stopped, as any session past the
/// deadline). The client stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn applaunch_without_a_game_ends_no_window_at_the_deadline() {
    let w = World::new().await;
    let p = steam_prefix(&w, &w.sup).await;
    let id = p.meta.id.clone();
    let client = start_client(&w, &w.sup, &id).await;
    let deadlines = Deadlines {
        first_window: Millis(1500),
        ..quick_deadlines()
    };

    // Nothing appears before the deadline.
    let mut plan = applaunch_plan(&w, &id, Script::new().exit(0));
    plan.deadlines = deadlines;
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::NoWindow);
    assert!(o.elapsed_ms.0 >= 1500, "{o:?}");
    assert!(live(client.pid));

    // A windowless game-class process (here from a second stand-in): followed, then stopped at
    // the deadline.
    let starter = start_client_with(
        &w,
        &w.sup,
        &id,
        Script::new()
            .child(Script::new().sleep_ms(120_000).exit(0))
            .hang(),
    )
    .await;
    eventually("the client starts it", WAIT, || {
        !pids_with(p.pfx.as_path(), "fakechild.exe").is_empty()
    })
    .await;
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::NoWindow);
    assert!(
        pids_with(p.pfx.as_path(), "fakechild.exe").is_empty(),
        "the windowless process is stopped"
    );
    assert!(live(client.pid) && live(starter.pid));

    w.sup
        .stop(&id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let r = w.sup.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// Stop on an `-applaunch` session: while it waits for the game it ends at once as
/// `StoppedByUser`. And the hand-off's image is the client's, so the graceful rung's `taskkill
/// /im steam.exe` would close the client: a hand-off that hangs is stopped by its pid alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn applaunch_stop_ends_the_session_and_spares_the_client() {
    let w = World::new().await;
    let p = steam_prefix(&w, &w.sup).await;
    let id = p.meta.id.clone();
    let client = start_client(&w, &w.sup, &id).await;

    let started = w
        .sup
        .start(&applaunch_plan(&w, &id, Script::new().exit(0)), &w.io())
        .await
        .unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    eventually("the hand-off exits", WAIT, || !live(started.pid)).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    w.sup
        .stop(
            &id,
            StopTarget::Session {
                session: sid.clone(),
            },
            StopMode::Graceful,
        )
        .await
        .unwrap();
    let o = tokio::time::timeout(Duration::from_secs(10), w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::StoppedByUser);
    assert!(live(client.pid));

    let started = w
        .sup
        .start(&applaunch_plan(&w, &id, Script::hangs()), &w.io())
        .await
        .unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    w.sup.stop_session(&sid, StopMode::Graceful).await.unwrap();
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::StoppedByUser);
    assert!(!live(started.pid));
    assert!(
        live(client.pid),
        "`taskkill /im steam.exe` closed the client"
    );

    w.sup
        .stop(&id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let r = w.sup.shutdown().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// A launcher that exits before the game's window (a Steam-prefix title's launcher, here a game
/// prefix's): the first window is still recorded, which is what lets the launch slot go.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_launchers_game_records_the_first_window_after_the_leader_exit() {
    let w = World::new().await;
    // `window` first: `FakeWindowsOs` reads the argv, and the launcher's holds its child's script
    // (as `child:window,…`, one token, so the launcher itself owns no window).
    let game = Script::new().window().sleep_ms(4000).exit(0);
    let plan = w.plan(
        Script::new().child(game).exit(0).program(),
        quick_deadlines(),
    );
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    let sid = w.sup.session_of(started.pid).unwrap();
    let held = tokio::time::timeout(
        Duration::from_secs(15),
        wtm_supervisor::steam::wait_first_window(
            Arc::new(w.sup.journal().clone()),
            &sid,
            Duration::from_secs(15),
        ),
    )
    .await
    .unwrap();
    assert_eq!(held, SlotRelease::FirstWindow);
    let o = tokio::time::timeout(WAIT, w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(o.outcome, Outcome::LauncherHandoff);
    let r = w.sup.drain().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}

/// A Steamworks title planned without the client (a recipe's `needs_steam_client = false`: no
/// `SteamNeeds`, and the planner's own `SteamAppId`, as for Red Eclipse 2) logs Steamworks' failed
/// init and plays on. The line is expected there, so an in-game quit is `CleanExit`, which takes a
/// last-good snapshot and lets `run` exit 0. The same line in a launch without that variable (a
/// DRM-free route) is still `SteamNotReady`, which reroutes the title (§7.6).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_title_planned_without_the_client_quits_clean_past_its_steamworks_line() {
    let w = World::new().await;
    let script = || {
        Script::new()
            .window()
            .print("[S_API FAIL] SteamAPI_Init() failed; SteamAPI_IsSteamRunning() failed.")
            .sleep_ms(300)
            .exit(0)
    };
    let run = |plan: LaunchPlan| {
        let w = &w;
        async move {
            let started = w.sup.start(&plan, &w.io()).await.unwrap();
            let sid = w.sup.session_of(started.pid).unwrap();
            tokio::time::timeout(WAIT, w.sup.wait(&sid))
                .await
                .unwrap()
                .unwrap()
        }
    };
    let mut without = w.plan(script().program(), quick_deadlines());
    without.game = Some(GameId::steam(967_460));
    let drm_free = without.clone();
    for k in ["SteamAppId", "SteamGameId"] {
        without.env.set(k, "967460", EnvSource::Steam).unwrap();
    }
    assert!(wtm_supervisor::steam::runs_without_the_client(&without));
    assert!(!wtm_supervisor::steam::runs_without_the_client(&drm_free));
    let o = run(without).await;
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 });
    let o = run(drm_free).await;
    assert_eq!(o.outcome, Outcome::SteamNotReady);
    let r = w.sup.drain().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
}
