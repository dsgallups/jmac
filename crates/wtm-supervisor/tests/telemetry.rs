//! T1 for what a session measures (WP-4.2; M4 contracts A1, A2; CCR-3.6-4) over fake Wine, with an
//! [`Os`] that scripts what fake Wine cannot show: where its window is, LaunchServices' identity,
//! gamepolicyd's status and log, the displays, the frontmost app and the overlay DLL.
//!
//! - a window on a Space that is not shown (another app's full-screen Space is) is the first
//!   window and gets the activation; Wine's 500x500 placeholder alone is no window, and neither
//!   is a hidden window with the desktop shown;
//! - `NoWindow` waits for a window probe that started past the deadline;
//! - the supervisor opens the process's WindowServer connection when it attaches the prefix, so
//!   a short program's window is the first window although that connection took 3 s;
//! - the first window never waits for a frontmost query (a fresh process's process-manager
//!   check-in, Q8b run 1), and the supervisor makes that check-in when it attaches the prefix, so
//!   a short program's frontmost stage is seen although the check-in took 3 s;
//! - every Game Mode edge is an event and a running state, the outcome keeps the best, and the
//!   notify key's posts are probed at once; a stopping session never runs again;
//! - a 240-frame session identified at +1.7 s does not end `not_eligible` ("Attended run 2 fixes"
//!   item 3, kickoff WP-4.2 task 5);
//! - the steady state and the engage hitch from the HUD's frames;
//! - the fullscreen and frontmost stages;
//! - the overlay diagnostic of a Steam title;
//! - gamepolicyd's log raises a short session's Game Mode.

mod common;

use common::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wtm_model::*;
use wtm_supervisor::os::{
    AppIdentity, ChildProcess, GameModeStatus, GameModeWatch, Os, ProcInfo, Rect, Sig,
    SpawnRequest, SystemOs, WindowInfo,
};
use wtm_supervisor::{Activator, Timings};
use wtm_testkit::fakes::RecordingSink;
use wtm_testkit::script::Script;

const BUNDLE_ID: &str = "io.github.dsgallups.wintomac.test.telemetry";

/// The script of one world (times from [`Scripted::begin`]).
#[derive(Default)]
struct Plot {
    /// LaunchServices names the shim's pid by its bundle id from then on.
    identify_after: Option<Duration>,
    /// gamepolicyd's status from each time on (`Off` before the first).
    statuses: Vec<(Duration, GameModeStatus)>,
    /// The program's window is off screen: on a Space that is not shown when `fullscreen_app`
    /// is set, hidden otherwise.
    offscreen: bool,
    /// Another app's full-screen window fills the first display (its full-screen Space is shown).
    fullscreen_app: bool,
    /// The program's window size (640x480 by default).
    size: Option<(i32, i32)>,
    /// The first window list after the start ([`Scripted::begin`]) takes this long: a slow
    /// answer, such as one that waits behind a WindowServer connection that is still opening.
    first_list_delay: Option<Duration>,
    /// This process's WindowServer connection: the first window list of all (whoever makes it)
    /// opens it, and every list waits until it is open, this long after that first list.
    connection: Option<Duration>,
    /// This process's process-manager check-in: the first frontmost query of all (whoever makes
    /// it) makes it, and every query waits until it is done, this long after that first query.
    check_in: Option<Duration>,
    displays: Vec<Rect>,
    /// The program is the frontmost app from then on.
    frontmost_after: Option<Duration>,
    /// The program maps this file (the overlay DLL).
    maps: Option<PathBuf>,
    /// gamepolicyd's log says: found the pid, frontmost grant, on.
    log_on: bool,
    /// A notify registration is given (its posts follow the status changes).
    notify: bool,
    /// The SIGTERM rung's group signal waits this long before it is sent (a game that takes its
    /// time to close).
    term_delay: Option<Duration>,
}

struct Scripted {
    root: PathBuf,
    t0: Mutex<Instant>,
    s: Plot,
    /// [`Scripted::begin`] has run.
    begun: AtomicBool,
    /// A window list after the start has been made (the one [`Plot::first_list_delay`] slows).
    listed: AtomicBool,
    /// Window lists made so far.
    lists: AtomicUsize,
    /// When the WindowServer connection is open ([`Plot::connection`]).
    connected: OnceLock<Instant>,
    /// When the process-manager check-in is done ([`Plot::check_in`]).
    checked_in: OnceLock<Instant>,
    log_asked: AtomicBool,
    /// The pid the Game Mode probe asked LaunchServices about (the shim's).
    probed: Mutex<Option<i32>>,
    /// gamepolicyd says `Off` from now on (the game's window is going).
    gone: AtomicBool,
}

