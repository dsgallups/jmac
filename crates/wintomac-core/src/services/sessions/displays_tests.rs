//! The display step over fake Wine (T1; ARCHITECTURE §7.2 "Displays", fix/m45-display-change):
//! the composer ends an idle wineserver that lived across a change of the main display before a
//! launch or a warm uses it, restarts the Steam client for it at a Play (never at a warm, never
//! while a session runs there), ends a stale Steam-prefix server no client runs on at a warm
//! too, and leaves every other server alone.
//!
//! The world is `steam_tests`' (the product's services over fake Sikarugir), with the
//! supervisor's display source set by the test: no monitor is unplugged here.

use super::displays::{self, DisplayRefresh, Why};
use super::steam_tests::{
    Fx, alive, fx_built, play, process_with, real_server_locks, scanfix, steamworks_title, steps,
    validated, wait,
};
use super::warm::{Warmed, warm};
use super::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use wtm_model::{
    DosPath, EnvSet, InstalledPrefix, JobCx, Millis, NoticeCode, PrefixProcesses, ProcClass,
    ProcRef, ProcessSpec, Program, Qos, ReadyProbe, StartedProcess, SteamClientHost,
    SteamClientState, async_trait,
};
use wtm_supervisor::displays::{DisplaySource, ServerDisplayRecords, SetDisplays};
use wtm_supervisor::os::Sig;
use wtm_supervisor::{DevLockPolicy, Supervisor};
use wtm_testkit::fakes::{FakeSteamClientHost, RecordingSink};
use wtm_testkit::script::Script;

/// The built-in panel and an external monitor.
const BUILTIN: u32 = 1;
const EXTERNAL: u32 = 5;

/// A world that starts with the external monitor as the main display.
async fn fx_on_the_external(dev_lock: bool) -> (Fx, Arc<SetDisplays>) {
    let displays = Arc::new(SetDisplays::new(&[EXTERNAL, BUILTIN]));
    let source: Arc<dyn DisplaySource> = displays.clone();
    let host = FakeSteamClientHost::new(SteamClientState::Ready, true);
    (fx_built(host, true, dev_lock, Some(source)).await, displays)
}

/// A local game in a prefix of its own, its renderer validated (the warm is the full one).
async fn hello(f: &Fx) -> (GameId, PrefixId) {
    let games = f.dir.path().join("games");
    std::fs::create_dir_all(&games).unwrap();
    let exe = games.join("hello64.exe");
    std::fs::write(&exe, scanfix()).unwrap();
    let g = crate::services::library::game_add_local(
        &f.s,
        crate::api::AddLocalGame {
            exe: exe.display().to_string(),
            title: None,
        },
    )
    .await
    .unwrap();
    validated(&f.s, &g.id).await;
    let prefix = PrefixId::game("hello64", &f.rt.spec.artifact.sha8()).unwrap();
    (g.id, prefix)
}

fn notices(rec: &RecordingSink) -> usize {
    rec.events()
        .iter()
        .filter(
            |e| matches!(e, CoreEvent::Notice(n) if n.code == NoticeCode::SteamRestartForDisplays),
        )
        .count()
}

/// What the notices said (the message is the line the CLI prints).
fn notice_messages(rec: &RecordingSink) -> Vec<String> {
    rec.events()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Notice(n) if n.code == NoticeCode::SteamRestartForDisplays => {
                Some(n.message.clone())
            }
            _ => None,
        })
        .collect()
}

fn listen(s: &Services) -> Arc<RecordingSink> {
    let rec = RecordingSink::new();
    s.bus.add(rec.clone());
    rec
}

async fn served_by(s: &Services, id: &SessionId) -> ProcRef {
    journal(s)
        .get(id)
        .unwrap()
        .unwrap()
        .wineserver
        .expect("the session's wineserver")
}

