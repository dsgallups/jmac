//! Quitting the app with games running (§16.2 `/settings`: "stop games on quit").
//!
//! With the setting on (the default), every live session goes down the stop ladder before the
//! process ends, bounded by [`STOP_WAIT`]. With the setting off the games keep running and the
//! next start re-adopts them (§7.6). Then, whatever the setting (decision 25 (b), finding 24), the
//! core cancels the app's own Windows Steam client starts still in flight (a speculative warm's, a
//! Play's still waiting for Steam; the quit's beginning already cancelled them), which stops a
//! client they started, and stops a client nothing uses, waiting for Steam's own `-shutdown` and
//! grace rather than cutting them short; bounded by [`CLIENT_STOP_WAIT`]. While that takes longer
//! than a moment the window says "Quitting: stopping Steam…" and the Dock tile shows an
//! indeterminate bar ([`QUITTING_SHOWN_AFTER`]).
//!
//! **Where the quit runs.** Every normal quit of a Mac app is `terminate:`: Cmd-Q, the Quit menu
//! item, Dock Quit, and the system's quit at logout, restart and shutdown (an Apple Event).
//! AppKit first asks the delegate `applicationShouldTerminate:`, and the app answers it
//! ([`install`], [`answer`]): "later", the work then runs on the async runtime ([`quit_work`]),
//! and "quit now" comes from there ([`wintomac_core::reply_to_should_terminate`]), or from a std
//! thread after [`QUIT_BOUND`] whatever the runtime does. Meanwhile AppKit keeps the main run loop
//! turning (in `NSModalPanelRunLoopMode`, one of the common modes), so WebKit, IPC replies, events
//! and the event loop keep working: the main thread never waits for the games. The answer reaches
//! the main thread as a run-loop block, never through the main queue, which is stalled for the
//! wait when `terminate:` itself came from a main-queue block (`wtm-sys`'s `quit_probe` example
//! shows both). AppKit then posts `applicationWillTerminate:` and ends the process from inside it
//! (`RunEvent::Exit`, where nothing is left to do).
//!
//! **One quit at a time.** AppKit's wait for the answer dispatches every event, so a second Cmd-Q,
//! Quit menu item or Dock Quit reaches AppKit while the games stop; on its own AppKit would then
//! end the process at once (a repeat `terminate:`) or crash (a repeat quit Apple Event).
//! `wtm-sys` drops both while AppKit waits ([`wintomac_core::HookInstalled`]). The window stays up
//! and live meanwhile, so the commands that would start something new (a game, a Wine program,
//! the Steam client, a job) refuse once the quit began
//! ([`QuitGate::refuse_new_work`]), and the quit also stops a game that started after it listed
//! the live ones (a launch already on its way).
//!
//! Tauri's own ways out (the last window closed, `app.exit(0)`) take the same way: their
//! `ExitRequested` is held back and `terminate:` is sent instead ([`defer_exit`]). What still
//! reaches `RunEvent::Exit` with the work not done (an exit with a code of its own, such as a
//! self-test's verdict, or a hook that could not be installed) does the work there ([`at_exit`]),
//! on the main thread, which waits with [`wait_on_main`].
//!
//! **Why the main thread must not wait on the runtime** (fix/m3-app-quit, M3 sitting row 44 g3,
//! 2026-11-08: Dock Quit froze). The quit used to run inside `applicationWillTerminate:`, in
//! `block_on`, its bound and its poll on tokio timers. An IPC reply that finishes meanwhile (the
//! game page's `session_log_tail` returns when the game ends) is delivered through WebKit's
//! `callOnMainRunLoopAndWait`, which blocks its tokio worker until the main thread runs. A task
//! woken by a timer runs on the worker that drives tokio's timers and I/O (tokio 1.54), so that
//! worker stopped driving them while it waited: the main thread waited on a timer, the timer on
//! that worker, and the worker on the main thread.

use crate::events::QuitStep;
use crate::selftest;
use crate::state::AppState;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use tauri::{AppHandle, Manager, Runtime};
use tokio::task::JoinSet;
use tokio::time::Instant;
use wintomac_core::api::{IpcError, SessionView, StopModeDto};
use wintomac_core::model::{CoreError, SessionId, SessionState};
use wintomac_core::{Core, CoreApi, TerminateReply};

/// How long the quit waits for the ladder, whatever the number of sessions: their ladders run side
/// by side (§7.5: at most about 26 s on a game that ignores every rung, contract-changes "WP-3.2"
/// item 10f).
pub const STOP_WAIT: Duration = Duration::from_secs(30);