impl Scripted {
    fn new(root: &Path, s: Plot) -> Arc<Scripted> {
        Arc::new(Scripted {
            root: root.to_path_buf(),
            t0: Mutex::new(Instant::now()),
            s,
            begun: AtomicBool::new(false),
            listed: AtomicBool::new(false),
            lists: AtomicUsize::new(0),
            connected: OnceLock::new(),
            checked_in: OnceLock::new(),
            log_asked: AtomicBool::new(false),
            probed: Mutex::new(None),
            gone: AtomicBool::new(false),
        })
    }

    /// The script's clock starts now (right before the start).
    fn begin(&self) {
        *self.t0.lock().unwrap() = Instant::now();
        self.begun.store(true, Ordering::SeqCst);
    }

    /// Waits until the supervisor's WindowServer warm-up (at the world's attach) has made its
    /// list, so that [`Plot::first_list_delay`] slows a session's probe and never the warm-up.
    async fn warmed(&self) {
        eventually(
            "the supervisor's WindowServer warm-up",
            Duration::from_secs(10),
            || self.lists.load(Ordering::SeqCst) >= 1,
        )
        .await;
    }

    fn since(&self) -> Duration {
        self.t0.lock().unwrap().elapsed()
    }

    fn status_now(&self) -> GameModeStatus {
        if self.gone.load(Ordering::SeqCst) {
            return GameModeStatus::Off;
        }
        let at = self.since();
        self.s
            .statuses
            .iter()
            .rev()
            .find(|(t, _)| at >= *t)
            .map_or(GameModeStatus::Off, |(_, st)| *st)
    }

    /// This world's fake-wine processes (their argv names the world's root).
    fn programs(&self) -> Vec<ProcInfo> {
        let root = self.root.display().to_string();
        SystemOs
            .processes()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| !p.zombie && p.args.contains(&root) && p.args.contains("--fake "))
            .collect()
    }

    fn leader(&self) -> Option<i32> {
        self.programs().first().map(|p| p.pid)
    }

    fn list(&self) -> Vec<WindowInfo> {
        let (width, height) = self.s.size.unwrap_or((640, 480));
        let mut v: Vec<WindowInfo> = self
            .programs()
            .into_iter()
            .filter(|p| fake_window(&p.args))
            .map(|p| WindowInfo {
                pid: p.pid,
                layer: 0,
                x: 0,
                y: 0,
                width,
                height,
                on_screen: !self.s.offscreen,
            })
            .collect();
        if self.s.fullscreen_app {
            // This test process stands in for the app whose full-screen Space is shown.
            let f = self.displays()[0];
            v.push(WindowInfo {
                pid: i32::try_from(std::process::id()).unwrap_or(0),
                layer: 0,
                x: f.x,
                y: f.y,
                width: f.width,
                height: f.height,
                on_screen: true,
            });
        }
        v
    }

    /// The scripted displays (one 1728x1117 display by default).
    fn displays(&self) -> Vec<Rect> {
        if self.s.displays.is_empty() {
            vec![Rect {
                x: 0,
                y: 0,
                width: 1728,
                height: 1117,
            }]
        } else {
            self.s.displays.clone()
        }
    }
}

struct Watch {
    os: Arc<Scripted>,
    last: Option<GameModeStatus>,
}

impl GameModeWatch for Watch {
    fn changed(&mut self) -> bool {
        let now = self.os.status_now();
        let changed = self.last != Some(now);
        self.last = Some(now);
        changed
    }
}

/// [`Os`] for an `Arc<Scripted>` (the trait object and the test share it).
struct ScriptOs(Arc<Scripted>);