/// The fix for a game's own prefix: the warm's server saw the main display unplugged, so the
/// Play ends it and runs on a new one. And its twin: with the same main display (another display
/// attached beside it) the Play keeps the warm's server, as it always did.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_play_ends_a_warm_server_that_lived_across_a_display_change() {
    let (f, displays) = fx_on_the_external(true).await;
    let s = &f.s;
    let (game, prefix) = hello(&f).await;
    let st = steps(s);
    let rec = listen(s);

    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::Prefix);
    let warm_server = f.sup.server(&prefix).expect("the warm server");
    // A display that is not main comes: the warm's server is right, and the Play keeps it.
    displays.set(&[EXTERNAL, BUILTIN, 9]);
    let id = compose(&st, &play(&game)).await.unwrap();
    assert_eq!(served_by(s, &id).await, warm_server);
    wait(s, id).await;

    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::Prefix);
    let warm_server = f.sup.server(&prefix).expect("the second warm's server");
    // The main display is unplugged.
    displays.set(&[BUILTIN]);
    let id = compose(&st, &play(&game)).await.unwrap();
    let served = served_by(s, &id).await;
    assert_ne!(served.pid, warm_server.pid, "the Play runs on a new server");
    assert!(!alive(warm_server), "the stale one is gone");
    let record = ServerDisplayRecords::at_data_root(&s.root.data)
        .get(&prefix, served)
        .expect("the new server's record");
    assert_eq!(record.at_start.unwrap().main(), Some(BUILTIN));
    wait(s, id).await;
    assert_eq!(notices(&rec), 0, "a game prefix's restart says nothing");
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// A warm (a page view) after the change leaves a server a game can use.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_warm_replaces_a_changed_idle_server() {
    let (f, displays) = fx_on_the_external(true).await;
    let (game, prefix) = hello(&f).await;
    let st = steps(&f.s);
    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::Prefix);
    let first = f.sup.server(&prefix).expect("the warm server");
    // The twin: a warm with nothing changed keeps it.
    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::Prefix);
    assert_eq!(f.sup.server(&prefix), Some(first));
    displays.set(&[BUILTIN]);
    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::Prefix);
    let second = f
        .sup
        .server(&prefix)
        .expect("a server after the second warm");
    assert_ne!(second.pid, first.pid);
    assert!(!alive(first));
    let args = SystemOs.process(second.pid).unwrap().unwrap().args;
    assert!(args.contains("-p30"), "{args}");
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// Nothing is restarted under a running game: the step defers, the warm answers `Busy`, the
/// session keeps its server and ends by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_changed_server_is_never_ended_while_a_session_runs() {
    let (f, displays) = fx_on_the_external(true).await;
    let s = &f.s;
    let (game, prefix) = hello(&f).await;
    let st = steps(s);
    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::Prefix);
    // The game runs until it is stopped.
    let p =
        wtm_prefix::layout::load(&wtm_prefix::layout::prefix_dir(&s.root.data, &prefix)).unwrap();
    std::fs::write(
        p.pfx.as_path().join(".fake-wine/script"),
        format!("hello64.exe {}\n", Script::new().window().hang().encode()),
    )
    .unwrap();
    let id = compose(&st, &play(&game)).await.unwrap();
    let server = served_by(s, &id).await;
    displays.set(&[BUILTIN]);
    assert_eq!(
        displays::refresh_game_prefix(s, &prefix).await,
        DisplayRefresh::Deferred(Why::SessionLive)
    );
    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::Busy);
    assert!(alive(server), "the running game keeps its server");
    assert!(journal(s).get(&id).unwrap().unwrap().is_live());
    session_stop(s, id.clone(), crate::api::StopModeDto::Force)
        .await
        .unwrap();
    let r = wait(s, id).await;
    assert!(
        r.outcome == Outcome::StoppedByUser,
        "its end is its own: {r:?}"
    );
    // Once it has ended the same step finds no session (its drain took the server with it).
    assert_eq!(
        displays::refresh_game_prefix(s, &prefix).await,
        DisplayRefresh::Fresh
    );
    let drained = f.sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// Two processes: `jmac game warm` with the external monitor as main, the unplug, then `jmac