/// How long the quit waits for the core's Steam client step (`Core::stop_idle_steam_client`): the
/// core bounds its own steps by 80 s (`QUIT_CLIENT_BOUND` in `services/steam/manage.rs`: a
/// cancelled client start, about 31 s and the kill, or a ready client's `steam.exe -shutdown` 30
/// s, its 15 s grace, the kill and the server's end, about 75 s and the kill), then gives the dev
/// Wine lock back; this is 5 s more, for that give-back's sweep. Decision 25 (b): Steam's own
/// shutdown is never cut short. The sweep takes up to 2 s per touched prefix that still has
/// processes of ours, one after another, so 5 s covers two such prefixes; with three or more (rare,
/// dev builds only) this bound can still cut the give-back short and leave the dev lock owner-dead.
pub const CLIENT_STOP_WAIT: Duration = Duration::from_secs(85);

/// The core's own bound on the client step, as `services/steam/manage.rs` has it (not reachable
/// from here; a test there pins its value to this one); [`CLIENT_STOP_WAIT`] must stay above it.
const CORE_CLIENT_BOUND: Duration = Duration::from_secs(80);

// Otherwise this bound would drop the core's dev lock give-back with its client step.
const _: () = assert!(CLIENT_STOP_WAIT.as_secs() >= CORE_CLIENT_BOUND.as_secs() + 5);

/// The whole quit's bound, [`STOP_WAIT`] + [`CLIENT_STOP_WAIT`] + 5 s ("up to about 2 minutes",
/// decision 25 (b)): after it the process ends whatever is still running (the next start finds
/// it). Logout and shutdown wait for the app at most this long.
pub const QUIT_BOUND: Duration = Duration::from_secs(120);

/// A client step that takes longer than this shows the quit's line in the window and the Dock
/// tile's bar; a quit with no Steam client to wait for shows nothing.
pub const QUITTING_SHOWN_AFTER: Duration = Duration::from_millis(500);

const POLL: Duration = Duration::from_millis(200);

/// How often [`wait_on_main`] wakes the runtime while it waits.
const NUDGE: Duration = Duration::from_millis(100);

/// Where the quit stands, for the app's life ([`AppState::quit`]).
#[derive(Debug)]
pub struct QuitGate {
    phase: AtomicU8,
    /// [`install`] succeeded: `terminate:` asks the app first.
    hooked: AtomicBool,
    done: tokio::sync::watch::Sender<bool>,
}

/// What [`QuitGate::begin`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Nobody asked: the caller of `begin` runs the quit's work now.
    Idle,
    /// The quit's work runs.
    Stopping,
    /// The work is done: the process may end.
    Done,
}

const IDLE: u8 = 0;
const STOPPING: u8 = 1;
const DONE: u8 = 2;

impl Default for QuitGate {
    fn default() -> QuitGate {
        QuitGate {
            phase: AtomicU8::new(IDLE),
            hooked: AtomicBool::new(false),
            done: tokio::sync::watch::channel(false).0,
        }
    }
}

impl QuitGate {
    fn decode(v: u8) -> Phase {
        match v {
            IDLE => Phase::Idle,
            STOPPING => Phase::Stopping,
            _ => Phase::Done,
        }
    }

    pub fn phase(&self) -> Phase {
        Self::decode(self.phase.load(Ordering::Acquire))
    }

    /// Claims the quit's work: returns the phase it found, and `Idle` (only once) means the
    /// caller now runs it, then calls [`QuitGate::finish`].
    pub fn begin(&self) -> Phase {
        match self
            .phase
            .compare_exchange(IDLE, STOPPING, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => Phase::Idle,
            Err(v) => Self::decode(v),
        }
    }

    /// Marks the work done; `true` for the first call only, which then answers AppKit.
    pub fn finish(&self) -> bool {
        let first = self.phase.swap(DONE, Ordering::AcqRel) != DONE;
        self.done.send_replace(true);
        first
    }

    /// Until [`QuitGate::finish`].
    pub async fn done(&self) {
        let mut rx = self.done.subscribe();
        let _ = rx.wait_for(|d| *d).await;
    }

    pub fn is_hooked(&self) -> bool {
        self.hooked.load(Ordering::Acquire)
    }

    /// For the commands that start new work (a game, a Wine program, the Steam client, a job):
    /// `Busy` once the quit began. The quit stops what runs, and the window stays up meanwhile
    /// ([`quit_work`]), so a Play there would start a game nobody stops.
    pub fn refuse_new_work(&self) -> Result<(), IpcError> {
        match self.phase() {
            Phase::Idle => Ok(()),
            Phase::Stopping | Phase::Done => Err(CoreError::busy("jmac is quitting.").into()),
        }
    }

    fn set_hooked(&self) {
        self.hooked.store(true, Ordering::Release);
    }
}

/// Ends a quit answered "later" (AppKit's `replyToApplicationShouldTerminate:`).
type Reply = Arc<dyn Fn() + Send + Sync>;