impl Os for ScriptOs {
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
        if let (Some(file), Some(leader)) = (&self.0.s.maps, self.0.leader())
            && pids.contains(&leader)
        {
            maps.push((leader, file.clone()));
        }
        Ok(maps)
    }
    fn signal(&self, pid: i32, sig: Sig) -> bool {
        SystemOs.signal(pid, sig)
    }
    fn signal_group(&self, pgid: i32, sig: Sig) -> bool {
        if let (Some(d), Sig::Term) = (self.0.s.term_delay, sig) {
            std::thread::sleep(d);
        }
        SystemOs.signal_group(pgid, sig)
    }
    fn alive(&self, pid: i32) -> bool {
        SystemOs.alive(pid)
    }
    fn windows(&self) -> std::io::Result<Vec<WindowInfo>> {
        Ok(self.0.list().into_iter().filter(|w| w.on_screen).collect())
    }
    fn all_windows(&self) -> std::io::Result<Vec<WindowInfo>> {
        // Read before the count: a list counted before the start (`warmed`) is never slowed.
        let after_start = self.0.begun.load(Ordering::SeqCst);
        self.0.lists.fetch_add(1, Ordering::SeqCst);
        if let Some(d) = self.0.s.connection {
            let open = *self.0.connected.get_or_init(|| Instant::now() + d);
            std::thread::sleep(open.saturating_duration_since(Instant::now()));
        }
        if let Some(d) = self.0.s.first_list_delay
            && after_start
            && !self.0.listed.swap(true, Ordering::SeqCst)
        {
            std::thread::sleep(d);
        }
        Ok(self.0.list())
    }
    fn display_frames(&self) -> Vec<Rect> {
        if self.0.s.fullscreen_app {
            self.0.displays()
        } else {
            self.0.s.displays.clone()
        }
    }
    fn screen_locked(&self) -> Option<bool> {
        Some(false)
    }
    fn frontmost_pid(&self) -> Option<i32> {
        if let Some(d) = self.0.s.check_in {
            let done = *self.0.checked_in.get_or_init(|| Instant::now() + d);
            std::thread::sleep(done.saturating_duration_since(Instant::now()));
        }
        let after = self.0.s.frontmost_after?;
        if self.0.since() < after {
            return None;
        }
        self.0.leader()
    }
    fn bundle_id(&self, pid: i32) -> Option<String> {
        *self.0.probed.lock().unwrap() = Some(pid);
        let after = self.0.s.identify_after?;
        (self.0.since() >= after).then(|| BUNDLE_ID.to_owned())
    }
    fn app_identity(&self, pid: i32) -> Option<AppIdentity> {
        Some(AppIdentity {
            bundle_id: self.bundle_id(pid),
            name: None,
        })
    }
    fn game_mode_status(&self) -> Option<GameModeStatus> {
        Some(self.0.status_now())
    }
    fn game_mode_watch(&self) -> Option<Box<dyn GameModeWatch>> {
        self.0.s.notify.then(|| {
            Box::new(Watch {
                os: self.0.clone(),
                last: None,
            }) as Box<dyn GameModeWatch>
        })
    }
    fn game_mode_log(&self, _last: Duration) -> Option<String> {
        self.0.log_asked.store(true, Ordering::SeqCst);
        if !self.0.s.log_on {
            return None;
        }
        // Read at the leader's exit: the pid the probes asked about.
        let pid = self.0.probed.lock().unwrap().unwrap_or(0);
        Some(format!(
            "2026-11-09 10:00:00.001 Df gamepolicyd[762:1] [com.apple.gamepolicyd:Common] Found game GameProcess(Optional(\"telemetry\"), pid={pid}, euid=501, labelReason=infoPlist)\n\
             2026-11-09 10:00:00.002 Df gamepolicyd[762:1] [com.apple.gamepolicyd:Policy] Acquired assertion: <GPAssertion> <GPTarget euid=501 pid={pid} name=telemetry> attributes=[FullScreenGrant, FrontmostGrant]\n\
             2026-11-09 10:00:00.003 Df gamepolicyd[762:1] [com.apple.gamepolicyd:Common] Game mode status is now on.\n\
             2026-11-09 10:00:01.000 Df gamepolicyd[762:1] [com.apple.gamepolicyd:Common] Game mode status is now off.\n"
        ))
    }
    fn server_lock_owner(&self, lock_file: &Path) -> Option<i32> {
        SystemOs.server_lock_owner(lock_file)
    }
}

/// A world whose supervisor sees the script `s` (and `tweak`'s config).
async fn world(
    s: Plot,
    timings: Timings,
    tweak: impl FnOnce(wtm_supervisor::SupervisorConfig) -> wtm_supervisor::SupervisorConfig,
) -> (World, Arc<Scripted>) {
    let dir = tempfile::tempdir().unwrap();
    let os = Scripted::new(dir.path(), s);
    let w = World::with_os_in(dir, timings, tweak, Arc::new(ScriptOs(os.clone()))).await;
    (w, os)
}

/// A shim bundle whose executable is fake Wine, with [`BUNDLE_ID`]. The executable is a link to
/// the built `fake-wine`, not a copy: a copy is a new binary, whose first exec waits for its
/// Gatekeeper scan (seconds behind other builds' new binaries, contract-changes "M3 overnight:
/// shim-identity" §8), long enough for the prefix's 3 s server linger to run out before the
/// client registers.
fn fake_shim(root: &Path) -> PathBuf {
    let b = root.join("shims/telemetry.app");
    let macos = b.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).unwrap();
    std::os::unix::fs::symlink(bins().wine, macos.join("telemetry")).unwrap();
    std::fs::write(
        b.join("Contents/Info.plist"),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n\
             <key>CFBundleExecutable</key><string>telemetry</string>\n\
             <key>CFBundleIdentifier</key><string>{BUNDLE_ID}</string>\n</dict></plist>\n"
        ),
    )
    .unwrap();
    b
}