/// run` in another process, which never saw the old displays. It measures from the record the
/// warm's process left, ends that server and runs on a new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_a_run_in_another_process_replaces_a_server_whose_displays_changed() {
    let (f, _displays) = fx_on_the_external(false).await;
    real_server_locks(&f);
    let (game, prefix) = hello(&f).await;
    assert_eq!(
        warm(&steps(&f.s), game.clone()).await.unwrap(),
        Warmed::Prefix
    );
    let warm_server = f.sup.server(&prefix).expect("the warm's server");

    let now: Arc<dyn DisplaySource> = Arc::new(SetDisplays::new(&[BUILTIN]));
    let (run_s, run_sup, _) = process_with(
        f.dir.path(),
        DevLockPolicy::None,
        Some(f.host.clone()),
        Some(now),
    );
    assert!(
        run_sup.server(&prefix).is_none(),
        "the run's process has not attached the prefix"
    );
    assert!(alive(warm_server), "still inside the warm's window");
    let id = compose(&steps(&run_s), &play(&game)).await.unwrap();
    let served = served_by(&run_s, &id).await;
    assert_ne!(served.pid, warm_server.pid);
    assert!(!alive(warm_server), "the warm's stale server was ended");
    wait(&run_s, id).await;
    let drained = run_sup.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained:?}");
}