/// Answers `applicationShouldTerminate:` from now on. Call it on the main thread after the app is
/// built and before its event loop runs. `idle` is the real core whose idle Steam client stops
/// with the app. A hook that cannot be installed is logged, and the quit then does its work in
/// [`at_exit`].
pub fn install<R: Runtime>(app: &AppHandle<R>, idle: Option<Arc<Core>>) {
    let handle = app.clone();
    let installed = wintomac_core::on_should_terminate(move || {
        let gate = handle.state::<AppState>().quit.clone();
        answer(&gate, || {
            let reply: Reply = Arc::new(|| {
                wintomac_core::reply_to_should_terminate(true);
            });
            let app = handle.clone();
            let idle = idle.clone();
            finish_later(
                async move { quit_work(&app, idle).await },
                gate.clone(),
                reply,
                QUIT_BOUND,
            );
        })
    });
    match installed {
        Ok(guards) => {
            app.state::<AppState>().quit.set_hooked();
            if !(guards.drops_repeat_terminate && guards.drops_repeat_quit_event) {
                log::warn!(
                    "quit: a second quit while the games stop is not dropped ({guards:?}): it may end the app first"
                );
            }
        }
        Err(e) => log::warn!(
            "quit: the app cannot answer the system's quit ({e}); it stops games in applicationWillTerminate"
        ),
    }
}

/// AppKit's question, on the main thread, never blocking: the first ask starts the quit's work
/// (`start`) and answers "later"; an ask while it runs answers "later" and starts nothing; once
/// the work is done, "now".
pub fn answer(gate: &QuitGate, start: impl FnOnce()) -> TerminateReply {
    match gate.begin() {
        Phase::Idle => {
            start();
            TerminateReply::Later
        }
        Phase::Stopping => TerminateReply::Later,
        Phase::Done => TerminateReply::Now,
    }
}

/// Runs `work` on the async runtime, then marks the gate done and replies. A std thread replies
/// again after `bound`, on its own clock, if the process still runs: a quit (and the logout or
/// shutdown waiting for it) never waits longer, whatever the runtime does, and a second wait AppKit
/// might have nested gets its answer too (AppKit ignores a reply nobody waits for).
fn finish_later(
    work: impl Future<Output = ()> + Send + 'static,
    gate: Arc<QuitGate>,
    reply: Reply,
    bound: Duration,
) {
    let (late_gate, late_reply) = (gate.clone(), reply.clone());
    let watchdog = std::thread::Builder::new()
        .name("quit-bound".into())
        .spawn(move || {
            std::thread::sleep(bound);
            if late_gate.finish() {
                log::warn!(
                    "quit: the games or the Steam client did not stop within {} s; quitting anyway",
                    bound.as_secs()
                );
            }
            late_reply();
        });
    if let Err(e) = watchdog {
        log::warn!("quit: no bound on the quit: {e}");
    }
    tauri::async_runtime::spawn(async move {
        work.await;
        if gate.finish() {
            reply();
        }
    });
}

/// Tauri's own ways out, `ExitRequested`: the last window closed (`code` `None`) or `app.exit(0)`.
/// They take Cmd-Q's way, so the main thread does not wait for the games either: `true` when the
/// exit is to be held back (`prevent_exit`) for the quit `terminate:` starts. An exit with another
/// code (a self-test's verdict) goes ahead, and [`at_exit`] does the work.
pub fn defer_exit<R: Runtime>(app: &AppHandle<R>, code: Option<i32>) -> bool {
    let state = app.state::<AppState>();
    exit_held(
        &state.quit,
        state.mode.stops_games_at_exit(),
        code,
        wintomac_core::terminate_app,
    )
}

fn exit_held(
    gate: &QuitGate,
    has_work: bool,
    code: Option<i32>,
    terminate: impl FnOnce() -> bool,
) -> bool {
    if !has_work || !gate.is_hooked() || code.is_some_and(|c| c != 0) {
        return false;
    }
    match gate.phase() {
        // `terminate:` asks `applicationShouldTerminate:`, which runs the quit's work.
        Phase::Idle => terminate(),
        // That quit ends the process.
        Phase::Stopping => true,
        Phase::Done => false,
    }
}