/// `program` in the world's prefix through the fake shim.
fn shim_plan(w: &World, program: Program, deadlines: Deadlines) -> LaunchPlan {
    let mut plan = w.plan(program, deadlines);
    plan.launch_model = LaunchModel::DirectShim {
        bundle: UnixPath::new(fake_shim(w.root())).unwrap(),
    };
    plan
}

/// Starts `plan`, waits for its outcome (bounded) and checks the drain.
async fn run(
    w: &World,
    os: &Scripted,
    plan: &LaunchPlan,
    sink: Arc<RecordingSink>,
) -> OutcomeRecord {
    os.begin();
    let p = w.sup.start(plan, &w.io_with(sink)).await.unwrap();
    let id = w.sup.session_of(p.pid).unwrap();
    let o = tokio::time::timeout(Duration::from_secs(90), w.sup.wait(&id))
        .await
        .expect("the session ended in time")
        .unwrap();
    let r = w.sup.drain().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
    o
}

fn session_dir(w: &World, o: &OutcomeRecord) -> PathBuf {
    w.sup
        .sessions()
        .into_iter()
        .find(|r| r.id == o.session)
        .map(|r| r.dir.as_path().to_path_buf())
        .unwrap_or_else(|| {
            // Ended: the journal has it.
            use wtm_supervisor::SessionJournal as _;
            wtm_supervisor::FileJournal::at_data_root(&w.root().join("data"))
                .get(&o.session)
                .unwrap()
                .unwrap()
                .dir
                .as_path()
                .to_path_buf()
        })
}

fn deadlines(first_window_ms: u64) -> Deadlines {
    Deadlines {
        first_window: Millis(first_window_ms),
        ..quick_deadlines()
    }
}

fn game_modes(sink: &RecordingSink, id: &SessionId) -> Vec<GameModeState> {
    sink.events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::Session(SessionEvent::GameMode { session, game_mode }) if &session == id => {
                Some(game_mode)
            }
            _ => None,
        })
        .collect()
}

/// CCR-3.6-4: another app's full-screen Space is shown, and the program's window opens on the
/// desktop Space, which is not. It is the first window (no `NoWindow` at the deadline), and the
/// activation goes to the leader.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_window_on_a_hidden_space_is_the_first_window() {
    let activated: Arc<Mutex<Vec<i32>>> = Arc::default();
    let a = activated.clone();
    let activator: Activator = Arc::new(move |pid| {
        a.lock().unwrap().push(pid);
        true
    });
    let (w, os) = world(
        Plot {
            offscreen: true,
            fullscreen_app: true,
            ..Plot::default()
        },
        fast_timings(),
        |c| c.with_activator(activator),
    )
    .await;
    let plan = w.plan(
        Script::new().window().sleep_ms(3_000).exit(0).program(),
        deadlines(1_500),
    );
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "{o:?}");
    let first = o.metrics.first_window_ms.expect("a first window").0;
    assert!(first < 10_000, "first window at {first} ms");
    let act = activated.lock().unwrap().clone();
    assert_eq!(act.len(), 1, "the activator ran once: {act:?}");
}