/// The Windows client as a host whose state is its process: `steam.exe` (fake, Steam-class)
/// in the Steam prefix, started like `wtm-steam` starts it. Ready while it runs.
struct ProcessClient {
    sup: Supervisor,
    prefix: InstalledPrefix,
    rt: InstalledRuntime,
    dir: PathBuf,
    client: Mutex<Option<StartedProcess>>,
    starts: AtomicU32,
    /// Run once, during the next start, after the client's server is up: the monitor is
    /// unplugged while the client starts.
    during_start: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl ProcessClient {
    fn running(&self) -> Option<StartedProcess> {
        let c = self.client.lock().unwrap().clone()?;
        alive(ProcRef {
            pid: c.pid,
            start_time: c.start_time,
        })
        .then_some(c)
    }

    fn starts(&self) -> u32 {
        self.starts.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl SteamClientHost for ProcessClient {
    async fn state(&self) -> SteamClientState {
        match self.running() {
            Some(_) => SteamClientState::Ready,
            None => SteamClientState::Stopped,
        }
    }

    async fn ensure_ready(&self, _show_login: bool, _cx: &JobCx) -> Result<(), CoreError> {
        if self.running().is_some() {
            return Ok(());
        }
        let n = self.starts.fetch_add(1, Ordering::SeqCst);
        self.sup.attach(&self.prefix, &self.rt).await?;
        let spec = ProcessSpec {
            prefix: self.prefix.meta.id.clone(),
            program: Program {
                exe: DosPath::new(wtm_model::STEAM_EXE_DOS).unwrap(),
                args: Script::hangs().to_args(),
                cwd: None,
            },
            extra_env: EnvSet::new(),
            launch_model: wtm_model::LaunchModel::Plain,
            class: ProcClass::Steam,
            qos: Qos::UserInitiated,
            log: UnixPath::new(self.dir.join(format!("steam-client-{n}.log"))).unwrap(),
            ready: ReadyProbe::None,
            ready_deadline: Millis::from_secs(10),
        };
        let io = SessionIo {
            dir: UnixPath::new(self.dir.join(format!("client-{n}"))).unwrap(),
            events: Arc::new(wtm_model::NullSink),
            cancel: CancellationToken::new(),
        };
        let started = self.sup.spawn(spec, &io).await?;
        if let Some(f) = self.during_start.lock().unwrap().take() {
            f();
        }
        *self.client.lock().unwrap() = Some(started);
        Ok(())
    }
}

/// `f`'s world with the provisioned Steam prefix, a Steamworks title and [`ProcessClient`] as
/// its client host.
async fn steam_world(f: &Fx) -> (Services, Arc<ProcessClient>, GameId, PrefixId) {
    let game = steamworks_title(&f.s.root.data);
    let src = crate::services::prefix::steam_prefix_source(&f.s, &f.rt.spec.artifact.id, false)
        .await
        .unwrap();
    let cp = src.create(&JobCx::detached()).await.unwrap();
    let prefix = cp.prefix.meta.id.clone();
    let dir = f.dir.path().join("client");
    std::fs::create_dir_all(&dir).unwrap();
    let host = Arc::new(ProcessClient {
        sup: f.sup.clone(),
        prefix: cp.prefix.clone(),
        rt: f.rt.clone(),
        dir,
        client: Mutex::new(None),
        starts: AtomicU32::new(0),
        during_start: Mutex::new(None),
    });
    let s = Services {
        jobs: f.s.jobs.clone(),
        bus: f.s.bus.clone(),
        root: f.s.root.clone(),
        seams: f.s.seams.clone().with_steam_client(host.clone()),
    };
    (s, host, game, prefix)
}

/// The reported case, in the Steam prefix: the client's server was up while the main display
/// was unplugged. A Play with nothing changed keeps the client (the twin); a warm after the
/// change leaves it too (a page view never restarts Steam); the Play after the change restarts
/// it through the gate, says so once, and runs on the new server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_steam_play_restarts_a_client_whose_server_lived_across_a_display_change() {
    let (f, displays) = fx_on_the_external(true).await;
    let (s, host, game, prefix) = steam_world(&f).await;
    let st = steps(&s);
    let rec = listen(&s);

    // The first Play starts the client (the gate); nothing changed since.
    let id = compose(&st, &play(&game)).await.unwrap();
    let client_server = f.sup.server(&prefix).expect("the client's server");
    assert_eq!(served_by(&s, &id).await, client_server);
    wait(&s, id).await;
    assert_eq!((host.starts(), notices(&rec)), (1, 0));
    let id = compose(&st, &play(&game)).await.unwrap();
    assert_eq!(served_by(&s, &id).await, client_server);
    wait(&s, id).await;
    assert_eq!(
        (host.starts(), notices(&rec)),
        (1, 0),
        "kept: nothing changed"
    );

    // The main display is unplugged while the client is warm.
    displays.set(&[BUILTIN]);
    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::SteamClient);
    assert_eq!((host.starts(), notices(&rec)), (1, 0), "a warm leaves it");
    assert_eq!(f.sup.server(&prefix), Some(client_server));

    let id = compose(&st, &play(&game)).await.unwrap();
    let served = served_by(&s, &id).await;
    assert_ne!(
        served.pid, client_server.pid,
        "the game runs on a new server"
    );
    assert!(!alive(client_server));
    assert_eq!(host.starts(), 2, "the gate started the client again");
    assert_eq!(notices(&rec), 1, "and the user was told why, once");
    assert_eq!(
        notice_messages(&rec),
        [
            "The main display changed while Steam (Windows) was running: restarting Steam so the \
             game sees the current displays"
        ],
        "in one plain line: the CLI prints the message as it is"
    );
    wait(&s, id).await;
    // The next Play finds the new server fine.
    let id = compose(&st, &play(&game)).await.unwrap();
    assert_eq!(served_by(&s, &id).await, served);
    wait(&s, id).await;
    assert_eq!((host.starts(), notices(&rec)), (2, 1));
    f.sup.shutdown().await.unwrap();
}

/// The client quit (or was stopped as idle) and its server lingers across the change. A warm's
/// gate is about to start the client, so the warm ends that server first: the client comes up
/// on a new one, and the Play that follows restarts nothing and says nothing. Without it the
/// warm would start the client on the stale server and that Play would restart it at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_steam_a_warm_ends_a_changed_server_no_client_runs_on() {
    let (f, displays) = fx_on_the_external(true).await;
    let (s, host, game, prefix) = steam_world(&f).await;
    let st = steps(&s);
    let rec = listen(&s);
    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::SteamClient);
    let first = f.sup.server(&prefix).expect("the client's server");
    assert_eq!(host.starts(), 1);

    // The client is gone; its server lingers.
    let client = host.running().expect("the client runs");
    SystemOs.signal_group(client.pid, Sig::Kill);
    SystemOs.signal(client.pid, Sig::Kill);
    let t0 = std::time::Instant::now();
    while host.running().is_some() {
        assert!(t0.elapsed() < Duration::from_secs(20), "the client ends");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(alive(first), "its server lingers");
    // The twin: with the displays as they were, a warm starts the client on that server.
    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::SteamClient);
    assert_eq!(f.sup.server(&prefix), Some(first));
    assert_eq!(host.starts(), 2);
    let client = host.running().expect("the client runs again");
    SystemOs.signal_group(client.pid, Sig::Kill);
    SystemOs.signal(client.pid, Sig::Kill);
    let t0 = std::time::Instant::now();
    while host.running().is_some() {
        assert!(t0.elapsed() < Duration::from_secs(20), "the client ends");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(alive(first), "its server lingers again");

    // The main display is unplugged, then a page view.
    displays.set(&[BUILTIN]);
    assert_eq!(warm(&st, game.clone()).await.unwrap(), Warmed::SteamClient);
    let second = f.sup.server(&prefix).expect("the warm's server");
    assert_ne!(second.pid, first.pid, "the client came up on a new server");
    assert!(!alive(first), "the stale one was ended");
    assert_eq!(
        (host.starts(), notices(&rec)),
        (3, 0),
        "and nothing is said"
    );

    // The Play finds the client on a server that is right.
    let id = compose(&st, &play(&game)).await.unwrap();
    assert_eq!(served_by(&s, &id).await, second);
    wait(&s, id).await;
    assert_eq!((host.starts(), notices(&rec)), (3, 0));
    f.sup.shutdown().await.unwrap();
}