/// `RunEvent::Exit`, on the main thread: the quit's work when nothing did it (an exit with a code
/// of its own, or no hook), waited for with [`wait_on_main`], never on a tokio timer. After a
/// quit through `applicationShouldTerminate:` there is nothing left to do.
///
/// While that quit's work still runs, the process ends anyway: AppKit ended it during its wait (a
/// repeat quit no guard dropped), or an exit with a code of its own came first (a self-test's
/// watchdog). The main thread then waits for nothing, so the window never hangs on a spinning
/// cursor while the games stop (row 44 g3's freeze, which a second Cmd-Q would otherwise bring
/// back for up to [`QUIT_BOUND`]); the windows go, and the next start finds what is left
/// (re-adopted, or closed as orphaned).
pub fn at_exit<R: Runtime>(app: &AppHandle<R>, idle: Option<Arc<Core>>) {
    let (gate, stops, notifier) = {
        let state = app.state::<AppState>();
        (
            state.quit.clone(),
            state.mode.stops_games_at_exit(),
            state.notifier.clone(),
        )
    };
    match gate.begin() {
        Phase::Done => {}
        Phase::Stopping => {
            notifier.mute();
            hide_windows(app);
            log::warn!(
                "quit: the app ended before its quit was done; the next start finds the games left"
            );
        }
        Phase::Idle => {
            if stops || idle.is_some() {
                // On this thread, before it waits: the notifier's focus probe waits for the main
                // thread, and a slow game or Steam client (up to [`QUIT_BOUND`]) shows the window
                // closing, not a spinning cursor over a window that no longer answers. (The
                // window-state plugin saved its state first: plugins get `Exit` before this
                // callback.)
                notifier.mute();
                hide_windows(app);
            }
            let work_app = app.clone();
            if wait_on_main(async move { quit_work(&work_app, idle).await }, QUIT_BOUND).is_none() {
                log::warn!("quit: the games did not stop in time");
            }
            gate.finish();
        }
    }
}

fn hide_windows<R: Runtime>(app: &AppHandle<R>) {
    for w in app.webview_windows().into_values() {
        let _ = w.hide();
    }
}

/// The quit's work, on the async runtime: the games when Settings say so, then the core's Steam
/// client step (its own starts cancelled, then a client nothing uses stopped; §12.2 step 12, T10,
/// decision 25 (b)). Bounded by [`STOP_WAIT`] and [`CLIENT_STOP_WAIT`].
///
/// The window stays while the system's quit waits for this: the main thread runs, so it shows the
/// games reach Stopping and then Exited, then "Quitting: stopping Steam…" while the client step
/// takes longer than [`QUITTING_SHOWN_AFTER`], and the window-state plugin, which saves at `Exit`,
/// does not record it hidden.
pub async fn quit_work<R: Runtime>(app: &AppHandle<R>, idle: Option<Arc<Core>>) {
    let (core, mode, notifier) = {
        let state = app.state::<AppState>();
        (
            state.core.clone(),
            state.mode.clone(),
            state.notifier.clone(),
        )
    };
    if let Some(idle) = &idle {
        // Also cancels the app's own Steam client starts at once (the core's idle stop ends).
        idle.stop_steam_idle_stop();
    }
    if mode.stops_games_at_exit() {
        // The games the quit stops are no news.
        notifier.mute();
        let started = std::time::Instant::now();
        let asked = stop_games(core.clone()).await;
        let left = live(core.as_ref()).await.len();
        log::info!("quit: stopped {asked} session(s), {left} left");
        if mode.is_quit_suite() {
            let ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
            println!("{}", selftest::quit_line(asked, left, ms, None));
        }
    }
    // After the games: a session the quit stopped no longer keeps the client up. The core waits
    // for the starts it cancelled and for Steam's own shutdown, within its own bound, then gives
    // the dev lock back; this bound is only the outer safety.
    if let Some(idle) = idle {
        let shown = app.clone();
        let step = shown_while_slow(
            idle.stop_idle_steam_client(),
            QUITTING_SHOWN_AFTER,
            move || show_quitting(&shown, QuitStep::Steam),
        );
        if tokio::time::timeout(CLIENT_STOP_WAIT, step).await.is_err() {
            log::warn!("quit: the Steam client did not stop in time");
        }
    }
    let repeats = wintomac_core::dropped_repeat_quits();
    if repeats > 0 {
        log::info!("quit: ignored {repeats} repeat quit(s) while it ran");
    }
}

/// `fut`; `show` runs once if it is still going after `after`.
async fn shown_while_slow<T>(
    fut: impl Future<Output = T>,
    after: Duration,
    show: impl FnOnce(),
) -> T {
    tokio::pin!(fut);
    tokio::select! {
        v = &mut fut => return v,
        () = tokio::time::sleep(after) => {}
    }
    show();
    fut.await
}

/// "Quitting: stopping Steam…" in the window (an [`AppEvent::Quitting`] to the UI) and an
/// indeterminate bar on the Dock tile, until the process ends.
fn show_quitting<R: Runtime>(app: &AppHandle<R>, step: QuitStep) {
    log::info!("quit: waiting for {step:?}");
    let state = app.state::<AppState>();
    state.app_events.quitting(step);
    state.dock.set_quitting(true);
}