/// A window the program created hidden, at its own size, with the desktop Space shown (a
/// renderer that stalls before `ShowWindow`) is no window: the deadline ends the session as
/// `NoWindow`, so the self-healing loop can move on (review of WP-4.2).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_hidden_window_with_the_desktop_shown_is_no_window() {
    let (w, os) = world(
        Plot {
            offscreen: true,
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    let plan = w.plan(Script::new().window().hang().program(), deadlines(1_000));
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert_eq!(o.outcome, Outcome::NoWindow, "{o:?}");
    assert!(o.metrics.first_window_ms.is_none());
}

/// Wine's 500x500 placeholder, off screen under another app's full-screen Space, is no window:
/// the deadline ends the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_wines_placeholder_alone_is_no_window() {
    let (w, os) = world(
        Plot {
            offscreen: true,
            fullscreen_app: true,
            size: Some((500, 500)),
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    let plan = w.plan(Script::new().window().hang().program(), deadlines(1_000));
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert_eq!(o.outcome, Outcome::NoWindow, "{o:?}");
    assert!(o.metrics.first_window_ms.is_none());
}

/// The session's first window list takes 4 s (behind a WindowServer connection still opening
/// under load) past a 1 s deadline: the session waits for an answer from past the deadline, and
/// the window is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_no_window_waits_for_a_probe_that_answered() {
    let (w, os) = world(
        Plot {
            first_list_delay: Some(Duration::from_secs(4)),
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    os.warmed().await;
    let plan = w.plan(
        Script::new().window().sleep_ms(6_000).exit(0).program(),
        deadlines(1_000),
    );
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "{o:?}");
    let first = o
        .metrics
        .first_window_ms
        .expect("the slow probe's window")
        .0;
    assert!(
        first >= 3_900,
        "the window came with the slow answer: {first} ms"
    );
}

/// Without a window, the slow first answer does not end the session either; the next probe,
/// started past the deadline, does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_no_window_after_a_slow_first_probe() {
    let (w, os) = world(
        Plot {
            first_list_delay: Some(Duration::from_secs(3)),
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    os.warmed().await;
    let plan = w.plan(Script::new().hang().program(), deadlines(1_000));
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert_eq!(o.outcome, Outcome::NoWindow, "{o:?}");
    assert!(
        o.elapsed_ms.0 >= 2_900,
        "classified at {} ms, before the slow probe answered",
        o.elapsed_ms.0
    );
}

/// This process's first window list opens its WindowServer connection, which takes 3 s (test
/// processes under load took 2.7-33 s in M3, contract-changes "M3 overnight: shim-identity"), and
/// the program's window lives for 1.5 s. The supervisor opens that connection when it attaches
/// the prefix, on a thread of its own (here at the world's construction, 3.5 s before the start),
/// so the session's first probe answers at once and the window is the first window. Without the
/// warm-up, the session's own first probe opens the connection and answers after the leader has
/// exited, and the session ends with no first window.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_the_window_server_connection_is_open_before_the_first_session() {
    let (w, os) = world(
        Plot {
            connection: Some(Duration::from_secs(3)),
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(3_500)).await;
    let plan = w.plan(
        Script::new().window().sleep_ms(1_500).exit(0).program(),
        quick_deadlines(),
    );
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "{o:?}");
    assert!(
        o.metrics.first_window_ms.is_some(),
        "no first window: the session's probe paid the connection: {o:?}"
    );
}

/// Q8b run 1 (`native_feel_shader_cache_sik`: `clean_exit` at 4.25 s with no `first_window_ms`):
/// the probe that found the window also asked for the frontmost app, and that query was the test
/// process's first, which waits for its process-manager check-in (2.3 s there, after a 0.48 s
/// WindowServer connection). The answer came after the leader's exit. Here the check-in takes
/// 5 s from the supervisor's own query at the world's attach, the session starts at once, and
/// the program, frontmost from the start, keeps its window for 1.5 s. The probe that finds the
/// window answers with it alone, so the window is the first window. With the stage facts in that
/// answer, it waits for the check-in and comes after the exit: no first window.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_the_first_window_does_not_wait_for_a_frontmost_query() {
    let (w, os) = world(
        Plot {
            check_in: Some(Duration::from_secs(5)),
            frontmost_after: Some(Duration::ZERO),
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    let plan = w.plan(
        Script::new().window().sleep_ms(1_500).exit(0).program(),
        quick_deadlines(),
    );
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "{o:?}");
    assert!(
        o.metrics.first_window_ms.is_some(),
        "no first window: the window's answer waited for the frontmost query: {o:?}"
    );
}

/// The supervisor also makes the process-manager check-in when it attaches the prefix (here at
/// the world's construction, 3.5 s before the start), so the stage probe's frontmost query
/// answers at once: a program frontmost from the start, with a 1.5 s window, gets its frontmost
/// stage and an activation (frontmost seen no earlier than the window, so not missing). Without
/// that query in the warm-up, the stage probe's query is the first, waits the 3 s check-in and
/// answers after the exit: no frontmost stage.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_the_frontmost_query_is_checked_in_before_the_first_session() {
    let (w, os) = world(
        Plot {
            check_in: Some(Duration::from_secs(3)),
            frontmost_after: Some(Duration::ZERO),
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(3_500)).await;
    let plan = w.plan(
        Script::new().window().sleep_ms(1_500).exit(0).program(),
        quick_deadlines(),
    );
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "{o:?}");
    let m = &o.metrics;
    let first = m.first_window_ms.expect("first window").0;
    let front = m
        .frontmost_ms
        .expect("no frontmost stage: the stage probe paid the check-in")
        .0;
    assert!(front >= first, "{m:?}");
    assert!(m.activation_ms.is_some(), "{m:?}");
}

/// A2: identified, on, paused, on: each change is an event and a running state, the outcome keeps
/// `on`, and `game_mode_on_ms` is the first `on` edge. The timed probe is slow after the
/// identification (60 s), so the edges after it come from the notify key's posts. (The first
/// timed probe comes 1.5 s into the watch, after the spawn; the statuses start well after it, so
/// a slow spawn under load still sees `identified` first.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_game_mode_edges_reach_the_bus_the_state_and_the_outcome() {
    let ms = Duration::from_millis;
    let (w, os) = world(
        Plot {
            identify_after: Some(ms(300)),
            statuses: vec![
                (ms(5_000), GameModeStatus::On),
                (ms(6_000), GameModeStatus::Paused),
                (ms(7_000), GameModeStatus::On),
            ],
            frontmost_after: Some(ms(0)),
            notify: true,
            ..Plot::default()
        },
        Timings {
            game_mode_poll: Duration::from_secs(60),
            ..fast_timings()
        },
        |c| c,
    )
    .await;
    let sink = RecordingSink::new();
    let plan = shim_plan(
        &w,
        Script::new().window().sleep_ms(8_500).exit(0).program(),
        quick_deadlines(),
    );
    let o = run(&w, &os, &plan, sink.clone()).await;
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "{o:?}");
    assert_eq!(
        game_modes(&sink, &o.session),
        [
            GameModeState::Identified,
            GameModeState::On,
            GameModeState::Paused,
            GameModeState::On
        ]
    );
    assert_eq!(o.game_mode, GameModeState::On, "the best state");
    let on = o.metrics.game_mode_on_ms.expect("the first on edge").0;
    assert!((4_900..6_000).contains(&on), "on at {on} ms");
    // The running state followed the edges once the window was up.
    let running: Vec<GameModeState> = sink
        .events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::Session(SessionEvent::State {
                session,
                state: SessionState::Running { game_mode },
                ..
            }) if session == o.session => Some(game_mode),
            _ => None,
        })
        .collect();
    assert!(
        running
            .windows(2)
            .any(|p| p == [GameModeState::On, GameModeState::Paused]),
        "{running:?}"
    );
    let timeline = std::fs::read_to_string(session_dir(&w, &o).join("game_mode.csv")).unwrap();
    assert_eq!(timeline.lines().next(), Some("t_ms,state"));
    assert_eq!(
        timeline
            .lines()
            .skip(1)
            .map(|l| l.split(',').nth(1).unwrap().to_owned())
            .collect::<Vec<_>>(),
        ["identified", "on", "paused", "on"]
    );
    // An `on` session needs no log reading.
    assert!(!os.log_asked.load(Ordering::SeqCst));
}