/// While a game runs in the Steam prefix the client is never restarted; the first launch after
/// that session has ended handles it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_steam_a_changed_client_is_handled_after_its_last_session_ends() {
    let (f, displays) = fx_on_the_external(true).await;
    let (s, host, game, prefix) = steam_world(&f).await;
    let st = steps(&s);
    let rec = listen(&s);
    // The game runs until it is stopped.
    std::fs::create_dir_all(host.prefix.pfx.as_path().join(".fake-wine")).unwrap();
    std::fs::write(
        host.prefix.pfx.as_path().join(".fake-wine/script"),
        format!("crashtest.exe {}\n", Script::new().window().hang().encode()),
    )
    .unwrap();
    let id = compose(&st, &play(&game)).await.unwrap();
    let client_server = served_by(&s, &id).await;
    displays.set(&[BUILTIN]);

    // A second launch's step while the first game runs: nothing is stopped or said.
    let plan = st.plan(&play(&game), &None).await.unwrap().plan;
    assert_eq!(plan.prefix, prefix);
    let mut pass = crate::services::steam::manage::DisplayPass::new(&s.root.data);
    assert_eq!(
        displays::before_launch(&s, &plan, &mut pass).await,
        DisplayRefresh::Deferred(Why::SessionLive)
    );
    drop(pass);
    assert!(alive(client_server) && host.running().is_some());
    assert_eq!((host.starts(), notices(&rec)), (1, 0));

    session_stop(&s, id.clone(), crate::api::StopModeDto::Force)
        .await
        .unwrap();
    wait(&s, id).await;
    assert!(alive(client_server), "a session's end keeps the client");

    // The next Play: the prefix is idle now.
    std::fs::remove_file(host.prefix.pfx.as_path().join(".fake-wine/script")).unwrap();
    let id = compose(&st, &play(&game)).await.unwrap();
    assert_ne!(served_by(&s, &id).await.pid, client_server.pid);
    assert!(!alive(client_server));
    assert_eq!((host.starts(), notices(&rec)), (2, 1));
    wait(&s, id).await;
    f.sup.shutdown().await.unwrap();
}

/// The session of 17:09 on 2026-11-28: the monitor was unplugged while the Steam client was
/// starting (6.5 s after its server). The server's baseline is from before its start, so the
/// launch's look after the gate finds it stale and restarts the client once more, in the same
/// launch; the server the game then runs on started under the displays as they are.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_steam_a_display_change_during_the_clients_start_up_counts() {
    let (f, displays) = fx_on_the_external(true).await;
    let (s, host, game, prefix) = steam_world(&f).await;
    let st = steps(&s);
    let rec = listen(&s);
    let d = displays.clone();
    *host.during_start.lock().unwrap() = Some(Box::new(move || d.set(&[BUILTIN])));

    let id = compose(&st, &play(&game)).await.unwrap();
    assert_eq!(host.starts(), 2, "started, found stale, started again");
    assert_eq!(notices(&rec), 1);
    let served = served_by(&s, &id).await;
    let record = ServerDisplayRecords::at_data_root(&s.root.data)
        .get(&prefix, served)
        .expect("the server's record");
    assert_eq!(record.at_start.unwrap().main(), Some(BUILTIN));
    wait(&s, id).await;
    f.sup.shutdown().await.unwrap();
}