/// Runs `fut` on the async runtime and waits for its output on this thread (the main thread), up
/// to `bound`; `None` when it did not end in time (it is then aborted).
///
/// The wait is a std channel and a std clock, never a tokio timer, and every [`NUDGE`] it spawns an
/// empty task from outside the runtime. That wakes a parked worker, which then parks on the timer
/// and I/O driver if nobody does. The worker that drove the timers may be blocked in a WebKit reply
/// waiting for this very thread; without the nudge no other worker would take the driver over
/// (tokio's multi-thread scheduler hands it over only when a worker parks), and the timers `fut`
/// waits on would never fire.
pub fn wait_on_main<T: Send + 'static>(
    fut: impl Future<Output = T> + Send + 'static,
    bound: Duration,
) -> Option<T> {
    wait_on(
        tauri::async_runtime::handle().inner(),
        fut,
        bound,
        Some(NUDGE),
    )
}

fn wait_on<T: Send + 'static>(
    rt: &tokio::runtime::Handle,
    fut: impl Future<Output = T> + Send + 'static,
    bound: Duration,
    nudge: Option<Duration>,
) -> Option<T> {
    let (tx, rx) = mpsc::sync_channel(1);
    let task = rt.spawn(async move {
        let _ = tx.send(fut.await);
    });
    let end = std::time::Instant::now() + bound;
    loop {
        let left = end.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            task.abort();
            return None;
        }
        match rx.recv_timeout(nudge.map_or(left, |n| left.min(n))) {
            Ok(v) => return Some(v),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if nudge.is_some() {
                    drop(rt.spawn(async {}));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

async fn live(core: &dyn CoreApi) -> Vec<SessionView> {
    core.sessions_list()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|s| !matches!(s.state, SessionState::Exited { .. }))
        .collect()
}

/// Stops every live session when Settings say so and waits for them; returns how many it asked
/// to stop. A session that appears while it waits (a launch that was already on its way) is
/// stopped too. A failed stop is logged: the quit goes on, and the next start finds the session.
pub async fn stop_games(core: Arc<dyn CoreApi>) -> usize {
    stop_games_within(core, STOP_WAIT, POLL).await
}

async fn stop_games_within(core: Arc<dyn CoreApi>, wait: Duration, poll: Duration) -> usize {
    let stop = match core.settings_get().await {
        Ok(s) => s.stop_games_on_quit,
        Err(e) => {
            log::warn!("quit: settings: {}", e.message);
            true
        }
    };
    if !stop {
        return 0;
    }
    let end = Instant::now() + wait;
    // Dropped at the end, so a ladder still going at the bound stops with the quit.
    let mut stops = JoinSet::new();
    let mut asked: Vec<SessionId> = Vec::new();
    loop {
        let sessions = live(core.as_ref()).await;
        if sessions.is_empty() || Instant::now() >= end {
            break;
        }
        let new: Vec<SessionView> = sessions
            .into_iter()
            .filter(|s| !asked.contains(&s.id))
            .collect();
        for s in new {
            asked.push(s.id.clone());
            let (core, id, title) = (core.clone(), s.id, s.title);
            stops.spawn(async move {
                if let Err(e) = core.session_stop(id, StopModeDto::Graceful).await {
                    log::warn!("quit: stopping {title}: {}", e.message);
                }
            });
        }
        tokio::time::sleep(poll).await;
    }
    asked.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Mode;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;
    use tauri::test::{MockRuntime, mock_context, noop_assets};
    use wintomac_core::FakeCore;
    use wintomac_core::api::{PlanTarget, RunRequest, SettingsPatch};

    const BOUND: Duration = Duration::from_secs(5);

    /// A core whose sessions end only when stopped (one step outlasts every test here).
    fn fake() -> Arc<FakeCore> {
        Arc::new(FakeCore::with_step(Duration::from_secs(600)))
    }

    async fn hang(core: &FakeCore) {
        core.run(RunRequest {
            target: PlanTarget::Exe("/tmp/nowindow.exe".into()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            timeout_s: Some(600),
            args: Vec::new(),
        })
        .await
        .unwrap();
    }

    fn mock_app(core: Arc<FakeCore>, mode: Mode) -> tauri::App<MockRuntime> {
        tauri::test::mock_builder()
            .manage(AppState::new(core, mode))
            .build(mock_context(noop_assets()))
            .expect("mock app")
    }

    fn counter() -> (Arc<AtomicUsize>, Reply) {
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        (
            n,
            Arc::new(move || {
                n2.fetch_add(1, Ordering::SeqCst);
            }),
        )
    }

    #[tokio::test]
    async fn a_quit_stops_live_sessions_unless_settings_say_not() {
        let core = fake();
        hang(&core).await;
        core.settings_set(SettingsPatch {
            stop_games_on_quit: Some(false),
            ..SettingsPatch::default()
        })
        .await
        .unwrap();
        assert_eq!(stop_games_within(core.clone(), BOUND, POLL).await, 0);
        assert_eq!(
            live(core.as_ref()).await.len(),
            1,
            "left running for the next start"
        );
        core.settings_set(SettingsPatch {
            stop_games_on_quit: Some(true),
            ..SettingsPatch::default()
        })
        .await
        .unwrap();
        assert_eq!(stop_games_within(core.clone(), BOUND, POLL).await, 1);
        assert!(
            live(core.as_ref()).await.is_empty(),
            "stopped before the process ends"
        );
    }

    #[tokio::test]
    async fn a_quit_stops_every_session() {
        let core = fake();
        core.settings_set(SettingsPatch {
            max_gui_sessions: Some(2),
            ..SettingsPatch::default()
        })
        .await
        .unwrap();
        hang(&core).await;
        hang(&core).await;
        assert_eq!(stop_games_within(core.clone(), BOUND, POLL).await, 2);
        assert!(live(core.as_ref()).await.is_empty());
    }

    #[tokio::test]
    async fn a_quit_with_nothing_running_returns_at_once() {
        let t = Instant::now();
        assert_eq!(stop_games(fake()).await, 0);
        assert!(t.elapsed() < POLL);
    }

    /// Review of fix/m3-app-quit: the window stays up during the quit, and a launch already on its
    /// way when the quit listed the games starts after that. The quit stops it too.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_quit_also_stops_a_game_that_started_while_it_waited() {
        let core = fake();
        core.settings_set(SettingsPatch {
            max_gui_sessions: Some(2),
            ..SettingsPatch::default()
        })
        .await
        .unwrap();
        hang(&core).await;
        // A long poll, so the second game surely starts between two of the quit's looks.
        let quit = tokio::spawn(stop_games_within(
            core.clone(),
            BOUND,
            Duration::from_secs(1),
        ));
        // FakeCore ends a stopped session at once: the quit asked, and now sleeps its poll.
        let t = Instant::now();
        while !live(core.as_ref()).await.is_empty() {
            assert!(t.elapsed() < BOUND, "the first game was never stopped");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        hang(&core).await;
        assert_eq!(quit.await.unwrap(), 2, "both asked to stop");
        assert!(
            live(core.as_ref()).await.is_empty(),
            "the second game stopped before the quit ended"
        );
    }

    #[test]
    fn new_work_is_refused_once_the_quit_began() {
        let gate = QuitGate::default();
        assert!(gate.refuse_new_work().is_ok());
        gate.begin();
        let e = gate.refuse_new_work().unwrap_err();
        assert_eq!(e.kind, wintomac_core::model::ErrorKind::Busy);
        gate.finish();
        assert!(gate.refuse_new_work().is_err(), "nor once it is done");
    }

    #[test]
    fn the_system_s_quit_is_answered_later_once_and_then_now() {
        let gate = QuitGate::default();
        let mut started = 0;
        assert_eq!(answer(&gate, || started += 1), TerminateReply::Later);
        assert_eq!(gate.phase(), Phase::Stopping);
        // Asked again while the games stop (a second Cmd-Q): no second stop.
        assert_eq!(answer(&gate, || started += 1), TerminateReply::Later);
        assert_eq!(started, 1);
        assert!(gate.finish(), "the first finish answers AppKit");
        assert!(!gate.finish(), "and only the first");
        assert_eq!(answer(&gate, || started += 1), TerminateReply::Now);
        assert_eq!(started, 1);
    }

    #[test]
    fn tauri_s_own_exits_take_the_system_s_quit() {
        let calls = std::cell::Cell::new(0);
        let terminate = || {
            calls.set(calls.get() + 1);
            true
        };
        let gate = QuitGate::default();
        assert!(
            !exit_held(&gate, true, None, terminate),
            "no hook: the exit goes ahead and `at_exit` does the work"
        );
        gate.set_hooked();
        assert!(!exit_held(&gate, false, None, terminate), "nothing to stop");
        assert!(
            !exit_held(&gate, true, Some(1), terminate),
            "a self-test's verdict keeps its code"
        );
        assert_eq!(calls.get(), 0);
        assert!(exit_held(&gate, true, None, terminate), "the last window");
        assert!(exit_held(&gate, true, Some(0), terminate), "`app.exit(0)`");
        assert_eq!(calls.get(), 2);
        assert!(
            !exit_held(&gate, true, None, || false),
            "no app to send `terminate:` to: the exit goes ahead"
        );
        gate.begin();
        assert!(exit_held(&gate, true, None, terminate), "the quit runs");
        assert_eq!(calls.get(), 2, "and is not asked twice");
        gate.finish();
        assert!(!exit_held(&gate, true, None, terminate), "done: let it end");
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn a_quit_answered_later_stops_the_games_then_replies_once() {
        let core = fake();
        let app = mock_app(core.clone(), Mode::default());
        let handle = app.handle().clone();
        tauri::async_runtime::block_on(hang(&core));
        let gate = handle.state::<AppState>().quit.clone();
        let (replies, reply) = counter();
        let start = || {
            let app = handle.clone();
            finish_later(
                async move { quit_work(&app, None).await },
                gate.clone(),
                reply.clone(),
                QUIT_BOUND,
            );
        };
        assert_eq!(answer(&gate, start), TerminateReply::Later);
        assert_eq!(
            answer(&gate, || panic!("a second stop")),
            TerminateReply::Later
        );
        let g = gate.clone();
        let done = wait_on_main(async move { g.done().await }, BOUND);
        assert!(done.is_some(), "the quit's work ended");
        let end = std::time::Instant::now() + BOUND;
        while replies.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(replies.load(Ordering::SeqCst), 1, "one reply");
        let left = tauri::async_runtime::block_on(live(core.as_ref()));
        assert!(left.is_empty(), "stopped before the reply: {left:?}");
        assert_eq!(
            answer(&gate, || panic!("a stop after the quit")),
            TerminateReply::Now
        );
    }

    #[test]
    fn the_bound_replies_again_after_a_quit_that_finished() {
        let gate = Arc::new(QuitGate::default());
        let (replies, reply) = counter();
        assert_eq!(gate.begin(), Phase::Idle);
        finish_later(async {}, gate.clone(), reply, Duration::from_millis(300));
        let t = std::time::Instant::now();
        while replies.load(Ordering::SeqCst) < 2 && t.elapsed() < BOUND {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            replies.load(Ordering::SeqCst),
            2,
            "the work's reply, then the bound's (for a wait AppKit nested)"
        );
        assert_eq!(gate.phase(), Phase::Done);
    }

    #[test]
    fn a_quit_that_cannot_finish_still_replies_at_its_bound() {
        let gate = Arc::new(QuitGate::default());
        let (replies, reply) = counter();
        assert_eq!(gate.begin(), Phase::Idle);
        let t = std::time::Instant::now();
        finish_later(
            std::future::pending::<()>(),
            gate.clone(),
            reply,
            Duration::from_millis(300),
        );
        while replies.load(Ordering::SeqCst) == 0 && t.elapsed() < BOUND {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(replies.load(Ordering::SeqCst), 1);
        assert!(
            t.elapsed() >= Duration::from_millis(300),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(gate.phase(), Phase::Done);
    }

    /// Review of fix/m3-app-quit: AppKit ends the app while the system's quit still stops its
    /// games (a repeat quit no guard dropped, or a self-test's watchdog). `Exit` must not hold the
    /// main thread for them: that is row 44's freeze again, bounded by `QUIT_BOUND`.
    #[test]
    fn an_end_during_the_system_s_quit_does_not_wait_for_it() {
        let core = fake();
        let app = mock_app(core.clone(), Mode::default());
        tauri::async_runtime::block_on(hang(&core));
        let gate = app.state::<AppState>().quit.clone();
        gate.set_hooked();
        // The hook answered "later", and its work runs.
        assert_eq!(gate.begin(), Phase::Idle);
        let t = std::time::Instant::now();
        at_exit(app.handle(), None);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        assert_eq!(
            tauri::async_runtime::block_on(live(core.as_ref())).len(),
            1,
            "nothing stopped here: the next start finds it"
        );
    }

    #[test]
    fn the_fallback_at_exit_stops_the_games_on_the_main_thread_without_a_hook() {
        let core = fake();
        let app = mock_app(core.clone(), Mode::default());
        tauri::async_runtime::block_on(hang(&core));
        at_exit(app.handle(), None);
        assert_eq!(app.state::<AppState>().quit.phase(), Phase::Done);
        assert!(tauri::async_runtime::block_on(live(core.as_ref())).is_empty());
        // A second `Exit` (or one after the system's quit) does nothing.
        at_exit(app.handle(), None);
    }

    /// Decision 25 (b) and the review of plan 25b: the outer bounds cover the core's client step
    /// (a cancelled start or a ready client's graceful stop, up to its own 80 s), so the core's
    /// dev lock give-back after it is never dropped, and the whole quit stays within about two
    /// minutes.
    #[test]
    fn the_quit_s_bounds_cover_the_client_s_worst_stop() {
        assert!(CLIENT_STOP_WAIT >= CORE_CLIENT_BOUND + Duration::from_secs(5));
        assert!(CORE_CLIENT_BOUND >= Duration::from_secs(80));
        assert!(QUIT_BOUND >= STOP_WAIT + CLIENT_STOP_WAIT + Duration::from_secs(5));
        assert!(QUIT_BOUND <= Duration::from_secs(120), "about two minutes");
    }

    /// Dialog 7: the line and the Dock bar show while the quit waits for Steam, and not for a
    /// client step that is over at once (no Steam client to wait for).
    #[tokio::test]
    async fn the_quit_s_line_shows_only_while_the_client_step_is_slow() {
        let after = Duration::from_millis(100);
        let shown = AtomicUsize::new(0);
        let show = || {
            shown.fetch_add(1, Ordering::SeqCst);
        };
        assert_eq!(shown_while_slow(async { 1 }, after, show).await, 1);
        tokio::time::sleep(after * 2).await;
        assert_eq!(
            shown.load(Ordering::SeqCst),
            0,
            "over at once: nothing shown"
        );
        let show = || {
            shown.fetch_add(1, Ordering::SeqCst);
        };
        let slow = async {
            tokio::time::sleep(Duration::from_millis(600)).await;
            2
        };
        let t0 = Instant::now();
        assert_eq!(shown_while_slow(slow, after, show).await, 2);
        assert_eq!(shown.load(Ordering::SeqCst), 1, "shown once");
        assert!(
            t0.elapsed() >= Duration::from_millis(600),
            "and waited for the step: {:?}",
            t0.elapsed()
        );
    }

    /// The window and the Dock tile, as [`show_quitting`] sets them.
    #[test]
    fn the_quit_s_line_reaches_the_window_and_the_dock_tile() {
        let app = mock_app(fake(), Mode::default());
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        app.state::<AppState>()
            .app_events
            .subscribe(tauri::ipc::Channel::new(move |body| {
                if let tauri::ipc::InvokeResponseBody::Json(j) = body {
                    s2.lock().unwrap().push(j);
                }
                Ok(())
            }));
        show_quitting(app.handle(), QuitStep::Steam);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![r#"{"kind":"quitting","step":"steam"}"#.to_owned()]
        );
        assert_eq!(
            app.state::<AppState>().dock.shown(),
            crate::dock::DockView {
                badge: None,
                progress: Some(None)
            }
        );
    }

    #[test]
    fn a_wait_on_the_main_thread_gives_up_at_its_bound() {
        let t = std::time::Instant::now();
        assert_eq!(
            wait_on_main(std::future::pending::<()>(), Duration::from_millis(300)),
            None
        );
        let took = t.elapsed();
        assert!(
            took >= Duration::from_millis(300) && took < Duration::from_millis(1500),
            "{took:?}"
        );
        assert_eq!(wait_on_main(async { 7 }, BOUND), Some(7));
    }

    /// Row 44 g3's deadlock, on a runtime of its own with two workers. A wait on this thread (the
    /// main thread) for a future that sleeps on a tokio timer, while a task woken by a timer blocks
    /// its worker until this thread answers, as WebKit's `callOnMainRunLoopAndWait` does. That task
    /// runs on the worker that drives the timers, so the timers stop: the future's sleep ends only
    /// if another worker takes the driver over. Returns what the wait got, and whether the
    /// blocking task ran.
    fn wait_while_a_worker_waits_for_this_thread(nudge: Option<Duration>) -> (Option<u32>, bool) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (gate_tx, gate_rx) = tokio::sync::oneshot::channel::<()>();
        let (blocked_tx, blocked_rx) = mpsc::channel::<()>();
        let (answer_tx, answer_rx) = mpsc::channel::<()>();
        rt.spawn(async move {
            let _ = gate_rx.await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            let _ = blocked_tx.send(());
            // The worker waits for "the main thread".
            let _ = answer_rx.recv();
        });
        // The blocking task starts once the waited-for future sleeps and every worker is parked.
        let (polled_tx, polled_rx) = mpsc::channel::<()>();
        let release = std::thread::spawn(move || {
            polled_rx.recv().unwrap();
            std::thread::sleep(Duration::from_millis(150));
            gate_tx.send(()).unwrap();
        });
        let got = wait_on(
            rt.handle(),
            async move {
                polled_tx.send(()).unwrap();
                tokio::time::sleep(Duration::from_millis(800)).await;
                42
            },
            Duration::from_secs(3),
            nudge,
        );
        release.join().unwrap();
        let blocked = blocked_rx.try_recv().is_ok();
        // This thread answers: the blocked worker goes on, and the runtime can shut down.
        answer_tx.send(()).unwrap();
        rt.shutdown_timeout(BOUND);
        (got, blocked)
    }

    #[test]
    fn a_wait_on_the_main_thread_keeps_the_timers_going_while_a_worker_waits_for_it() {
        // Without the nudge, the old `block_on` at exit: nobody drives the timers any more.
        assert_eq!(
            wait_while_a_worker_waits_for_this_thread(None),
            (None, true),
            "the timers stopped (tokio hands its driver over on its own now: drop the nudge?)"
        );
        // With it, a parked worker takes the driver and the sleep ends.
        let t = std::time::Instant::now();
        assert_eq!(
            wait_while_a_worker_waits_for_this_thread(Some(NUDGE)),
            (Some(42), true)
        );
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }
}