/// Kickoff WP-4.2 task 5: a 240-frame session (4 s at 60 fps) that LaunchServices names only at
/// +1.7 s is `identified`, never `not_eligible` (the old 1.5 s + 5 s probes missed it).
/// A stopping session stays `Stopping`: Game Mode's edges while its window goes (gamepolicyd
/// posts `off` once the stop is under way) are events, never a running state again (review of
/// WP-4.2: the app's Play button went from "Stopping…" back to "Stop").
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_stopping_session_never_runs_again() {
    use wtm_supervisor::SessionJournal as _;
    let ms = Duration::from_millis;
    let (w, os) = world(
        Plot {
            identify_after: Some(ms(300)),
            statuses: vec![(ms(1_000), GameModeStatus::On)],
            frontmost_after: Some(ms(0)),
            notify: true,
            term_delay: Some(ms(1_500)),
            ..Plot::default()
        },
        Timings {
            game_mode_poll: Duration::from_secs(60),
            ..fast_timings()
        },
        |c| c,
    )
    .await;
    let sink = RecordingSink::new();
    let plan = shim_plan(
        &w,
        Script::new().window().hang().program(),
        quick_deadlines(),
    );
    os.begin();
    let p = w.sup.start(&plan, &w.io_with(sink.clone())).await.unwrap();
    let id = w.sup.session_of(p.pid).unwrap();
    eventually("running with Game Mode on", Duration::from_secs(20), || {
        w.sup.journal().get(&id).ok().flatten().is_some_and(|r| {
            r.state
                == SessionState::Running {
                    game_mode: GameModeState::On,
                }
        })
    })
    .await;
    // The stop's SIGTERM waits 1.5 s; gamepolicyd says off at once, and its post is probed then.
    os.gone.store(true, Ordering::SeqCst);
    w.sup.stop_session(&id, StopMode::Terminate).await.unwrap();
    let o = tokio::time::timeout(Duration::from_secs(30), w.sup.wait(&id))
        .await
        .expect("the session ended in time")
        .unwrap();
    assert_eq!(o.outcome, Outcome::StoppedByUser, "{o:?}");
    let r = w.sup.drain().await.unwrap();
    assert!(r.is_clean(), "{r:?}");
    // The off edge came while it stopped (so the case reaches the rule)...
    assert_eq!(
        game_modes(&sink, &id).last(),
        Some(&GameModeState::Identified),
        "{:?}",
        game_modes(&sink, &id)
    );
    // ...and no running state followed `Stopping`.
    let states: Vec<SessionState> = sink
        .events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::Session(SessionEvent::State { session, state, .. }) if session == id => {
                Some(state)
            }
            _ => None,
        })
        .collect();
    let stopping = states
        .iter()
        .position(|s| *s == SessionState::Stopping)
        .expect("a Stopping state");
    assert!(
        !states[stopping..]
            .iter()
            .any(|s| matches!(s, SessionState::Running { .. })),
        "{states:?}"
    );
    assert_eq!(o.game_mode, GameModeState::On, "the best state is kept");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_a_240_frame_session_identified_at_1_7_s_is_not_not_eligible() {
    let (w, os) = world(
        Plot {
            identify_after: Some(Duration::from_millis(1_700)),
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    let plan = shim_plan(
        &w,
        Script::new()
            .window()
            .hud(240)
            .sleep_ms(4_000)
            .exit(0)
            .program(),
        quick_deadlines(),
    );
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "{o:?}");
    assert_eq!(o.game_mode, GameModeState::Identified, "{o:?}");
    assert!(o.metrics.hud_frames.is_some(), "{:?}", o.metrics);
    // The log reading ran (no `on`), and found nothing to raise.
    assert!(os.log_asked.load(Ordering::SeqCst));
}

/// One `metal-HUD:` line of `frames` frames of `ms` each from frame `first`, in the measured HUD's
/// shape (each pair twice).
fn hud_line(first: u32, intervals: &[f64]) -> String {
    let pairs: Vec<String> = intervals
        .iter()
        .flat_map(|iv| [format!("{iv:.2},0.00"), format!("{iv:.2},0.00")])
        .collect();
    format!(
        "2026-11-09 10:00:00.000 wine[1:2] metal-HUD: {first},21.42,457.55,{}",
        pairs.join(",")
    )
}

/// T4 and T5 from the HUD: 50 lines of six 16.67 ms frames, 100 ms apart; Game Mode `on` at
/// +2 s; a 150 ms frame within a second of it (the hitch), and a 400 ms one more than 3 s of
/// frames after it (outside the ±2 s window), whether the spawn took 0.3 s or 1.5 s. The steady
/// state starts 1 s after `on`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_steady_frames_and_the_engage_hitch_from_the_hud() {
    let ms = Duration::from_millis;
    let (w, os) = world(
        Plot {
            identify_after: Some(ms(200)),
            statuses: vec![(ms(2_000), GameModeStatus::On)],
            frontmost_after: Some(ms(0)),
            notify: true,
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    let mut script = Script::new().window();
    for i in 0..50u32 {
        let mut iv = [16.67; 6];
        if i == 15 {
            iv[0] = 150.0;
        }
        if i == 48 {
            iv[0] = 400.0;
        }
        script = script.print(hud_line(1 + 6 * i, &iv)).sleep_ms(100);
    }
    let sink = RecordingSink::new();
    let plan = shim_plan(&w, script.exit(0).program(), quick_deadlines());
    let o = run(&w, &os, &plan, sink.clone()).await;
    assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "{o:?}");
    assert_eq!(o.game_mode, GameModeState::On);
    assert_eq!(o.metrics.hud_frames, Some(300));
    let steady = o.metrics.steady.expect("steady frames from on + 1 s");
    assert!(
        (60..=280).contains(&steady.frames),
        "steady frames {} of 300",
        steady.frames
    );
    assert_eq!(steady.p50_milli, 16_670);
    assert_eq!(o.metrics.hitch_ms, Some(Millis(150)), "{:?}", o.metrics);
    // The frame events said so too: first every frame, then the steady ones.
    let steadies: Vec<Option<bool>> = sink
        .events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::Session(SessionEvent::Frame { steady, frames, .. }) => {
                assert!(frames.is_some());
                Some(steady)
            }
            _ => None,
        })
        .collect();
    assert!(steadies.contains(&Some(true)), "{steadies:?}");
    let csv = std::fs::read_to_string(session_dir(&w, &o).join("hud.csv")).unwrap();
    assert_eq!(wtm_supervisor::hud::csv_rows(&csv).count(), 300);
}

/// T5's stages: the window covers the display (fullscreen) and the program becomes frontmost
/// 600 ms after the start; activation is first window → frontmost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_fullscreen_and_frontmost_stages() {
    let (w, os) = world(
        Plot {
            displays: vec![Rect {
                x: 0,
                y: 0,
                width: 640,
                height: 480,
            }],
            frontmost_after: Some(Duration::from_millis(600)),
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    let plan = w.plan(
        Script::new().window().sleep_ms(2_500).exit(0).program(),
        quick_deadlines(),
    );
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    let m = &o.metrics;
    let first = m.first_window_ms.expect("first window").0;
    let full = m.fullscreen_ms.expect("fullscreen").0;
    let front = m.frontmost_ms.expect("frontmost").0;
    assert!(full >= first, "{m:?}");
    assert!(front >= 600, "{m:?}");
    let activation = m.activation_ms.expect("activation").0;
    assert!(activation.abs_diff(front - first) <= 1, "{m:?}");
    // No HUD, no Game Mode, no overlay: nothing else measured.
    assert!(m.hud_frames.is_none() && m.steady.is_none() && m.hitch_ms.is_none());
    assert!(m.game_mode_on_ms.is_none() && m.overlay.is_none());
}

/// U8: a Steam title's leader maps Steam's overlay DLL: `overlay=loaded`, and Steam's renderer log
/// is copied beside `wine.log`. A plain program gets no `overlay` key.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_the_overlay_diagnostic_of_a_steam_title() {
    let dir = tempfile::tempdir().unwrap();
    let dll = dir
        .path()
        .join("prefixes/drive_c/Program Files (x86)/Steam/GameOverlayRenderer64.dll");
    let os = Scripted::new(
        dir.path(),
        Plot {
            maps: Some(dll),
            ..Plot::default()
        },
    );
    let w = World::with_os_in(dir, fast_timings(), |c| c, Arc::new(ScriptOs(os.clone()))).await;
    let mut plan = w.plan(
        Script::new().window().sleep_ms(2_000).exit(0).program(),
        quick_deadlines(),
    );
    plan.steam = Some(SteamNeeds {
        appid: 630,
        gate: false,
        launch: SteamLaunch::Direct,
        cloud: CloudPolicy::NotSynced,
    });
    // Steam's renderer log, rewritten at the attach (after the start).
    let log = w
        .prefix
        .pfx
        .as_path()
        .join(wtm_supervisor::telemetry::OVERLAY_RENDERER_LOG);
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let writer = {
        let log = log.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            std::fs::write(&log, "GameOverlayRenderer64.dll attached\n").unwrap();
        })
    };
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    writer.await.unwrap();
    assert_eq!(o.metrics.overlay.as_deref(), Some("loaded"), "{o:?}");
    let copy = session_dir(&w, &o).join(wtm_supervisor::telemetry::OVERLAY_RENDERER_COPY);
    assert_eq!(
        std::fs::read_to_string(copy).unwrap(),
        "GameOverlayRenderer64.dll attached\n"
    );
    // Not a Steam title: no diagnostic.
    plan.steam = None;
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert_eq!(o.metrics.overlay, None);
}

/// "Attended run 2 fixes" item 3: the probes read only `identified`, gamepolicyd's log says it
/// found the pid, granted it the front and turned Game Mode on: the outcome says `on`, and the
/// log is kept beside `wine.log`. (The session outlasts the first timed probe, 1.5 s into the
/// watch, so the probes identify the pid the log names.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t1_gamepolicyds_log_raises_a_short_sessions_game_mode() {
    let (w, os) = world(
        Plot {
            identify_after: Some(Duration::from_millis(100)),
            log_on: true,
            ..Plot::default()
        },
        fast_timings(),
        |c| c,
    )
    .await;
    let plan = shim_plan(
        &w,
        Script::new().window().sleep_ms(3_500).exit(0).program(),
        quick_deadlines(),
    );
    let o = run(&w, &os, &plan, RecordingSink::new()).await;
    assert!(os.log_asked.load(Ordering::SeqCst));
    assert_eq!(o.game_mode, GameModeState::On, "{o:?}");
    // The edge time is the probes' only.
    assert_eq!(o.metrics.game_mode_on_ms, None);
    let kept = std::fs::read_to_string(session_dir(&w, &o).join("gamepolicyd.log")).unwrap();
    assert!(kept.contains("Game mode status is now on."));
}
