//! Sessions: the launch sequence (ARCHITECTURE §7.4), the watcher, the process-class session end,
//! the stop ladder on sessions (§7.5) and re-adoption after a crash of wintomac (§7.6).
//!
//! **Launch** ([`start`], `LaunchModelDriver::start`): plan → `plan.json`; journal `Starting`
//! (durably, before anything spawns); reconcile (registry ops through the online writer); spawn
//! `<shim>/Contents/MacOS/<slug> <DOS exe> <args>` (or `bin/wine` for `Plain`) with exactly the
//! plan's environment composed onto the prefix's (the msync invariant); record leader, pgid and
//! wineserver with their start times; then the watcher.
//!
//! **Watcher** ([`watch`]): the leader's exit (polled every 25 ms: T8), a tail of `wine.log` for
//! failure signatures, Wine's exception record, `metal-HUD:` lines (`hud.csv`, capped per session)
//! and the orphan flood of a dead server; the window list once a second until the first window
//! (activation hand-off, `focus=`), also while it follows a hand-off (a launcher that exits before
//! the game's window); `first_window` (`NoWindow`, then the stop ladder); a crash that does not
//! exit (`Hung`); stop requests from other processes. After the leader exits the prefix must hold
//! no game-class process for 2 s; game-class processes that outlive `exit_grace` are a launcher
//! hand-off and the session follows them. An `-applaunch` session has no game of its own to
//! watch: its leader only hands over to the client, so the session waits for the game by process
//! class (`crate::steam`). Then: classify (`crate::classify`), drain the prefix, `outcome.json`,
//! journal `Exited`, events.
//!
//! **What a session measures (WP-4.2, M4 contracts A1, A2; `crate::telemetry`).**
//! - **First window (CCR-3.6-4).** A window of the session on a Space that is not shown (another
//!   app's full-screen Space) counts too, unless it is one of Wine's 500x500 placeholders; the
//!   activator then runs for it as for any first window. `NoWindow` comes only from a window probe
//!   that **started** at or after the deadline and answered: a probe stuck in a first
//!   WindowServer connection (tens of seconds under load, contract-changes "M3 overnight:
//!   shim-identity" §7) never ends a session that has a window.
//! - **Stages.** After the first window the probe goes on every 250 ms, for up to 30 s, until it
//!   has seen a window of the session cover a display (`fullscreen_ms`) and the session's app
//!   frontmost (`frontmost_ms`; `activation_ms` from the first window).
//! - **Game Mode edges (A2).** Besides the timed probe, gamepolicyd's notify key is checked at the
//!   100 ms tail cadence and a post probes at once; every change is a `SessionEvent::GameMode`,
//!   `Running.game_mode` is the current state, and `outcome.json` keeps the highest. A short
//!   session that never read `on` gets one bounded `log show` of gamepolicyd at its end, started
//!   at the leader's exit and joined after the drain (off the T7/T8 paths).
//! - **Frames (T4, T5).** `hud.csv` rows feed `crate::hud::FrameStats`: the frame position at the
//!   first `on` edge (the engage hitch, ±2 s) and 1 s later (the steady state's start).
//!   `SessionEvent::Frame` carries the steady percentiles once there are any.
//! - **Overlay (U8).** For a Steam title, the overlay DLL mapped in the session's processes and
//!   the overlay UI on its server, at the first window, every 10 s and at the leader's exit;
//!   Steam's `gameoverlay_renderer.txt` is copied beside `wine.log` when it changed.

use crate::classify::{self, EndCause, Evidence};
use crate::hud::{self, FrameStats, HudParser};
use crate::journal::{Owner, SessionJournal, SessionRecord, request_stop, take_stop_request};
use crate::os::{GameModeStatus, GameModeWatch, Os, Rect, WindowInfo, same_start};
use crate::procs::{ExeClass, Reason};
use crate::supervisor::{
    Host, Inner, RungWaits, Supervisor, Tracked, env_err, exe_name, io_err, program_for,
    reg_import, unix,
};
use crate::telemetry::{self, GameModeTrack, Measured, OverlayState, Stages};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wtm_model::catalog::LogSource;
use wtm_model::*;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The Game Mode probe's interval while the shim has not been seen yet.
const IDENTIFY_POLL: Duration = Duration::from_millis(250);
/// How long a session polls at [`IDENTIFY_POLL`]; then it polls at `game_mode_poll` and can still
/// identify. A console session, or a game a launcher starts as a Wine child of the shim (always
/// bundle-less), never identifies. A 32-bit game runs in the shim's own process (the runtimes'
/// `WINEARCH=wow64` quirk) and identifies as a 64-bit one does.
const IDENTIFY_FOR: Duration = Duration::from_secs(30);

/// The wait before the next Game Mode probe.
///
/// Wine checks in with LaunchServices about 1.65-1.9 s into a cold start, so a probe at +1.5 s
/// and the next at +6.5 s miss a short session altogether and leave a false `not_eligible`
/// [M M2 sitting 2026-11-04, five fullscreen rows].
fn next_probe_in(state: GameModeState, elapsed: Duration, poll: Duration) -> Duration {
    if state == GameModeState::NotEligible && elapsed < IDENTIFY_FOR {
        IDENTIFY_POLL
    } else {
        poll
    }
}

/// One live session.
pub(crate) struct SessionCtl {
    pub id: SessionId,
    pub host: Arc<Host>,
    pub events: Arc<dyn EventSink>,
    pub record: Mutex<SessionRecord>,
    /// The user (or `run --timeout`) asked it to stop.
    pub user_stop: AtomicBool,
    pub done: tokio::sync::watch::Sender<Option<OutcomeRecord>>,
    /// The session's processes: the leader first, then handed-off ones (pid, pgid, start time).
    pids: Mutex<Vec<(i32, i32, u64)>>,
    /// The leader's image for the graceful rung's `taskkill` (empty: none to name).
    pub exe: String,
    pub gui: bool,
    /// The leader is the `-applaunch` hand-off (`crate::steam`): the game is the client's to
    /// start, and the session is tracked by process class.
    pub applaunch: bool,
    /// The plan runs a Steamworks title without the client on purpose
    /// (`crate::steam::runs_without_the_client`): its DRM lines do not make it `SteamNotReady`.
    pub without_client: bool,
    pub deadlines: Deadlines,
    pub shim: Option<PathBuf>,
    /// The plan runs a Steam title (`plan.steam`): the overlay diagnostic applies (U8).
    pub steam_title: bool,
    pub started: Instant,
    pub readopted: bool,
    /// Where the prefix's server log stood when the session started (`wineserver.log` slice).
    pub server_log_from: u64,
}

impl SessionCtl {
    pub fn pids(&self) -> Vec<(i32, i32, u64)> {
        lock(&self.pids).clone()
    }

    fn leader(&self) -> Option<(i32, i32, u64)> {
        lock(&self.pids).first().copied()
    }

    fn dir(&self) -> PathBuf {
        lock(&self.record).dir.as_path().to_path_buf()
    }

    fn snapshot(&self) -> SessionRecord {
        lock(&self.record).clone()
    }

    /// Updates the record, journals it and emits the state.
    fn set_state(&self, inner: &Inner, state: SessionState) {
        let rec = {
            let mut r = lock(&self.record);
            r.state = state.clone();
            r.clone()
        };
        if let Err(e) = inner.journal.put(&rec) {
            tracing::warn!(session = %self.id, error = %e, "journal write failed");
        }
        self.events.emit(CoreEvent::Session(SessionEvent::State {
            session: self.id.clone(),
            game: rec.game.clone(),
            state,
        }));
    }

    /// Shows the session as running with `game_mode`, unless it is being stopped: a stopping
    /// session (a stop, `NoWindow`, a hang) stays `Stopping` whatever gamepolicyd posts or the
    /// window probe finds as its window goes. `changed_only`: a Game Mode edge, shown only on a
    /// session that already runs (the first window is what makes it run). Checked and set under
    /// the record's lock, so a stop that lands between the two is not overwritten.
    fn show_running(&self, inner: &Inner, game_mode: GameModeState, changed_only: bool) {
        let rec = {
            let mut r = lock(&self.record);
            let running = matches!(r.state, SessionState::Running { .. });
            if self.user_stop.load(Ordering::Acquire)
                || matches!(
                    r.state,
                    SessionState::Stopping | SessionState::Exited { .. }
                )
                || (changed_only && !running)
            {
                return;
            }
            r.state = SessionState::Running { game_mode };
            r.clone()
        };
        if let Err(e) = inner.journal.put(&rec) {
            tracing::warn!(session = %self.id, error = %e, "journal write failed");
        }
        self.events.emit(CoreEvent::Session(SessionEvent::State {
            session: self.id.clone(),
            game: rec.game.clone(),
            state: rec.state,
        }));
    }

    fn update(&self, inner: &Inner, f: impl FnOnce(&mut SessionRecord)) {
        let rec = {
            let mut r = lock(&self.record);
            f(&mut r);
            r.clone()
        };
        if let Err(e) = inner.journal.put(&rec) {
            tracing::warn!(session = %self.id, error = %e, "journal write failed");
        }
    }
}

// ------------------------------------------------------------------------------------------------
// spawn (PrefixProcesses::spawn)

/// `PrefixProcesses::spawn`: a long-lived process with a ready probe and a deadline.
pub(crate) async fn spawn_process(
    inner: &Arc<Inner>,
    spec: ProcessSpec,
    io: &SessionIo,
) -> Result<StartedProcess, CoreError> {
    if io.cancel.is_cancelled() {
        return Err(CoreError::cancelled());
    }
    let host = inner.host(&spec.prefix)?;
    let env = host
        .env
        .compose(&inner.cfg.session, &spec.extra_env)
        .map_err(env_err)?;
    let program = program_for(&spec.launch_model, &host.runtime)?;
    let mut args = vec![spec.program.exe.as_str().to_owned()];
    args.extend(spec.program.args.iter().cloned());
    let cwd = default_cwd(&host, &spec.program)?;
    let exec = GuardedExec::new(unix(&program)?, args, env, cwd).map_err(env_err)?;
    let _op = inner.hold().await?;
    let (pid, start_time, server) = {
        let _serial = host.ops.lock().await;
        let linger = if spec.class == ProcClass::Steam {
            Linger::WARM
        } else {
            Linger::GAME
        };
        let server = inner.start_server(&host, linger).await?;
        if let LaunchModel::DirectShim { bundle } | LaunchModel::SpawnEmbedded { bundle } =
            &spec.launch_model
        {
            host.state().shims.push(bundle.as_path().to_path_buf());
        }
        let (pid, st) = inner.spawn_tracked(
            &host,
            &exec,
            spec.log.as_path(),
            spec.qos,
            spec.class,
            &exe_name(&spec.program),
            None,
            Some(inner.cfg.child_log_cap),
        )?;
        (pid, st, server)
    };
    let ready = wait_ready(
        inner,
        &host,
        pid,
        &spec.ready,
        spec.log.as_path(),
        spec.ready_deadline,
        io,
    )
    .await;
    if let Err(e) = ready {
        kill_one(inner, &host, pid).await;
        return Err(e.with_detail(format!("{} (pid {pid})", spec.program.exe)));
    }
    Ok(StartedProcess {
        pid,
        pgid: pid,
        start_time,
        wineserver: server,
        log: spec.log,
    })
}

/// The program's working directory: its own (the planner's: the game's folder on the drive that
/// maps it), else the prefix's `C:` ([`crate::supervisor::prefix_cwd`]; never the cwd of whoever
/// started wintomac), so a child without one is still attributable by cwd (§7.5).
fn default_cwd(host: &Host, program: &Program) -> Result<Option<UnixPath>, CoreError> {
    if let Some(c) = &program.cwd {
        return Ok(Some(c.clone()));
    }
    unix(&crate::supervisor::prefix_cwd(host.prefix.pfx.as_path())).map(Some)
}

async fn kill_one(inner: &Arc<Inner>, host: &Arc<Host>, pid: i32) {
    inner.os.signal_group(pid, crate::os::Sig::Kill);
    inner.os.signal(pid, crate::os::Sig::Kill);
    let st = host.live_pids(&|p| p.pid == pid);
    inner.wait_gone(host, &st, Duration::from_secs(5)).await;
}

/// Whether a window owned by `pids` is on screen.
fn has_window(os: &dyn Os, pids: &[i32]) -> bool {
    os.windows()
        .map(|w| {
            w.iter()
                .any(|w| pids.contains(&w.pid) && w.width > 1 && w.height > 1)
        })
        .unwrap_or(false)
}

async fn wait_ready(
    inner: &Arc<Inner>,
    host: &Arc<Host>,
    pid: i32,
    probe: &ReadyProbe,
    log: &Path,
    deadline: Millis,
    io: &SessionIo,
) -> Result<(), CoreError> {
    let started = Instant::now();
    let mut next_slow = Instant::now();
    loop {
        let ready = match probe {
            ReadyProbe::None => return Ok(()),
            ReadyProbe::LogLine { contains } => std::fs::read(log)
                .is_ok_and(|b| String::from_utf8_lossy(&b).contains(contains.as_str())),
            ReadyProbe::Window if Instant::now() >= next_slow => {
                next_slow = Instant::now() + Duration::from_millis(500);
                let os = inner.os.clone();
                tokio::task::spawn_blocking(move || has_window(&*os, &[pid]))
                    .await
                    .unwrap_or(false)
            }
            ReadyProbe::Registry { check } if Instant::now() >= next_slow => {
                next_slow = Instant::now() + Duration::from_millis(500);
                let query = WineTool::Reg(RegCmd::Query {
                    hive: check.hive,
                    key: check.key.clone(),
                    value: Some(check.value.clone()),
                });
                match inner
                    .exec_tool(host, &query, None, Duration::from_secs(30), &EnvSet::new())
                    .await
                {
                    Ok(out) if !out.timed_out => {
                        let text = std::fs::read_to_string(out.log.as_path()).unwrap_or_default();
                        crate::regfile::check_value(
                            crate::regfile::parse_query_value(&text, &check.value).as_ref(),
                            &check.expect,
                        )
                    }
                    _ => false,
                }
            }
            ReadyProbe::Window | ReadyProbe::Registry { .. } => false,
        };
        if ready {
            return Ok(());
        }
        host.reap(&*inner.os);
        if let Some(e) = host.exit_of(pid) {
            return Err(CoreError::internal(format!(
                "the process exited before it was ready (code {})",
                e.map(crate::os::Exit::status).unwrap_or(-1)
            )));
        }
        if started.elapsed() >= deadline.as_duration() {
            return Err(CoreError::timeout(format!(
                "not ready within {} ms",
                deadline.0
            )));
        }
        tokio::select! {
            () = io.cancel.cancelled() => return Err(CoreError::cancelled()),
            () = tokio::time::sleep(Duration::from_millis(25)) => {}
        }
    }
}

// ------------------------------------------------------------------------------------------------
// start (LaunchModelDriver::start)

pub(crate) fn title_of(plan: &LaunchPlan) -> String {
    let name = crate::procs::file_name(plan.program.exe.as_str());
    name.rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(name)
        .to_owned()
}

/// `Ok` while fewer than `max_gui_sessions` GUI sessions are live in `sessions` (§7.5), else the
/// "Stop X and start Y?" conflict.
fn gui_slot_free(
    inner: &Inner,
    sessions: &BTreeMap<SessionId, Arc<SessionCtl>>,
    plan: &LaunchPlan,
) -> Result<(), CoreError> {
    let live: Vec<String> = sessions
        .values()
        .filter(|s| s.gui)
        .map(|s| s.snapshot().title)
        .collect();
    let limit = inner.max_gui_sessions.load(Ordering::Acquire);
    if live.len() < limit {
        return Ok(());
    }
    Err(CoreError::conflict(format!(
        "Stop {} and start {}?",
        live.join(", "),
        title_of(plan)
    ))
    .with_detail(format!("max_gui_sessions = {limit} (§7.5)")))
}

/// The session dir's `plan.json` and `env.redacted`, then the journal row (§7.4 step 2:
/// journaled before anything spawns).
fn write_session_files(
    dir: &Path,
    plan: &LaunchPlan,
    env: &EnvSet,
    inner: &Inner,
    ctl: &SessionCtl,
) -> Result<(), CoreError> {
    std::fs::create_dir_all(dir).map_err(|e| io_err("mkdir", dir, e))?;
    let plan_json =
        serde_json::to_vec_pretty(plan).map_err(|e| CoreError::internal(e.to_string()))?;
    std::fs::write(dir.join("plan.json"), plan_json)
        .map_err(|e| io_err("write", &dir.join("plan.json"), e))?;
    let mut redacted = env.redacted_lines().join("\n");
    redacted.push('\n');
    std::fs::write(dir.join("env.redacted"), redacted)
        .map_err(|e| io_err("write", &dir.join("env.redacted"), e))?;
    let record = ctl.snapshot();
    inner
        .journal
        .put(&record)
        .map_err(|e| io_err("journal", inner.journal.dir(), e))
}

/// The launch sequence (see the module docs).
pub(crate) async fn start(
    inner: &Arc<Inner>,
    plan: &LaunchPlan,
    io: &SessionIo,
) -> Result<StartedProcess, CoreError> {
    if io.cancel.is_cancelled() {
        return Err(CoreError::cancelled());
    }
    if let LaunchModel::NativeMac { .. }
    | LaunchModel::External { .. }
    | LaunchModel::LaunchServicesStub { .. } = &plan.launch_model
    {
        return Err(CoreError::unsupported(format!(
            "the supervisor does not start launch model {} (a hand-off or an export stub)",
            plan.launch_model.key()
        )));
    }
    let host = inner.host(&plan.prefix)?;
    let program = program_for(&plan.launch_model, &host.runtime)?;
    if host.runtime.spec.artifact != plan.runtime {
        return Err(CoreError::invalid_input(format!(
            "the plan's runtime {} is not the one prefix {} is bound to",
            plan.runtime.id, plan.prefix
        )));
    }
    let gui = matches!(plan.kind, SessionKind::Game | SessionKind::Canary(_));
    let applaunch = crate::steam::is_applaunch(plan);
    if gui {
        // A cheap early refusal; the binding check is made again where the slot is taken.
        gui_slot_free(inner, &lock(&inner.sessions), plan)?;
    }
    let env = host
        .env
        .compose(&inner.cfg.session, &plan.env)
        .map_err(env_err)?;
    let mut args = vec![plan.program.exe.as_str().to_owned()];
    args.extend(plan.program.args.iter().cloned());
    let cwd = default_cwd(&host, &plan.program)?;
    let exec = GuardedExec::new(unix(&program)?, args, env.clone(), cwd).map_err(env_err)?;
    let started = Instant::now();
    let started_us = crate::os::now_micros();
    let dir = io.dir.as_path().to_path_buf();
    let log = dir.join("wine.log");
    let id = crate::ulid::new_session_id();
    let shim = match &plan.launch_model {
        LaunchModel::DirectShim { bundle } | LaunchModel::SpawnEmbedded { bundle } => {
            Some(bundle.as_path().to_path_buf())
        }
        _ => None,
    };
    let record = SessionRecord {
        schema: SessionRecord::SCHEMA,
        id: id.clone(),
        state: SessionState::Starting,
        kind: plan.kind.clone(),
        game: plan.game.clone(),
        title: title_of(plan),
        exe: plan.program.exe.as_str().to_owned(),
        prefix: plan.prefix.clone(),
        renderer: plan.chosen_choice().map(|c| c.renderer.clone()),
        launch_model: plan.launch_model.clone(),
        dir: io.dir.clone(),
        log: unix(&log)?,
        leader: None,
        pgid: None,
        wineserver: None,
        owner: inner.owner(),
        plan_inputs_hash: plan.provenance.inputs_hash,
        started_at_us: started_us,
        spawned_at_us: None,
        first_window_at_us: None,
        ended_at_us: None,
        installed_prefix: host.prefix.clone(),
        runtime: host.runtime.clone(),
        outcome: None,
    };
    let (done, _) = tokio::sync::watch::channel(None);
    let ctl = Arc::new(SessionCtl {
        id: id.clone(),
        host: host.clone(),
        events: io.events.clone(),
        record: Mutex::new(record),
        user_stop: AtomicBool::new(false),
        done,
        pids: Mutex::new(Vec::new()),
        exe: if applaunch {
            String::new()
        } else {
            exe_name(&plan.program)
        },
        gui,
        applaunch,
        without_client: crate::steam::runs_without_the_client(plan),
        deadlines: plan.deadlines,
        shim: shim.clone(),
        steam_title: plan.steam.is_some(),
        started,
        readopted: false,
        server_log_from: std::fs::metadata(inner.server_log(&host))
            .map(|m| m.len())
            .unwrap_or(0),
    });
    // §7.5: the GUI slot is checked and taken under one lock, so two concurrent starts cannot
    // both pass the check.
    {
        let mut sessions = lock(&inner.sessions);
        if gui {
            gui_slot_free(inner, &sessions, plan)?;
        }
        sessions.insert(id.clone(), ctl.clone());
    }
    if let Err(e) = write_session_files(&dir, plan, &env, inner, &ctl) {
        lock(&inner.sessions).remove(&id);
        return Err(e);
    }
    ctl.events.emit(CoreEvent::Session(SessionEvent::State {
        session: id.clone(),
        game: plan.game.clone(),
        state: SessionState::Starting,
    }));
    let launched = launch(inner, &host, plan, &exec, &log, &id, shim.as_deref(), &ctl).await;
    let (pid, start_time, server) = match launched {
        Ok(v) => v,
        Err(e) => {
            lock(&inner.sessions).remove(&id);
            let _ = inner.journal.remove(&id);
            return Err(e);
        }
    };
    *lock(&ctl.pids) = vec![(pid, pid, start_time)];
    ctl.update(inner, |r| {
        r.leader = Some(ProcRef { pid, start_time });
        r.pgid = Some(pid);
        r.wineserver = Some(server);
        r.spawned_at_us = Some(crate::os::now_micros());
    });
    ctl.set_state(inner, SessionState::WaitingWindow);
    let w_inner = inner.clone();
    let w_ctl = ctl.clone();
    tokio::spawn(async move { watch(w_inner, w_ctl).await });
    Ok(StartedProcess {
        pid,
        pgid: pid,
        start_time,
        wineserver: server,
        log: unix(&log)?,
    })
}

#[allow(clippy::too_many_arguments)]
async fn launch(
    inner: &Arc<Inner>,
    host: &Arc<Host>,
    plan: &LaunchPlan,
    exec: &GuardedExec,
    log: &Path,
    id: &SessionId,
    shim: Option<&Path>,
    ctl: &Arc<SessionCtl>,
) -> Result<(i32, u64, ProcRef), CoreError> {
    let _op = inner.hold().await?;
    let _serial = host.ops.lock().await;
    let server = inner.start_server(host, Linger::GAME).await?;
    // §7.4 step 3: reconcile. The default path has no ops; registry ops go through the online
    // writer; the rest is `wtm-prefix::reconcile` (WP-1.2), applied by the core before start.
    if !plan.prefix_ops.is_empty() {
        if crate::regfile::registry_ops(&plan.prefix_ops).is_err() {
            return Err(CoreError::unsupported(
                "non-registry prefix ops are reconciled by wtm-prefix (WP-1.2) before start",
            ));
        }
        reg_import(inner, host, &plan.prefix_ops).await?;
    }
    if let Some(b) = shim {
        host.state().shims.push(b.to_path_buf());
    }
    if ctl.user_stop.load(Ordering::Acquire) {
        return Err(CoreError::cancelled());
    }
    let (pid, start_time) = inner.spawn_tracked(
        host,
        exec,
        log,
        plan.qos,
        ProcClass::Game,
        &ctl.exe,
        Some(id.clone()),
        // The session's watcher caps `wine.log` itself, right after reading it, so a cut never
        // drops lines it has not classified yet.
        None,
    )?;
    Ok((pid, start_time, server))
}

// ------------------------------------------------------------------------------------------------
// the watcher

/// Reads new complete lines from a growing file; with a cap, cuts the file back (§7.7) right
/// after reading it, so a cut never drops a line that was not read.
struct Tail {
    path: PathBuf,
    offset: u64,
    partial: String,
    cap: Option<u64>,
}

impl Tail {
    fn new(path: PathBuf, offset: u64, cap: Option<u64>) -> Tail {
        Tail {
            path,
            offset,
            partial: String::new(),
            cap,
        }
    }

    fn read(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        // Up to 64 MB per call: a flood is read (and cut) in 4 MB chunks.
        for _ in 0..16 {
            let (mut more, full) = self.read_chunk();
            lines.append(&mut more);
            if !full {
                break;
            }
        }
        if let Some(cap) = self.cap
            && let Ok(Some(c)) = crate::logcap::enforce(&self.path, cap)
        {
            self.offset = c.kept;
            self.partial.clear();
        }
        lines
    }

    fn read_chunk(&mut self) -> (Vec<String>, bool) {
        const CHUNK: u64 = 4 * 1024 * 1024;
        let Ok(mut f) = std::fs::File::open(&self.path) else {
            return (Vec::new(), false);
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            // Cut back by someone else: carry on from its new end.
            self.offset = len;
            self.partial.clear();
            return (Vec::new(), false);
        }
        if len == self.offset || f.seek(SeekFrom::Start(self.offset)).is_err() {
            return (Vec::new(), false);
        }
        let mut buf = Vec::new();
        let n = f.take(CHUNK).read_to_end(&mut buf).unwrap_or(0);
        let n = u64::try_from(n).unwrap_or(0);
        self.offset += n;
        self.partial.push_str(&String::from_utf8_lossy(&buf));
        let mut lines: Vec<String> = self.partial.split('\n').map(str::to_owned).collect();
        self.partial = lines.pop().unwrap_or_default();
        (lines, n == CHUNK)
    }
}

/// `hud.csv`, written up to its cap (WP-4.2 task 7): at the cap one marker line says from which
/// frame on nothing is written ([`hud::cap_marker`]); the frames are still counted.
struct HudCsv {
    file: Option<std::fs::File>,
    cap: u64,
    bytes: u64,
    capped: bool,
    /// The last frame written.
    last: u64,
}

impl HudCsv {
    fn new(cap: u64) -> HudCsv {
        HudCsv {
            file: None,
            cap,
            bytes: 0,
            capped: false,
            last: 0,
        }
    }

    /// Appends `rows` to `<dir>/hud.csv`, created with its header on the first row.
    fn write(&mut self, dir: &Path, rows: &[hud::HudRow]) {
        if rows.is_empty() || self.capped {
            return;
        }
        if self.file.is_none() {
            let p = dir.join("hud.csv");
            // A re-adopted session appends to the file it had: where it stopped (its cap marker,
            // then nothing more) and its last frame (for the marker it may still write).
            self.bytes = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            if self.bytes > 0 {
                let tail = file_tail(&p, 4096);
                if tail.lines().last().is_some_and(hud::is_cap_marker) {
                    self.capped = true;
                    return;
                }
                if let Some((frame, _)) = hud::csv_rows(&tail).last() {
                    self.last = frame;
                }
            }
            self.file = crate::os::open_append(&p).ok();
            if self.bytes == 0
                && let Some(f) = self.file.as_mut()
                && writeln!(f, "{}", hud::CSV_HEADER).is_ok()
            {
                self.bytes += hud::CSV_HEADER.len() as u64 + 1;
            }
        }
        let Some(f) = self.file.as_mut() else {
            return;
        };
        for r in rows {
            let line = r.csv();
            if self.bytes + line.len() as u64 + 1 > self.cap {
                let _ = writeln!(f, "{}", hud::cap_marker(self.cap, self.last));
                self.capped = true;
                return;
            }
            if writeln!(f, "{line}").is_ok() {
                self.bytes += line.len() as u64 + 1;
                self.last = r.frame;
            }
        }
    }
}

/// The last `n` bytes of `p` (lossy; empty when it cannot be read).
fn file_tail(p: &Path, n: u64) -> String {
    let Ok(mut f) = std::fs::File::open(p) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if f.seek(SeekFrom::Start(len.saturating_sub(n))).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

struct Watch {
    ev: Evidence,
    hud: HudParser,
    hud_csv: HudCsv,
    /// Every frame, the steady state and the engage hitch (A1).
    frames: FrameStats,
    /// When the steady state starts (the first `on` edge + 1 s).
    steady_at: Option<Instant>,
    crash_at: Option<Instant>,
    server_died: bool,
    windows: WindowWatch,
    focus: FocusState,
    /// Game Mode's edges, current and best state (A2).
    gm: GameModeTrack,
    stages: Stages,
    /// The best overlay state seen (Steam titles only, U8).
    overlay: Option<OverlayState>,
    /// Steam's overlay renderer log was copied after the overlay loaded.
    overlay_log_copied: bool,
}

/// The steady state starts this long after the first Game Mode `on` edge (T4).
const STEADY_AFTER: Duration = Duration::from_secs(1);
/// How often the overlay diagnostic looks again while the game runs.
const OVERLAY_POLL: Duration = Duration::from_secs(10);
/// The stage probe's interval after the first window, and how long it goes on.
const STAGE_POLL: Duration = Duration::from_millis(250);
const STAGES_FOR: Duration = Duration::from_secs(30);

impl Watch {
    fn line(&mut self, inner: &Inner, dir: &Path, line: &str) {
        let line = line.trim_end_matches('\r');
        if let Some(code) = classify::exception_code(line)
            && self.ev.exception.is_none()
        {
            self.ev.exception = Some(code);
            self.crash_at = Some(Instant::now());
        }
        if classify::says_server_died(&inner.cfg.signatures, line) {
            self.server_died = true;
        }
        if let Some(m) = classify::match_line(&inner.cfg.signatures, LogSource::WineLog, line)
            && m.class != wtm_model::catalog::SignatureClass::Expected
            && !self.ev.matches.iter().any(|x| x.id == m.id)
        {
            self.ev.matches.push(m);
        }
        let rows = self.hud.push_line(line);
        self.hud_rows(dir, rows);
    }

    /// Counts rows and appends them to `hud.csv` ([`HudCsv`]).
    fn hud_rows(&mut self, dir: &Path, rows: Vec<hud::HudRow>) {
        for r in &rows {
            self.frames.push(r.interval_ms);
        }
        self.hud_csv.write(dir, &rows);
    }

    /// The frame statistics of the session so far, with A1's other measures.
    fn measured(&self) -> Measured {
        Measured {
            stages: self.stages,
            game_mode_on: self.gm.first_on(),
            hitch_ms: self.frames.hitch_ms(),
            hud_frames: self.frames.frames(),
            steady: self.frames.steady(),
            overlay: self.overlay,
        }
    }

    /// One Game Mode reading at `at`: an edge is emitted (and shown as the running state once the
    /// window is up and while the session runs, [`SessionCtl::show_running`]); the first `on`
    /// edge marks the frame position for the hitch and starts the clock of the steady state.
    fn game_mode(&mut self, inner: &Inner, ctl: &SessionCtl, state: GameModeState) {
        let at = ctl.started.elapsed();
        let Some(edge) = self.gm.observe(at, state) else {
            return;
        };
        ctl.events.emit(CoreEvent::Session(SessionEvent::GameMode {
            session: ctl.id.clone(),
            game_mode: edge,
        }));
        if self.windows.seen {
            ctl.show_running(inner, edge, true);
        }
        if edge == GameModeState::On && self.steady_at.is_none() {
            self.frames.mark_on(self.hud.frames_seen());
            self.steady_at = Some(Instant::now() + STEADY_AFTER);
        }
    }

    /// Marks the steady state's first frame once its time has come.
    fn steady_mark(&mut self, now: Instant) {
        if self.steady_at.is_some_and(|t| now >= t) && self.frames.steady_from().is_none() {
            self.frames.mark_steady(self.hud.frames_seen());
        }
    }

    /// `SessionEvent::Frame`: the steady percentiles once there are any, every frame counted.
    fn frame_event(&self, ctl: &SessionCtl) {
        if let Some((p50, p99, frames, steady)) = self.frames.event() {
            ctl.events.emit(CoreEvent::Session(SessionEvent::Frame {
                session: ctl.id.clone(),
                p50_milli: p50,
                p99_milli: p99,
                frames: Some(u32::try_from(frames).unwrap_or(u32::MAX)),
                steady: Some(steady),
            }));
        }
    }

    fn server_line(&mut self, inner: &Inner, line: &str) {
        if let Some(m) = classify::match_line(&inner.cfg.signatures, LogSource::WineserverLog, line)
        {
            if m.id.as_str() == classify::WINESERVER_DIED {
                self.server_died = true;
            }
            if !self.ev.matches.iter().any(|x| x.id == m.id) {
                self.ev.matches.push(m);
            }
        }
    }
}

/// The game-mode state of the shim pid (§11.6), read from LaunchServices and gamepolicyd's own
/// status (the notify key, [`Os::game_mode_status`]); see [`game_mode_state`].
fn probe_game_mode(os: &dyn Os, pid: i32, shim: &Path) -> GameModeState {
    let expected = bundle_id(shim);
    let identified = match (&expected, os.bundle_id(pid)) {
        (Some(e), Some(b)) => *e == b,
        (None, Some(_)) => true,
        _ => false,
    };
    if !identified {
        return GameModeState::NotEligible;
    }
    let status = os.game_mode_status();
    let frontmost = status == Some(GameModeStatus::On) && os.frontmost_pid() == Some(pid);
    game_mode_state(identified, status, frontmost)
}

/// The game-mode rule (§11.6), pure:
///
/// - `not_eligible` unless LaunchServices names the pid's app by the shim's bundle id;
/// - `on` only when gamepolicyd's status is `on` **and** the game is the frontmost app (the key
///   is global, and Game Mode is on only for the frontmost game, so `on` while another app is in
///   front is not this game's);
/// - `paused` when gamepolicyd's status is `paused`, whoever is in front: a paused status is
///   never read as `on` (attended run 1, row 6, where the old "key on or paused + frontmost"
///   rule would have reported `on` for a `paused` → `off` session);
/// - otherwise `identified` (status `off`, unreadable, or `on` for another app).
pub(crate) fn game_mode_state(
    identified: bool,
    status: Option<GameModeStatus>,
    frontmost: bool,
) -> GameModeState {
    if !identified {
        return GameModeState::NotEligible;
    }
    match status {
        Some(GameModeStatus::On) if frontmost => GameModeState::On,
        Some(GameModeStatus::Paused) => GameModeState::Paused,
        _ => GameModeState::Identified,
    }
}

/// `CFBundleIdentifier` from a bundle's Info.plist.
pub(crate) fn bundle_id(bundle: &Path) -> Option<String> {
    let text = std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?;
    let v = text
        .split("<key>CFBundleIdentifier</key>")
        .nth(1)?
        .split("<string>")
        .nth(1)?
        .split("</string>")
        .next()?
        .trim()
        .to_owned();
    (!v.is_empty()).then_some(v)
}

/// The focus to record (§19): `locked` when the screen is locked; `cli` without an app to hand
/// activation from; otherwise frontmost or not.
fn probe_focus(os: &dyn Os, activator: bool, pid: i32) -> FocusState {
    if os.screen_locked().unwrap_or(false) {
        return FocusState::ScreenLocked;
    }
    if !activator {
        return FocusState::Cli;
    }
    if os.frontmost_pid() == Some(pid) {
        FocusState::Frontmost
    } else {
        FocusState::UserActiveElsewhere
    }
}

/// Whether a window owned by the process with this argv can be a session's first window: a
/// Windows process of the game class (§7.4 step 7, a launcher's child). Not the Steam client's
/// (`steam.exe`, `steamwebhelper.exe`: they hold the shared Steam prefix's server, so a client
/// window would pass for the game's, letting the launch slot go and turning off the
/// `first_window` deadline; WP-3.2), and not Wine's own (`explorer.exe`).
fn game_window_owner(args: &str) -> bool {
    crate::procs::windows_exe(args).is_some() && crate::procs::class_of(args) == ExeClass::Game
}

/// The size of Wine's placeholder windows: a Wine process can own one off screen whichever Space
/// is shown (19 of 48 passing window cases, contract-changes "M3 overnight: shim-identity" §8),
/// so an off-screen window of this size is never a first window.
pub(crate) const WINE_PLACEHOLDER: (i32, i32) = (500, 500);

/// How far below a display's top edge a full-screen window may start: on a display with a camera
/// housing a full-screen app's window sits below it (the menu bar's height, 32–38 pt); elsewhere
/// it covers the display.
const FULL_SCREEN_TOP_BAND: i32 = 64;

/// The displays that show a full-screen Space, each with the owner of the window that fills it:
/// an on-screen window at the normal level spans the display's width, reaches its bottom edge and
/// starts at its top or within [`FULL_SCREEN_TOP_BAND`] below it. (A zoomed window with the Dock
/// hidden fits this too; see [`first_window_candidate`] for what that costs.)
pub(crate) fn full_screen_spaces(wins: &[WindowInfo], frames: &[Rect]) -> Vec<(Rect, i32)> {
    let mut v = Vec::new();
    for f in frames {
        if let Some(w) = wins.iter().find(|w| {
            w.on_screen
                && w.layer == 0
                && w.x == f.x
                && w.width == f.width
                && w.y + w.height == f.y + f.height
                && (0..=FULL_SCREEN_TOP_BAND).contains(&(w.y - f.y))
        }) {
            v.push((*f, w.pid));
        }
    }
    v
}

/// Whether a window can be a session's first window (§7.4 step 7, CCR-3.6-4): larger than 1x1,
/// and on screen, or off screen on a display that shows another app's full-screen Space
/// (`full_screen`, [`full_screen_spaces`]) and not one of Wine's placeholders (the game's own
/// window has the size it asked for).
///
/// `on_screen == false` does not say *why* a window is not shown: `kCGWindowListOptionAll` lists
/// a window on a Space that is not shown, a minimized one and a hidden (ordered-out) one alike.
/// A game that creates its window hidden at its own size and hangs before it shows it (a renderer
/// that stalls in device creation) must still end `NoWindow`, or the self-healing loop never moves
/// on; so an off-screen window counts only where a full-screen Space explains it. What is left:
/// a hidden window counts while another app fills that display (a full-screen Space, or a zoomed
/// window with the Dock hidden).
pub(crate) fn first_window_candidate(w: &WindowInfo, full_screen: &[(Rect, i32)]) -> bool {
    let (cx, cy) = (w.x + w.width / 2, w.y + w.height / 2);
    w.width > 1
        && w.height > 1
        && (w.on_screen
            || ((w.width, w.height) != WINE_PLACEHOLDER
                && full_screen.iter().any(|(f, owner)| {
                    *owner != w.pid
                        && (f.x..f.x + f.width).contains(&cx)
                        && (f.y..f.y + f.height).contains(&cy)
                })))
}

/// The owner of a window of the session: one of its pids, or a game-class Windows process tied to
/// its prefix's server (a launcher's child, [`game_window_owner`]), with whether every window of
/// that owner is off screen (on a display that shows another app's full-screen Space,
/// [`first_window_candidate`]). An owner with a window on screen is taken first.
/// The leader of an `-applaunch` session is `steam.exe`: a window of its own is the client's and
/// says nothing about the game, which would end the session at the hand-off's exit.
fn session_window(
    os: &dyn Os,
    pids: &[i32],
    applaunch: bool,
    server_dir: Option<&Path>,
    foreign: &mut BTreeSet<i32>,
) -> Option<(i32, bool)> {
    let wins = os.all_windows().ok()?;
    let full_screen = if wins.iter().any(|w| !w.on_screen) {
        full_screen_spaces(&wins, &os.display_frames())
    } else {
        Vec::new()
    };
    // owner → whether it has a window on screen
    let mut owners: BTreeMap<i32, bool> = BTreeMap::new();
    for w in wins
        .iter()
        .filter(|w| first_window_candidate(w, &full_screen))
    {
        *owners.entry(w.pid).or_default() |= w.on_screen;
    }
    let ordered: Vec<(i32, bool)> = owners
        .iter()
        .filter(|(_, on)| **on)
        .chain(owners.iter().filter(|(_, on)| !**on))
        .map(|(p, on)| (*p, !*on))
        .collect();
    let its_own = |p: &i32| {
        pids.contains(p)
            && (!applaunch
                || os
                    .process(*p)
                    .ok()
                    .flatten()
                    .is_some_and(|i| game_window_owner(&i.args)))
    };
    if let Some(found) = ordered.iter().find(|(p, _)| its_own(p)) {
        return Some(*found);
    }
    let sd = server_dir?;
    let fresh: Vec<i32> = ordered
        .iter()
        .map(|(p, _)| *p)
        .filter(|p| !foreign.contains(p))
        .collect();
    let wine_owned: Vec<i32> = fresh
        .iter()
        .copied()
        .filter(|p| {
            os.process(*p)
                .ok()
                .flatten()
                .is_some_and(|i| game_window_owner(&i.args))
        })
        .collect();
    foreign.extend(fresh.iter().filter(|p| !wine_owned.contains(p)));
    if wine_owned.is_empty() {
        return None;
    }
    let maps = os.mappings_of(&wine_owned).ok()?;
    let ours: BTreeSet<i32> = maps
        .iter()
        .filter(|(pid, m)| wine_owned.contains(pid) && m.starts_with(sd))
        .map(|(pid, _)| *pid)
        .collect();
    let found = ordered.iter().find(|(p, _)| ours.contains(p)).copied();
    if found.is_none() {
        foreign.extend(wine_owned);
    }
    found
}

/// The stages the session's window probe looks for after the first window: a window of `pids` on
/// screen that covers a display (fullscreen), and one of `pids` the frontmost app.
fn stage_facts(os: &dyn Os, pids: &[i32]) -> (bool, bool) {
    let frames = os.display_frames();
    let fullscreen = !frames.is_empty()
        && os.windows().is_ok_and(|ws| {
            ws.iter()
                .any(|w| pids.contains(&w.pid) && frames.iter().any(|f| w.covers(f)))
        });
    let frontmost = os.frontmost_pid().is_some_and(|p| pids.contains(&p));
    (fullscreen, frontmost)
}

/// What one window probe found.
#[derive(Debug, Default)]
struct WindowAnswer {
    /// The first window's owner, and whether that window is on a Space that is not shown.
    first: Option<(i32, bool)>,
    fullscreen: bool,
    frontmost: bool,
    foreign: BTreeSet<i32>,
}

/// What a [`WindowWatch::tick`] brings.
#[derive(Debug, Default)]
struct WindowTick {
    first: Option<(i32, bool)>,
    fullscreen: bool,
    frontmost: bool,
}

/// The window poll (§7.4 step 7), beside the exit poll and never on its path (WP-3.2, carried
/// from WP-1.5): a slow WindowServer answer (5.3 s seen in a fresh process) must not delay the
/// classification of the leader's exit (T8). A probe still in flight at the session's end is
/// dropped: nothing classifies on the window then, and the session is over. After the first
/// window it looks for the fullscreen and frontmost stages ([`STAGE_POLL`], up to
/// [`STAGES_FOR`]), from the next turn on: the probe that finds the first window answers with
/// it alone, so a slow stage fact (a fresh process's first frontmost query) never delays it.
struct WindowWatch {
    seen: bool,
    /// The first window's owner (the activation's target).
    owner: Option<i32>,
    foreign: BTreeSet<i32>,
    /// The probe in flight and when it started.
    probe: Option<(Instant, tokio::task::JoinHandle<WindowAnswer>)>,
    next: Instant,
    /// When the newest probe that answered had started.
    answered: Option<Instant>,
    /// Stage probes go on until then.
    stages_until: Option<Instant>,
}

impl WindowWatch {
    fn new(seen: bool) -> WindowWatch {
        WindowWatch {
            seen,
            owner: None,
            foreign: BTreeSet::new(),
            probe: None,
            next: Instant::now(),
            answered: None,
            stages_until: None,
        }
    }

    /// Whether the session has no window by `deadline`: a probe that started at or after it has
    /// answered without one. A probe that started earlier says nothing about the deadline, however
    /// late it answers (a first WindowServer connection can take tens of seconds under load).
    fn no_window_by(&self, deadline: Instant) -> bool {
        !self.seen && self.answered.is_some_and(|started| started >= deadline)
    }

    /// Takes a finished probe's answer and starts the next probe when one is due; never waits
    /// for one. `stages`: the stage probes still have something to find.
    async fn tick(&mut self, inner: &Inner, ctl: &SessionCtl, stages: bool) -> WindowTick {
        let mut t = WindowTick::default();
        let done = match self.probe.as_ref() {
            Some((_, h)) if h.is_finished() => self.probe.take(),
            _ => None,
        };
        if let Some((started, h)) = done {
            let a = h.await.unwrap_or_default();
            self.foreign = a.foreign;
            self.answered = Some(started);
            if !self.seen
                && let Some(first) = a.first
            {
                self.seen = true;
                self.owner = Some(first.0);
                t.first = Some(first);
                // The stage probes start at the next turn, not a window poll later.
                self.next = Instant::now();
            }
            t.fullscreen = a.fullscreen;
            t.frontmost = a.frontmost;
        }
        let now = Instant::now();
        let due = !self.seen || (stages && self.stages_until.is_some_and(|u| now < u));
        if due && self.probe.is_none() && now >= self.next {
            let want_first = !self.seen;
            self.next = now
                + if want_first {
                    inner.cfg.timings.window_poll
                } else {
                    STAGE_POLL
                };
            let mut pids: Vec<i32> = if ctl.applaunch {
                Vec::new()
            } else {
                ctl.pids().iter().map(|(p, _, _)| *p).collect()
            };
            pids.extend(self.owner);
            let all: Vec<i32> = ctl.pids().iter().map(|(p, _, _)| *p).collect();
            let os = inner.os.clone();
            let server_dir = ctl.host.server_dir.clone();
            let applaunch = ctl.applaunch;
            let mut foreign = std::mem::take(&mut self.foreign);
            self.probe = Some((
                now,
                tokio::task::spawn_blocking(move || {
                    // A probe for the first window answers with the window alone, and the next
                    // probe looks for the stages: the first window never waits for a stage fact.
                    // In Q8b run 1 a fresh process's first frontmost query (its process-manager
                    // check-in, about 2.3 s) held back the answer that carried the first window
                    // until the 4.25 s program had exited.
                    if want_first {
                        let first = session_window(
                            &*os,
                            &all,
                            applaunch,
                            server_dir.as_deref(),
                            &mut foreign,
                        );
                        return WindowAnswer {
                            first,
                            foreign,
                            ..WindowAnswer::default()
                        };
                    }
                    let (fullscreen, frontmost) = stage_facts(&*os, &pids);
                    WindowAnswer {
                        first: None,
                        fullscreen,
                        frontmost,
                        foreign,
                    }
                }),
            ));
        }
        t
    }
}

/// The game-class processes of the prefix that no other session claims and that we did not start
/// as something else (tools, the Steam client).
async fn game_procs(inner: &Arc<Inner>, ctl: &Arc<SessionCtl>) -> Vec<(i32, i32, u64)> {
    let host = ctl.host.clone();
    host.reap(&*inner.os);
    let scope = host.scope();
    let ours: Vec<i32> = ctl.pids().iter().map(|(p, _, _)| *p).collect();
    let others: Vec<i32> = {
        let sessions = lock(&inner.sessions);
        sessions
            .values()
            .filter(|s| s.id != ctl.id && s.host.id == host.id)
            .flat_map(|s| s.pids().into_iter().map(|(p, _, _)| p))
            .collect()
    };
    let not_game: Vec<i32> = host
        .state()
        .procs
        .iter()
        .filter(|p| {
            p.class != ProcClass::Game
                || (p.session.is_some() && p.session.as_ref() != Some(&ctl.id))
        })
        .map(|p| p.pid)
        .collect();
    let leader_gone: Vec<i32> = host
        .state()
        .procs
        .iter()
        .filter(|p| !p.live())
        .map(|p| p.pid)
        .collect();
    let (inner, ctl) = (inner.clone(), ctl.clone());
    let me = i32::try_from(std::process::id()).unwrap_or(0);
    tokio::task::spawn_blocking(move || {
        // Sessions another wintomac process runs in the same prefix (the shared Steam prefix,
        // `run --exe`'s `s-exe-<rt8>`): their process groups are theirs, not a hand-off of this
        // one.
        let foreign_groups = foreign_session_groups(&inner, &ctl);
        let Ok(snap) = Inner::snapshot(&*inner.os) else {
            return Vec::new();
        };
        snap.attribute(&scope, me)
            .into_iter()
            .filter(|a| {
                a.class == ExeClass::Game
                    && a.reason != Reason::RuntimeOnly
                    && !others.contains(&a.pid)
                    && !foreign_groups.contains(&a.pgid)
                    && !not_game.contains(&a.pid)
                    && !(ours.contains(&a.pid) && leader_gone.contains(&a.pid))
                    && !crate::procs::is_wineserver(&a.args)
            })
            .map(|a| (a.pid, a.pgid, a.start_time))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// The process groups of the live sessions other processes journaled in `ctl`'s prefix.
fn foreign_session_groups(inner: &Inner, ctl: &SessionCtl) -> Vec<i32> {
    let me = inner.owner();
    inner
        .journal
        .list()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.is_live() && r.id != ctl.id && r.prefix == ctl.host.id && r.owner != me)
        .filter(|r| owner_alive(&*inner.os, &r.owner))
        .filter_map(|r| r.pgid)
        .collect()
}

/// Whether every pid in `pids` is gone (reaping ours).
fn all_gone(inner: &Inner, host: &Host, pids: &[(i32, i32, u64)]) -> bool {
    host.reap(&*inner.os);
    let st = host.state();
    pids.iter().all(
        |(pid, _, start)| match st.procs.iter().find(|p| p.pid == *pid) {
            Some(p) if p.child.is_some() => !p.live(),
            _ => match inner.os.process(*pid) {
                Ok(Some(i)) => i.zombie || !same_start(i.start_time, *start),
                Ok(None) => true,
                Err(_) => !inner.os.alive(*pid),
            },
        },
    )
}

/// Runs stop rungs on a session from `from` down the ladder (§7.5) until its processes are gone.
async fn ladder(inner: &Arc<Inner>, ctl: &Arc<SessionCtl>, from: StopMode) {
    for mode in [StopMode::Graceful, StopMode::Terminate, StopMode::Kill] {
        if mode < from {
            continue;
        }
        let _ = session_rung(inner, ctl, mode).await;
        if all_gone(inner, &ctl.host, &ctl.pids()) {
            return;
        }
    }
}

/// One rung on a session's processes.
async fn session_rung(
    inner: &Arc<Inner>,
    ctl: &Arc<SessionCtl>,
    mode: StopMode,
) -> Result<(), CoreError> {
    let id = ctl.id.clone();
    let pids: Vec<i32> = ctl.pids().iter().map(|(p, _, _)| *p).collect();
    let select = move |p: &Tracked| p.session.as_ref() == Some(&id) || pids.contains(&p.pid);
    let waits = RungWaits {
        graceful: ctl.deadlines.stop_graceful.as_duration(),
        term: ctl.deadlines.stop_term.as_duration(),
    };
    inner
        .stop_rung(&ctl.host, &select, mode, false, waits)
        .await
}

/// The watcher (see the module docs).
pub(crate) async fn watch(inner: Arc<Inner>, ctl: Arc<SessionCtl>) {
    let os = inner.os.clone();
    let t = inner.cfg.timings.clone();
    let rec = ctl.snapshot();
    let dir = ctl.dir();
    let host = ctl.host.clone();
    let mut tail = Tail::new(
        rec.log.as_path().to_path_buf(),
        0,
        Some(inner.cfg.session_log_cap),
    );
    let mut stail = Tail::new(inner.server_log(&host), ctl.server_log_from, None);
    let focus = {
        let os = os.clone();
        tokio::task::spawn_blocking(move || probe_focus(&*os, false, 0))
            .await
            .unwrap_or(FocusState::Cli)
    };
    let mut stages = Stages::default();
    // A re-adopted session keeps the first window its record has.
    if let Some(at) = rec.first_window_at_us {
        stages.first_window = Some(Duration::from_micros(at.saturating_sub(rec.started_at_us)));
    }
    let mut w = Watch {
        ev: Evidence {
            without_client: ctl.without_client,
            ..Evidence::default()
        },
        hud: HudParser::new(),
        hud_csv: HudCsv::new(hud::HUD_CSV_CAP),
        frames: FrameStats::new(),
        steady_at: None,
        crash_at: None,
        server_died: false,
        windows: WindowWatch::new(rec.first_window_at_us.is_some()),
        focus,
        gm: GameModeTrack::new(),
        stages,
        overlay: None,
        overlay_log_copied: false,
    };
    let mut cause: Option<EndCause> = None;
    let leader = ctl.leader();
    let leader_pid = leader.map(|l| l.0).unwrap_or(0);
    // gamepolicyd's notify key, one registration per session; its first answer is spent here,
    // so the first timed probe keeps its delay.
    let mut gm_watch: Option<Box<dyn GameModeWatch>> = match &ctl.shim {
        Some(_) => {
            let os = os.clone();
            tokio::task::spawn_blocking(move || {
                let mut g = os.game_mode_watch();
                if let Some(g) = g.as_mut() {
                    let _ = g.changed();
                }
                g
            })
            .await
            .ok()
            .flatten()
        }
        None => None,
    };
    let mut next_tail = Instant::now();
    let mut next_gm = Instant::now() + Duration::from_millis(1500);
    let mut next_stopfile = Instant::now();
    let mut next_frame_event = Instant::now() + Duration::from_secs(2);
    let mut next_start_check = Instant::now() + Duration::from_secs(1);
    let mut next_overlay: Option<Instant> = None;
    let deadline = ctl.started + ctl.deadlines.first_window.as_duration();

    let pump = |w: &mut Watch, tail: &mut Tail, stail: &mut Tail| {
        for l in tail.read() {
            w.line(&inner, &dir, &l);
        }
        for l in stail.read() {
            w.server_line(&inner, &l);
        }
    };

    // Phase 1: until the leader exits.
    let exit_status: Option<i32> = loop {
        let now = Instant::now();
        if now >= next_stopfile {
            next_stopfile = now + Duration::from_millis(250);
            if let Some(mode) = take_stop_request(&dir) {
                ctl.user_stop.store(true, Ordering::Release);
                ctl.set_state(&inner, SessionState::Stopping);
                let _ = session_rung(&inner, &ctl, mode).await;
            }
        }
        host.reap(&*os);
        if let Some(e) = host.exit_of(leader_pid) {
            break e.map(crate::os::Exit::status);
        }
        if ctl.readopted && now >= next_start_check {
            next_start_check = now + Duration::from_secs(1);
            if let Some((pid, _, start)) = leader {
                let gone = match os.process(pid) {
                    Ok(Some(i)) => i.zombie || !same_start(i.start_time, start),
                    Ok(None) => true,
                    Err(_) => false,
                };
                if gone {
                    if let Some(p) = host.state().procs.iter_mut().find(|p| p.pid == pid) {
                        p.exit = Some(None);
                    }
                    break None;
                }
            }
        }
        if now >= next_tail {
            next_tail = now + t.tail_poll;
            pump(&mut w, &mut tail, &mut stail);
            // A2: gamepolicyd posted its key since the last look: probe now.
            if let Some(g) = gm_watch.as_mut()
                && g.changed()
            {
                next_gm = now;
            }
            w.steady_mark(now);
        }
        if (w.server_died || host.state().server_died) && cause.is_none() {
            // §7.5 "Server death": the orphans of the prefix are killed at once (idempotent:
            // the monitor may have started it), then this session ends with them.
            cause = Some(EndCause::ServerDied);
            inner.server_death(&host).await;
            ladder(&inner, &ctl, StopMode::Kill).await;
        }
        // The window is a game-class process's, not the `-applaunch` hand-off's, which is about
        // to go: the game gets the activation.
        let activate = (!ctl.applaunch).then_some(leader_pid);
        if window_tick(&inner, &ctl, &mut w, activate).await && ctl.steam_title {
            next_overlay = Some(Instant::now() + OVERLAY_POLL);
        }
        if cause.is_none() && w.windows.no_window_by(deadline) {
            cause = Some(EndCause::NoWindow);
            ctl.set_state(&inner, SessionState::Stopping);
            ladder(&inner, &ctl, StopMode::Graceful).await;
        }
        if let Some(t0) = w.crash_at
            && cause.is_none()
            && t0.elapsed() >= t.hung_after_crash
        {
            cause = Some(EndCause::Hung);
            ctl.set_state(&inner, SessionState::Stopping);
            ladder(&inner, &ctl, StopMode::Terminate).await;
        }
        if let Some(shim) = &ctl.shim
            && now >= next_gm
        {
            next_gm = now + next_probe_in(w.gm.current(), ctl.started.elapsed(), t.game_mode_poll);
            let os2 = os.clone();
            let shim = shim.clone();
            let gm = tokio::task::spawn_blocking(move || probe_game_mode(&*os2, leader_pid, &shim))
                .await
                .unwrap_or(GameModeState::NotEligible);
            w.game_mode(&inner, &ctl, gm);
        }
        if next_overlay.is_some_and(|at| now >= at) {
            next_overlay = Some(now + OVERLAY_POLL);
            overlay_look(&inner, &ctl, &mut w, true).await;
        }
        if now >= next_frame_event {
            next_frame_event = now + Duration::from_secs(2);
            w.frame_event(&ctl);
        }
        tokio::time::sleep(t.exit_poll).await;
    };
    pump(&mut w, &mut tail, &mut stail);
    w.ev.exit_status = if ctl.readopted { None } else { exit_status };
    if ctl.user_stop.load(Ordering::Acquire) {
        cause = Some(EndCause::StoppedByUser);
    }
    let first_cause = cause.unwrap_or(EndCause::Exited);
    let mut outcome = classify::classify(first_cause, &w.ev);
    let mut elapsed = ctl.started.elapsed();
    // The leader is gone: whatever the overlay diagnostic sees now is the UI's.
    if w.windows.seen && ctl.steam_title {
        overlay_look(&inner, &ctl, &mut w, false).await;
    }
    // A short session's best Game Mode from gamepolicyd's own log, read while the session drains
    // ("Attended run 2 fixes" item 3); joined in `finish`, after the drain.
    let gamepolicyd = (ctl.shim.is_some()
        && !ctl.applaunch
        && !ctl.readopted
        && leader_pid > 0
        && w.gm.best() != GameModeState::On
        && elapsed < telemetry::GAMEPOLICYD_LOG_MAX_SESSION)
        .then(|| {
            let os = os.clone();
            let last = elapsed + Duration::from_secs(15);
            (
                leader_pid,
                tokio::task::spawn_blocking(move || os.game_mode_log(last)),
            )
        });

    // Phase 2: the prefix must hold no game-class process for `quiet_after_exit`; game-class
    // processes that outlive `exit_grace` are a launcher hand-off and the session follows them.
    // The `-applaunch` hand-off's exit says nothing about the game (§12.2 step 10): until the
    // game's window the session waits for the client to start it, bounded by `first_window`, and
    // follows what appears at once.
    let exited_at = Instant::now();
    let mut quiet_since: Option<Instant> = None;
    let mut gave_up: Option<EndCause> = None;
    loop {
        if let Some(mode) = take_stop_request(&dir) {
            ctl.user_stop.store(true, Ordering::Release);
            let _ = session_rung(&inner, &ctl, mode).await;
        }
        pump(&mut w, &mut tail, &mut stail);
        let procs = game_procs(&inner, &ctl).await;
        if ctl.applaunch || !procs.is_empty() {
            window_tick(&inner, &ctl, &mut w, None).await;
        }
        let stopping = ctl.user_stop.load(Ordering::Acquire);
        let waiting =
            ctl.applaunch && first_cause == EndCause::Exited && !stopping && !w.windows.seen;
        if waiting && (w.server_died || host.state().server_died) {
            inner.server_death(&host).await;
            ladder(&inner, &ctl, StopMode::Kill).await;
            gave_up = Some(EndCause::ServerDied);
            break;
        }
        if waiting && w.windows.no_window_by(deadline) {
            adopt_pids(&ctl, &procs);
            give_up_on_the_window(&inner, &ctl).await;
            gave_up = Some(EndCause::NoWindow);
            break;
        }
        if procs.is_empty() {
            if waiting {
                quiet_since = None;
            } else {
                let since = *quiet_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= t.quiet_after_exit {
                    break;
                }
            }
        } else {
            quiet_since = None;
            if ctl.applaunch || exited_at.elapsed() >= ctl.deadlines.exit_grace.as_duration() {
                let stopped = stopping
                    || matches!(
                        first_cause,
                        EndCause::NoWindow | EndCause::Hung | EndCause::ServerDied
                    );
                if stopped {
                    // The session is being stopped: what it left is ended with it.
                    adopt_pids(&ctl, &procs);
                    ladder(&inner, &ctl, StopMode::Terminate).await;
                } else {
                    // A launcher hand-off: follow the processes it started until they are gone.
                    adopt_pids(&ctl, &procs);
                    if !waiting {
                        ctl.set_state(
                            &inner,
                            SessionState::Running {
                                game_mode: w.gm.current(),
                            },
                        );
                    }
                    let deadline = ctl.applaunch.then_some(deadline);
                    let f =
                        follow(&inner, &ctl, &dir, &mut w, &mut tail, &mut stail, deadline).await;
                    if f == Followed::NoWindow {
                        give_up_on_the_window(&inner, &ctl).await;
                        gave_up = Some(EndCause::NoWindow);
                        break;
                    }
                    outcome = classify::classify(handoff_end(&ctl, &w), &w.ev);
                    elapsed = ctl.started.elapsed();
                    quiet_since = None;
                }
            }
        }
        tokio::time::sleep(t.quiet_poll).await;
    }
    // `-applaunch`: the hand-off's exit never was the session's end.
    let end = gave_up.or_else(|| {
        (ctl.applaunch && first_cause == EndCause::Exited).then(|| handoff_end(&ctl, &w))
    });
    if let Some(cause) = end {
        outcome = classify::classify(cause, &w.ev);
        elapsed = ctl.started.elapsed();
    }
    // The HUD's last line is held until the next one; there is none now.
    let last = w.hud.finish();
    w.hud_rows(&dir, last);
    let measured = w.measured();
    finish(
        &inner,
        &ctl,
        outcome,
        Millis::from(elapsed),
        w.focus,
        w.gm,
        measured,
        gamepolicyd,
    )
    .await;
}

/// One turn of the window probe ([`WindowWatch::tick`]): the stages it saw and, at the first
/// window, [`first_window`] with the activation for `activate` (the leader) or else the window's
/// owner. True when this turn saw the first window. Every stage this turn saw is at the same
/// time, so a stage seen with the first window is never earlier than it (`activation_ms` is then
/// 0, not missing).
async fn window_tick(
    inner: &Arc<Inner>,
    ctl: &Arc<SessionCtl>,
    w: &mut Watch,
    activate: Option<i32>,
) -> bool {
    let t = w.windows.tick(inner, ctl, w.stages.pending()).await;
    let at = ctl.started.elapsed();
    if t.fullscreen {
        Stages::see(&mut w.stages.fullscreen, at);
    }
    if t.frontmost {
        Stages::see(&mut w.stages.frontmost, at);
    }
    match t.first {
        Some((owner, offscreen)) => {
            first_window(inner, ctl, w, activate.unwrap_or(owner), offscreen, at).await;
            true
        }
        None => false,
    }
}

/// The session's first window (§7.4 steps 7–8): journaled (which lets the launch slot go), the
/// activation handed to `pid`, the focus read, `Running`. A window on a Space that is not shown
/// counts (CCR-3.6-4): the activation brings it forward where there is an activator (the app).
/// `at`: when the probe's answer was taken (the turn's time, [`window_tick`]).
async fn first_window(
    inner: &Arc<Inner>,
    ctl: &Arc<SessionCtl>,
    w: &mut Watch,
    pid: i32,
    offscreen: bool,
    at: Duration,
) {
    w.ev.windowed = true;
    Stages::see(&mut w.stages.first_window, at);
    w.windows.stages_until = Some(Instant::now() + STAGES_FOR);
    ctl.update(inner, |r| {
        r.first_window_at_us = Some(crate::os::now_micros())
    });
    if offscreen {
        tracing::info!(
            session = %ctl.id,
            pid,
            "the first window is off screen under another app's full-screen Space (CCR-3.6-4)"
        );
    }
    let activator = inner.cfg.activator.clone();
    let activates = activator.is_some();
    if let Some(a) = activator {
        let _ = tokio::task::spawn_blocking(move || a(pid)).await;
    }
    let os = inner.os.clone();
    w.focus = tokio::task::spawn_blocking(move || probe_focus(&*os, activates, pid))
        .await
        .unwrap_or(w.focus);
    if w.focus == FocusState::Frontmost {
        Stages::see(&mut w.stages.frontmost, ctl.started.elapsed());
    }
    ctl.show_running(inner, w.gm.current(), false);
    if ctl.steam_title {
        overlay_look(inner, ctl, w, true).await;
    }
}

/// The overlay diagnostic (U8, research 09 §2 item 1): the overlay DLL mapped in the session's
/// live processes (`mapped`; none once the leader is gone) and the overlay UI on the session's
/// server. Keeps the best state and copies Steam's renderer log the first time the overlay shows.
async fn overlay_look(inner: &Arc<Inner>, ctl: &Arc<SessionCtl>, w: &mut Watch, mapped: bool) {
    let os = inner.os.clone();
    let pids: Vec<i32> = if mapped {
        ctl.pids().iter().map(|(p, _, _)| *p).collect()
    } else {
        Vec::new()
    };
    let server_dir = ctl.host.server_dir.clone();
    let state =
        tokio::task::spawn_blocking(move || probe_overlay(&*os, &pids, server_dir.as_deref()))
            .await
            .unwrap_or(OverlayState::Absent);
    w.overlay = Some(w.overlay.map_or(state, |o| o.max(state)));
    if state > OverlayState::Absent && !w.overlay_log_copied {
        w.overlay_log_copied = copy_overlay_log(ctl);
    }
}

/// See [`overlay_look`].
fn probe_overlay(os: &dyn Os, pids: &[i32], server_dir: Option<&Path>) -> OverlayState {
    let mapped: Vec<PathBuf> = if pids.is_empty() {
        Vec::new()
    } else {
        os.mappings_of(pids)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, p)| p)
            .collect()
    };
    let ui = server_dir.is_some_and(|sd| {
        let ui: Vec<i32> = os
            .processes()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| !p.zombie && telemetry::is_overlay_ui(&p.args))
            .map(|p| p.pid)
            .collect();
        !ui.is_empty()
            && os
                .mappings_of(&ui)
                .is_ok_and(|m| m.iter().any(|(_, f)| f.starts_with(sd)))
    });
    OverlayState::of(&mapped, ui)
}

/// Copies Steam's overlay renderer log (`telemetry::OVERLAY_RENDERER_LOG`, at most 1 MiB) into the
/// session dir when it was written since the session started; whether it did.
fn copy_overlay_log(ctl: &SessionCtl) -> bool {
    let rec = ctl.snapshot();
    let src = ctl
        .host
        .prefix
        .pfx
        .as_path()
        .join(telemetry::OVERLAY_RENDERER_LOG);
    let since = std::time::UNIX_EPOCH + Duration::from_micros(rec.started_at_us);
    let fresh = std::fs::metadata(&src)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t >= since);
    if !fresh {
        return false;
    }
    let Ok(f) = std::fs::File::open(&src) else {
        return false;
    };
    let mut buf = Vec::new();
    if f.take(1024 * 1024).read_to_end(&mut buf).is_err() {
        return false;
    }
    std::fs::write(
        rec.dir.as_path().join(telemetry::OVERLAY_RENDERER_COPY),
        buf,
    )
    .is_ok()
}

/// Why a session that followed a hand-off ended.
fn handoff_end(ctl: &SessionCtl, w: &Watch) -> EndCause {
    if ctl.user_stop.load(Ordering::Acquire) {
        EndCause::StoppedByUser
    } else if w.server_died || ctl.host.state().server_died {
        EndCause::ServerDied
    } else {
        EndCause::Handoff
    }
}

/// An `-applaunch` session past `first_window` with no window: what it adopted is stopped, as
/// the deadline stops any session (§7.6 "No window").
async fn give_up_on_the_window(inner: &Arc<Inner>, ctl: &Arc<SessionCtl>) {
    ctl.set_state(inner, SessionState::Stopping);
    ladder(inner, ctl, StopMode::Terminate).await;
}

/// Adds processes a launcher started to the session (tracked without a child: not ours to reap).
fn adopt_pids(ctl: &SessionCtl, procs: &[(i32, i32, u64)]) {
    let mut pids = lock(&ctl.pids);
    let mut st = ctl.host.state();
    for (pid, pgid, start) in procs {
        if !pids.iter().any(|(p, _, _)| p == pid) {
            pids.push((*pid, *pgid, *start));
        }
        if !st.procs.iter().any(|p| p.pid == *pid && p.live()) {
            st.procs.push(Tracked {
                pid: *pid,
                pgid: *pgid,
                start_time: *start,
                class: ProcClass::Game,
                program: String::new(),
                session: Some(ctl.id.clone()),
                child: None,
                exit: None,
                log: PathBuf::new(),
            });
        }
    }
}

/// How following a hand-off ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Followed {
    Gone,
    /// No window by the deadline it was given.
    NoWindow,
}

/// Follows handed-off processes until they are gone (with stop requests, the log tail and the
/// window poll: a launcher that exits before the game's window leaves the first window to this
/// loop) or, without a window, until `deadline`.
async fn follow(
    inner: &Arc<Inner>,
    ctl: &Arc<SessionCtl>,
    dir: &Path,
    w: &mut Watch,
    tail: &mut Tail,
    stail: &mut Tail,
    deadline: Option<Instant>,
) -> Followed {
    loop {
        if let Some(mode) = take_stop_request(dir) {
            ctl.user_stop.store(true, Ordering::Release);
            let _ = session_rung(inner, ctl, mode).await;
        }
        for l in tail.read() {
            w.line(inner, dir, &l);
        }
        for l in stail.read() {
            w.server_line(inner, &l);
        }
        window_tick(inner, ctl, w, None).await;
        w.steady_mark(Instant::now());
        let pids: Vec<(i32, i32, u64)> = ctl.pids().into_iter().skip(1).collect();
        if all_gone(inner, &ctl.host, &pids) {
            return Followed::Gone;
        }
        if deadline.is_some_and(|d| w.windows.no_window_by(d))
            && !ctl.user_stop.load(Ordering::Acquire)
        {
            return Followed::NoWindow;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// gamepolicyd's log of a short session's time range, beside `wine.log` (at most 1 MiB).
pub const GAMEPOLICYD_LOG: &str = "gamepolicyd.log";

/// The session's Game Mode edges, beside `wine.log`: `t_ms,state` per edge (`t_ms` from the
/// session's start), the timeline WP-4.4's diagnostics bundle carries. Not written when there was
/// no edge.
pub const GAME_MODE_TIMELINE: &str = "game_mode.csv";

fn write_game_mode_timeline(dir: &Path, gm: &GameModeTrack) {
    if gm.edges().is_empty() {
        return;
    }
    let mut text = String::from("t_ms,state\n");
    for (at, state) in gm.edges() {
        text.push_str(&format!("{},{}\n", at.as_millis(), state.key()));
    }
    let _ = std::fs::write(dir.join(GAME_MODE_TIMELINE), text);
}

/// Copies the part of the prefix's server log written during the session.
fn copy_server_log(from: &Path, offset: u64, to: &Path) {
    let Ok(mut f) = std::fs::File::open(from) else {
        return;
    };
    if f.seek(SeekFrom::Start(offset)).is_err() {
        return;
    }
    let mut buf = Vec::new();
    if f.take(8 * 1024 * 1024).read_to_end(&mut buf).is_ok() {
        let _ = std::fs::write(to, buf);
    }
}

/// The end of a session: drain, gamepolicyd's log (joined, bounded), `outcome.json` with what the
/// session measured, journal `Exited`, events.
#[allow(clippy::too_many_arguments)]
async fn finish(
    inner: &Arc<Inner>,
    ctl: &Arc<SessionCtl>,
    outcome: Outcome,
    elapsed: Millis,
    focus: FocusState,
    mut gm: GameModeTrack,
    measured: Measured,
    gamepolicyd: Option<(i32, tokio::task::JoinHandle<Option<String>>)>,
) {
    let host = ctl.host.clone();
    let dir = ctl.dir();
    // Drain (§7.5): only when no other session and no other live process of ours uses the prefix
    // (the Steam prefix's client keeps it up).
    let others = lock(&inner.sessions)
        .values()
        .any(|s| s.id != ctl.id && s.host.id == host.id);
    host.reap(&*inner.os);
    let id = ctl.id.clone();
    let other_procs = !host
        .live_pids(&|p| p.class != ProcClass::Tool && p.session.as_ref() != Some(&id))
        .is_empty();
    let mut leaks = 0u32;
    // The shared Steam prefix (§7.5 "Drain (Steam prefix)", WP-3.2): only the game-class
    // processes the session left are ended, whoever runs the client; its server stays.
    let steam = host.is_steam_prefix();
    // A game prefix another wintomac process still runs a session in (`run --exe`'s shared
    // `s-exe-<rt8>` with `max_gui_sessions = 2`) is not this session's to drain: `wineserver -k`
    // would end that session too. Its own end drains the prefix.
    if steam || (!others && !other_procs && !inner.foreign_sessions_in(&host.id).await) {
        let drained = if steam {
            inner
                .drain_steam_prefix(&host, Duration::from_secs(2))
                .await
        } else {
            inner.drain_host(&host).await
        };
        match drained {
            Ok(r) => {
                leaks = u32::try_from(r.leaked.len()).unwrap_or(u32::MAX);
                if !r.leaked.is_empty() {
                    ctl.events.emit(CoreEvent::Notice(Notice {
                        level: NoticeLevel::Warning,
                        code: NoticeCode::LeakedProcess,
                        message: format!(
                            "{} Wine process(es) were left behind by {} and were ended",
                            r.leaked.len(),
                            ctl.snapshot().title
                        ),
                    }));
                }
            }
            Err(e) => tracing::warn!(session = %ctl.id, error = %e, "drain failed"),
        }
    }
    copy_server_log(
        &inner.server_log(&host),
        ctl.server_log_from,
        &dir.join("wineserver.log"),
    );
    if let Some((pid, h)) = gamepolicyd
        && let Ok(Ok(Some(log))) = tokio::time::timeout(telemetry::GAMEPOLICYD_LOG_JOIN, h).await
    {
        if let Some(state) = telemetry::game_mode_from_log(&log, pid) {
            gm.raise_best(state);
        }
        let mut bytes = log.into_bytes();
        bytes.truncate(1024 * 1024);
        let _ = std::fs::write(dir.join(GAMEPOLICYD_LOG), bytes);
    }
    write_game_mode_timeline(&dir, &gm);
    if ctl.steam_title && measured.overlay.is_some_and(|o| o > OverlayState::Absent) {
        // The DLL rewrites it at each attach: the copy follows the last one.
        copy_overlay_log(ctl);
    }
    let rec = ctl.snapshot();
    let spawn_ms = rec
        .spawned_at_us
        .map(|s| Millis(s.saturating_sub(rec.started_at_us) / 1000))
        .unwrap_or(Millis::ZERO);
    let record = OutcomeRecord {
        schema: OutcomeRecord::SCHEMA,
        session: ctl.id.clone(),
        game: rec.game.clone(),
        prefix: rec.prefix.clone(),
        renderer: rec.renderer.clone(),
        plan_inputs_hash: rec.plan_inputs_hash,
        outcome: outcome.clone(),
        focus,
        game_mode: gm.best(),
        elapsed_ms: elapsed,
        spawn_ms,
        leaks,
        // The core's self-healing loop names the attempt in the session dir (contracts E8).
        attempt: crate::journal::read_attempt(&dir),
        metrics: measured.metrics(),
    };
    match serde_json::to_vec_pretty(&record) {
        Ok(json) => {
            if let Err(e) = crate::journal::write_durable(&dir.join("outcome.json"), &json) {
                tracing::warn!(session = %ctl.id, error = %e, "outcome.json not written");
            }
        }
        Err(e) => tracing::warn!(session = %ctl.id, error = %e, "outcome.json not serialised"),
    }
    // The dev Wine lock goes before the outcome is published: a CLI that exits as soon as it
    // reads the outcome leaves no lock behind. Until the journal says `Exited`, the session is
    // `finishing` (entered before it leaves `sessions`, so a stop always finds it in one of the
    // two): a stop in between finds nothing left to stop, not a live row nobody watches.
    let finishing = Finishing::enter(inner, &ctl.id);
    lock(&inner.sessions).remove(&ctl.id);
    inner.release_if_idle().await;
    // The outcome and the exited state are one journal write: `session_wait` returns on the
    // outcome, and a launch right after it reads the state (`concurrency`, the `d:` check), so an
    // outcome on a live row is a false "Stop X and start X?" (WP-3.2).
    let exited = SessionState::Exited {
        outcome: outcome.clone(),
    };
    ctl.update(inner, |r| {
        r.ended_at_us = Some(crate::os::now_micros());
        r.outcome = Some(record.clone());
        r.state = exited.clone();
    });
    drop(finishing);
    ctl.set_state(inner, exited);
    ctl.events.emit(CoreEvent::Session(SessionEvent::Exited {
        session: ctl.id.clone(),
        outcome,
    }));
    let _ = ctl.done.send(Some(record));
    let _ = inner.journal.prune();
}

/// A session in `Inner::finishing` while this lives: from its drop out of `Inner::sessions` to
/// its `Exited` journal write. Left on drop, so an end cut short (its task dropped) leaves no
/// stale entry behind.
struct Finishing<'a> {
    inner: &'a Inner,
    id: SessionId,
}

impl<'a> Finishing<'a> {
    fn enter(inner: &'a Inner, id: &SessionId) -> Finishing<'a> {
        lock(&inner.finishing).insert(id.clone());
        Finishing {
            inner,
            id: id.clone(),
        }
    }
}

impl Drop for Finishing<'_> {
    fn drop(&mut self) {
        lock(&self.inner.finishing).remove(&self.id);
    }
}

// ------------------------------------------------------------------------------------------------
// stop (PrefixProcesses::stop)

/// `PrefixProcesses::stop`: one rung on a target (the caller walks the ladder; `Supervisor::
/// stop_session` walks it for a session).
pub(crate) async fn stop(
    inner: &Arc<Inner>,
    prefix: &PrefixId,
    target: StopTarget,
    mode: StopMode,
) -> Result<(), CoreError> {
    match target {
        StopTarget::Session { session } => {
            let ctl = lock(&inner.sessions).get(&session).cloned();
            let ctl = match ctl {
                Some(c) => c,
                None => match foreign_session(inner, prefix, &session, mode).await? {
                    Some(c) => c,
                    None => return Ok(()),
                },
            };
            if &ctl.host.id != prefix {
                return Err(CoreError::not_found(format!(
                    "session {session} does not run in prefix {prefix}"
                )));
            }
            ctl.user_stop.store(true, Ordering::Release);
            ctl.set_state(inner, SessionState::Stopping);
            session_rung(inner, &ctl, mode).await
        }
        StopTarget::GameClass | StopTarget::All => {
            let host = inner.host(prefix)?;
            let all = target == StopTarget::All;
            let ctls: Vec<Arc<SessionCtl>> = lock(&inner.sessions)
                .values()
                .filter(|s| &s.host.id == prefix)
                .cloned()
                .collect();
            for c in &ctls {
                c.user_stop.store(true, Ordering::Release);
            }
            let select = move |p: &Tracked| all || p.class == ProcClass::Game;
            // The dev lock stays: the caller's next step may start Wine again (the Steam client's
            // restart, a template build's next tool). The stop counts as an op in flight, like a
            // drain, so the idle grace starts only once it has returned, not during its sweep. The
            // monitor gives the lock back once nothing of ours has run for the grace, and
            // `release_idle` at once (lock.rs).
            let _op = inner.lock.pin();
            inner
                .stop_rung(
                    &host,
                    &select,
                    mode,
                    all && mode == StopMode::Kill,
                    RungWaits::default(),
                )
                .await
        }
    }
}

/// A session this supervisor does not watch: another live process's (a stop request), or a dead
/// owner's (re-adopted first). `Ok(None)` when it already ended, or when it is ours and ending
/// (`Inner::finishing`: ended, its `Exited` not yet journaled); `NotFound` when unknown; `Busy`
/// when nobody watches it and it cannot be re-adopted now (the start-up re-adoption failed, for
/// example on a dev Wine lock another process holds): a stop would otherwise do nothing and a
/// waiter would wait for an outcome nobody writes (WP-1.10).
async fn foreign_session(
    inner: &Arc<Inner>,
    prefix: &PrefixId,
    session: &SessionId,
    mode: StopMode,
) -> Result<Option<Arc<SessionCtl>>, CoreError> {
    let rec = inner
        .journal
        .get(session)
        .map_err(|e| io_err("journal", inner.journal.dir(), e))?
        .ok_or_else(|| CoreError::not_found(format!("no session {session}")))?;
    if &rec.prefix != prefix {
        return Err(CoreError::not_found(format!(
            "session {session} does not run in prefix {prefix}"
        )));
    }
    // Ours and ending: its processes are gone, and its `Exited` row is on its way. (One that left
    // `finishing` after the row was read has written it: the re-read below answers that.)
    if !rec.is_live() || lock(&inner.finishing).contains(session) {
        return Ok(None);
    }
    if owner_alive(&*inner.os, &rec.owner) && rec.owner != inner.owner() {
        request_stop(rec.dir.as_path(), mode)
            .map_err(|e| io_err("stop request", rec.dir.as_path(), e))?;
        return Ok(None);
    }
    inner.readopt_once().await;
    if let Some(c) = lock(&inner.sessions).get(session).cloned() {
        return Ok(Some(c));
    }
    // Not re-adopted at start: once more now, and say why if it still fails.
    let why = readopt(inner).await.err().map(|e| e.message);
    if let Some(c) = lock(&inner.sessions).get(session).cloned() {
        return Ok(Some(c));
    }
    let live = inner
        .journal
        .get(session)
        .ok()
        .flatten()
        .is_some_and(|r| r.is_live());
    if !live {
        return Ok(None);
    }
    Err(CoreError::busy(format!(
        "session {session} runs with no process watching it (its host died) and cannot be \
         re-adopted now{}",
        why.map(|w| format!(": {w}")).unwrap_or_default()
    )))
}

/// Whether a journal owner still runs: its pid lives, is no zombie, and started when the journal
/// says (a reused pid is another process).
pub(crate) fn owner_alive(os: &dyn Os, o: &Owner) -> bool {
    match os.process(o.pid) {
        Ok(Some(p)) => !p.zombie && same_start(p.start_time, o.start_time),
        Ok(None) => false,
        Err(_) => os.alive(o.pid),
    }
}

// ------------------------------------------------------------------------------------------------
// re-adoption (§7.6 "wintomac crash mid-session")

/// What re-adoption did with one journal row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readopted {
    /// The leader lives: this supervisor watches it now.
    Adopted(SessionId),
    /// No live process to re-adopt: `Orphaned`, swept.
    Orphaned(SessionId),
}

/// Re-adopts or closes every live journal row whose owner died. One row that cannot be re-adopted
/// (a `busy` dev Wine lock, say) does not stop the others: every row is handled, and the first
/// such error is returned afterwards (each adoption and closure is logged here, so a caller that
/// gets the error loses no record of them). Runs one at a time per supervisor
/// (`Inner::readopt_gate`): the start-up step, a stop of an unwatched session and the first
/// launch may ask at once, and two runs would adopt the same row twice.
pub(crate) async fn readopt(inner: &Arc<Inner>) -> Result<Vec<Readopted>, CoreError> {
    let _one_at_a_time = inner.readopt_gate.lock().await;
    let me = inner.owner();
    let rows = inner
        .journal
        .list()
        .map_err(|e| io_err("journal", inner.journal.dir(), e))?;
    let mut out = Vec::new();
    let mut failed = None;
    for rec in rows.into_iter().filter(SessionRecord::is_live) {
        if rec.owner == me || lock(&inner.sessions).contains_key(&rec.id) {
            continue;
        }
        if owner_alive(&*inner.os, &rec.owner) {
            continue;
        }
        let leader_alive = rec.leader.is_some_and(|l| match inner.os.process(l.pid) {
            Ok(Some(p)) => !p.zombie && same_start(p.start_time, l.start_time),
            _ => false,
        });
        if leader_alive {
            let id = rec.id.clone();
            match adopt(inner, rec).await {
                Ok(id) => out.push(Readopted::Adopted(id)),
                Err(e) => {
                    tracing::warn!(session = %id, error = %e, "could not re-adopt a session");
                    failed.get_or_insert(e);
                }
            }
        } else {
            let id = orphan(inner, rec).await;
            tracing::info!(session = %id, "closed an orphaned session after a restart");
            out.push(Readopted::Orphaned(id));
        }
    }
    failed.map_or(Ok(out), Err)
}

/// Takes one live row over. Every fallible step (the lock, the attach, the journal write) comes
/// before the host state is touched, so a refusal leaves nothing behind and a later retry starts
/// clean (no second `Tracked` leader, no server adopted for a session nobody watches).
async fn adopt(inner: &Arc<Inner>, mut rec: SessionRecord) -> Result<SessionId, CoreError> {
    let leader = rec
        .leader
        .ok_or_else(|| CoreError::internal("a re-adopted session has a leader"))?;
    let pgid = rec.pgid.unwrap_or(leader.pid);
    let _op = inner.hold_claiming(claims_of(&rec, pgid)).await?;
    let (host, _) = inner.attach(&rec.installed_prefix, &rec.runtime)?;
    rec.owner = inner.owner();
    inner
        .journal
        .put(&rec)
        .map_err(|e| io_err("journal", inner.journal.dir(), e))?;
    let plan = plan_of(&rec);
    let applaunch = plan.as_ref().is_some_and(crate::steam::is_applaunch);
    let exe = if applaunch {
        String::new()
    } else {
        crate::procs::file_name(&rec.exe).to_owned()
    };
    // The server's display baseline (its starter's record, or now), read before the state lock.
    let displays = match rec.wineserver {
        Some(sv) => {
            let (i, id) = (inner.clone(), host.id.clone());
            tokio::task::spawn_blocking(move || i.display_record(&id, sv, i.displays.topology()))
                .await
                .ok()
        }
        None => None,
    }
    .unwrap_or_else(|| crate::displays::ServerDisplayRecord::unknown(&host.id));
    {
        let mut st = host.state();
        st.touched = true;
        if let LaunchModel::DirectShim { bundle } | LaunchModel::SpawnEmbedded { bundle } =
            &rec.launch_model
        {
            st.shims.push(bundle.as_path().to_path_buf());
        }
        st.procs.push(Tracked {
            pid: leader.pid,
            pgid,
            start_time: leader.start_time,
            class: ProcClass::Game,
            program: exe.clone(),
            session: Some(rec.id.clone()),
            child: None,
            exit: None,
            log: rec.log.as_path().to_path_buf(),
        });
        if let Some(sv) = rec.wineserver
            && st.server.is_none()
            && inner.os.alive(sv.pid)
        {
            st.server = Some(crate::supervisor::Server {
                pid: sv.pid,
                start_time: sv.start_time,
                child: None,
                linger: Linger::GAME,
                at_start: displays.at_start.clone(),
                seen: displays.seen.clone(),
            });
        }
    }
    let now = crate::os::now_micros();
    let age = Duration::from_micros(now.saturating_sub(rec.started_at_us));
    let started = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
    let (done, _) = tokio::sync::watch::channel(None);
    let id = rec.id.clone();
    let shim = match &rec.launch_model {
        LaunchModel::DirectShim { bundle } | LaunchModel::SpawnEmbedded { bundle } => {
            Some(bundle.as_path().to_path_buf())
        }
        _ => None,
    };
    let ctl = Arc::new(SessionCtl {
        id: id.clone(),
        host: host.clone(),
        // The core's bus (`Supervisor::set_events`): the UI that shows this session hears it stop,
        // end and change state like one it started.
        events: inner.events(),
        exe,
        gui: matches!(rec.kind, SessionKind::Game | SessionKind::Canary(_)),
        applaunch,
        without_client: plan
            .as_ref()
            .is_some_and(crate::steam::runs_without_the_client),
        steam_title: plan.as_ref().is_some_and(|p| p.steam.is_some()),
        deadlines: plan.map(|p| p.deadlines).unwrap_or_default(),
        record: Mutex::new(rec),
        user_stop: AtomicBool::new(false),
        done,
        pids: Mutex::new(vec![(leader.pid, pgid, leader.start_time)]),
        shim,
        started,
        readopted: true,
        server_log_from: std::fs::metadata(inner.server_log(&host))
            .map(|m| m.len())
            .unwrap_or(0),
    });
    lock(&inner.sessions).insert(id.clone(), ctl.clone());
    tracing::info!(session = %id, pid = leader.pid, "re-adopted a session after a restart");
    // A UI already connected learns of it here; the app's own start-up adoption comes before its
    // subscription, and its snapshot lists the session.
    let rec = ctl.snapshot();
    ctl.events.emit(CoreEvent::Session(SessionEvent::State {
        session: id.clone(),
        game: rec.game,
        state: rec.state,
    }));
    let w_inner = inner.clone();
    tokio::spawn(async move { watch(w_inner, ctl).await });
    Ok(id)
}

/// What a re-adopting (or orphan-closing) holder takes over: the session's process group, its
/// wineserver and the clients of that server (Wine's helpers run in their own groups); it does not
/// queue for a lock another live process holds (`Claims::no_wait`).
fn claims_of(rec: &SessionRecord, pgid: i32) -> crate::lock::Claims {
    let mut c = crate::lock::Claims {
        no_wait: true,
        ..crate::lock::Claims::default()
    };
    if pgid > 0 {
        c.pgids.insert(pgid);
    }
    if let Some(sv) = rec.wineserver {
        c.pids.insert(sv.pid);
    }
    c.server_dirs
        .extend(crate::procs::server_dir(rec.installed_prefix.pfx.as_path()));
    c
}

/// A journaled session's plan, from its `plan.json` when readable.
fn plan_of(rec: &SessionRecord) -> Option<LaunchPlan> {
    let bytes = std::fs::read(rec.dir.as_path().join("plan.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn orphan(inner: &Arc<Inner>, mut rec: SessionRecord) -> SessionId {
    let now = crate::os::now_micros();
    let record = rec.orphaned_outcome(now);
    if let Ok(json) = serde_json::to_vec_pretty(&record) {
        let _ = crate::journal::write_durable(&rec.outcome_path(), &json);
    }
    rec.state = SessionState::Exited {
        outcome: Outcome::Orphaned,
    };
    rec.ended_at_us = Some(now);
    rec.outcome = Some(record);
    rec.owner = inner.owner();
    let _ = inner.journal.put(&rec);
    // A UI that shows the row (another process's session it listed) sees it end.
    let events = inner.events();
    events.emit(CoreEvent::Session(SessionEvent::State {
        session: rec.id.clone(),
        game: rec.game.clone(),
        state: rec.state.clone(),
    }));
    events.emit(CoreEvent::Session(SessionEvent::Exited {
        session: rec.id.clone(),
        outcome: Outcome::Orphaned,
    }));
    // §7.6: sweep and `wineserver -k` if the prefix is unused, which also means by a session of
    // another live wintomac process (what `wineserver -k` ends is not only this row's).
    let in_use = lock(&inner.sessions)
        .values()
        .any(|s| s.host.id == rec.prefix)
        || inner.foreign_sessions_in(&rec.prefix).await;
    if in_use {
        return rec.id;
    }
    let Ok((host, _)) = inner.attach(&rec.installed_prefix, &rec.runtime) else {
        return rec.id;
    };
    // The shared Steam prefix (§7.5 "Drain (Steam prefix)", WP-3.2): only the game-class processes
    // the session left are ended. The client and its server stay, whoever started them: a launch
    // re-adopts right after its gate passed, and would otherwise end the client it gated on.
    if host.is_steam_prefix() {
        let _ = inner
            .drain_steam_prefix(&host, Duration::from_secs(2))
            .await;
        return rec.id;
    }
    if let Some(sv) = rec.wineserver
        && inner.os.alive(sv.pid)
        && let Ok(_op) = inner
            .hold_claiming(claims_of(
                &rec,
                rec.pgid.or(rec.leader.map(|l| l.pid)).unwrap_or(0),
            ))
            .await
    {
        host.state().touched = true;
        let _ = inner.kill_server(&host).await;
    }
    let _ = inner.sweep_host(&host, Duration::from_secs(2)).await;
    rec.id
}

// ------------------------------------------------------------------------------------------------
// the public session API

impl Supervisor {
    /// Waits for a session's outcome: a live one of this supervisor, or one the journal already
    /// ended. Another process's live session is polled through the journal.
    pub async fn wait(&self, id: &SessionId) -> Result<OutcomeRecord, CoreError> {
        let ctl = lock(&self.inner.sessions).get(id).cloned();
        if let Some(ctl) = ctl {
            let mut rx = ctl.done.subscribe();
            loop {
                if let Some(r) = rx.borrow().clone() {
                    return Ok(r);
                }
                if rx.changed().await.is_err() {
                    break;
                }
            }
        }
        loop {
            let rec = self
                .inner
                .journal
                .get(id)
                .map_err(|e| io_err("journal", self.inner.journal.dir(), e))?
                .ok_or_else(|| CoreError::not_found(format!("no session {id}")))?;
            if let Some(o) = rec.outcome {
                return Ok(o);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The sessions this supervisor watches now.
    pub fn sessions(&self) -> Vec<SessionRecord> {
        lock(&self.inner.sessions)
            .values()
            .map(|c| c.snapshot())
            .collect()
    }

    /// The session whose leader (or handed-off process) is `pid`.
    pub fn session_of(&self, pid: i32) -> Option<SessionId> {
        lock(&self.inner.sessions)
            .values()
            .find(|c| c.pids().iter().any(|(p, _, _)| *p == pid))
            .map(|c| c.id.clone())
    }

    /// The full stop ladder on a session (§7.5): `from` and every rung below it until it is gone.
    pub async fn stop_session(&self, id: &SessionId, from: StopMode) -> Result<(), CoreError> {
        let ctl = lock(&self.inner.sessions)
            .get(id)
            .cloned()
            .ok_or_else(|| CoreError::not_found(format!("no live session {id}")))?;
        ctl.user_stop.store(true, Ordering::Release);
        ctl.set_state(&self.inner, SessionState::Stopping);
        ladder(&self.inner, &ctl, from).await;
        Ok(())
    }

    /// Re-adopts the journal's sessions whose owner died (§7.6); the CLI and the app call it at
    /// start (it also runs once before the first launch).
    pub async fn readopt(&self) -> Result<Vec<Readopted>, CoreError> {
        let _ = self.inner.readopted.set(());
        readopt(&self.inner).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::rank;

    /// §7.4 step 7, over the argv forms Wine leaves: only a game-class Windows process's window
    /// is a session's. The shared Steam prefix's client is tied to the same server as the game.
    #[test]
    fn a_first_window_is_a_game_class_processes() {
        for owner in [
            "C:\\Games\\launcher-child.exe --windowed",
            "S:\\SteamLibrary\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe -logFile",
            "/t/fake-wine C:\\t\\game.exe --fake window",
        ] {
            assert!(game_window_owner(owner), "{owner}");
        }
        for owner in [
            "C:\\Tools\\Launcher.exe\\steam.exe -silent",
            "C:\\Tools\\Launcher.exe\\bin\\cef\\cef.win64\\steamwebhelper.exe --in-process-gpu",
            "C:\\Tools\\Launcher.exe\\GameOverlayUI64.exe",
            "C:\\windows\\explorer.exe /desktop",
            "/Applications/Calculator.app/Contents/MacOS/Calculator",
        ] {
            assert!(!game_window_owner(owner), "{owner}");
        }
    }

    fn win(pid: i32, width: i32, height: i32, on_screen: bool) -> WindowInfo {
        WindowInfo {
            pid,
            layer: 0,
            x: 0,
            y: 0,
            width,
            height,
            on_screen,
        }
    }

    const DISPLAY: crate::os::Rect = crate::os::Rect {
        x: 0,
        y: 0,
        width: 1728,
        height: 1117,
    };

    /// Another app's full-screen window on [`DISPLAY`], `top` pt below its top edge.
    fn full_screen_app(top: i32) -> WindowInfo {
        WindowInfo {
            pid: 99,
            layer: 0,
            x: 0,
            y: top,
            width: 1728,
            height: 1117 - top,
            on_screen: true,
        }
    }

    /// CCR-3.6-4: an off-screen window counts only under another app's full-screen Space, and
    /// never as Wine's placeholder; a 1x1 never does.
    #[test]
    fn first_window_candidates() {
        let fs = full_screen_spaces(&[full_screen_app(0)], &[DISPLAY]);
        assert_eq!(fs, [(DISPLAY, 99)]);
        assert!(first_window_candidate(&win(1, 394, 328, false), &fs));
        assert!(first_window_candidate(&win(1, 394, 328, true), &fs));
        assert!(first_window_candidate(&win(1, 394, 328, true), &[]));
        assert!(
            !first_window_candidate(&win(1, 394, 328, false), &[]),
            "a hidden window with the desktop shown is no first window"
        );
        assert!(!first_window_candidate(&win(1, 500, 500, false), &fs));
        assert!(
            first_window_candidate(&win(1, 500, 500, true), &[]),
            "a game's own 500x500 window on screen"
        );
        assert!(!first_window_candidate(&win(1, 1, 1, true), &fs));
        assert!(!first_window_candidate(&win(1, 640, 1, false), &fs));
        // The app filling the display is not one of the session's own windows' reasons.
        assert!(!first_window_candidate(&win(99, 394, 328, false), &fs));
        // A window off that display is not under it.
        let mut away = win(1, 394, 328, false);
        away.x = 3000;
        assert!(!first_window_candidate(&away, &fs));
    }

    /// What fills a display: full width, down to the bottom, from the top or from below the camera
    /// housing; not a window that leaves room at the bottom (the Dock) or at a side, not one
    /// above the normal level, not one off screen.
    #[test]
    fn full_screen_spaces_are_displays_another_window_fills() {
        assert_eq!(
            full_screen_spaces(&[full_screen_app(37)], &[DISPLAY]).len(),
            1
        );
        assert!(full_screen_spaces(&[full_screen_app(80)], &[DISPLAY]).is_empty());
        let mut docked = full_screen_app(37);
        docked.height -= 70;
        assert!(full_screen_spaces(&[docked], &[DISPLAY]).is_empty());
        let mut narrow = full_screen_app(0);
        narrow.width -= 1;
        assert!(full_screen_spaces(&[narrow], &[DISPLAY]).is_empty());
        let mut shield = full_screen_app(0);
        shield.layer = 25;
        assert!(full_screen_spaces(&[shield], &[DISPLAY]).is_empty());
        let mut hidden = full_screen_app(0);
        hidden.on_screen = false;
        assert!(full_screen_spaces(&[hidden], &[DISPLAY]).is_empty());
    }

    /// The windows of [`session_window`]'s test: what `all_windows` lists.
    struct Wins(Vec<WindowInfo>);

    impl Os for Wins {
        fn spawn(
            &self,
            req: &crate::os::SpawnRequest<'_>,
        ) -> std::io::Result<Box<dyn crate::os::ChildProcess>> {
            crate::os::SystemOs.spawn(req)
        }
        fn processes(&self) -> std::io::Result<Vec<crate::os::ProcInfo>> {
            Ok(Vec::new())
        }
        fn cwds(&self) -> std::io::Result<Vec<(i32, PathBuf)>> {
            Ok(Vec::new())
        }
        fn mappings(&self) -> std::io::Result<Vec<(i32, PathBuf)>> {
            Ok(Vec::new())
        }
        fn signal(&self, _: i32, _: crate::os::Sig) -> bool {
            false
        }
        fn signal_group(&self, _: i32, _: crate::os::Sig) -> bool {
            false
        }
        fn alive(&self, _: i32) -> bool {
            false
        }
        fn windows(&self) -> std::io::Result<Vec<WindowInfo>> {
            Ok(self.0.iter().filter(|w| w.on_screen).copied().collect())
        }
        fn all_windows(&self) -> std::io::Result<Vec<WindowInfo>> {
            Ok(self.0.clone())
        }
        fn screen_locked(&self) -> Option<bool> {
            Some(false)
        }
        fn frontmost_pid(&self) -> Option<i32> {
            Some(7)
        }
        fn app_identity(&self, _: i32) -> Option<crate::os::AppIdentity> {
            None
        }
        fn game_mode_status(&self) -> Option<GameModeStatus> {
            None
        }
        fn display_frames(&self) -> Vec<crate::os::Rect> {
            vec![DISPLAY]
        }
        fn server_lock_owner(&self, _: &Path) -> Option<i32> {
            None
        }
    }

    /// CCR-3.6-4 over `all_windows`: under another app's full-screen Space, a session's window on
    /// the hidden desktop Space is its first window, flagged off screen; one on screen is taken
    /// first; Wine's placeholder alone is none; with no full-screen Space shown, an off-screen
    /// window is a hidden one and is none.
    #[test]
    fn a_window_on_a_hidden_space_is_a_first_window() {
        let mut foreign = BTreeSet::new();
        let os = Wins(vec![
            full_screen_app(0),
            win(7, 500, 500, false),
            win(7, 394, 328, false),
        ]);
        assert_eq!(
            session_window(&os, &[7], false, None, &mut foreign),
            Some((7, true))
        );
        let os = Wins(vec![win(7, 500, 500, false), win(7, 394, 328, false)]);
        assert_eq!(
            session_window(&os, &[7], false, None, &mut foreign),
            None,
            "a hidden window with the desktop shown"
        );
        let os = Wins(vec![full_screen_app(0), win(7, 500, 500, false)]);
        assert_eq!(session_window(&os, &[7], false, None, &mut foreign), None);
        let os = Wins(vec![win(8, 394, 328, false), win(7, 640, 480, true)]);
        assert_eq!(
            session_window(&os, &[8, 7], false, None, &mut foreign),
            Some((7, false)),
            "an owner with a window on screen first"
        );
        // Another process's window is not the session's.
        let os = Wins(vec![win(9, 640, 480, true)]);
        assert_eq!(session_window(&os, &[7], false, None, &mut foreign), None);
    }

    /// T5's stages: a window covering a display is fullscreen; the frontmost app is the session's.
    #[test]
    fn stage_facts_read_fullscreen_and_frontmost() {
        let mut full = win(7, 1728, 1117, true);
        assert_eq!(stage_facts(&Wins(vec![full]), &[7]), (true, true));
        full.width = 1700;
        assert_eq!(stage_facts(&Wins(vec![full]), &[7]), (false, true));
        assert_eq!(
            stage_facts(&Wins(vec![win(7, 1728, 1117, true)]), &[8]),
            (false, false)
        );
        // Off screen is not fullscreen.
        assert!(!stage_facts(&Wins(vec![win(7, 1728, 1117, false)]), &[7]).0);
    }

    /// The `NoWindow` deadline counts only a probe that started at or after it and answered.
    #[test]
    fn no_window_needs_an_answer_from_past_the_deadline() {
        let t0 = Instant::now();
        let deadline = t0 + Duration::from_secs(60);
        let mut w = WindowWatch::new(false);
        assert!(!w.no_window_by(deadline), "no probe answered yet");
        // A probe that started before the deadline and answered after it says nothing.
        w.answered = Some(t0 + Duration::from_secs(10));
        assert!(!w.no_window_by(deadline));
        w.answered = Some(deadline);
        assert!(w.no_window_by(deadline));
        w.seen = true;
        assert!(!w.no_window_by(deadline), "a window was seen");
    }

    /// `hud.csv` stops at its cap with one marker naming the last frame written.
    #[test]
    fn hud_csv_stops_at_its_cap_with_a_marker() {
        let d = tempfile::tempdir().unwrap();
        let row = |frame| hud::HudRow {
            frame,
            interval_ms: 16.67,
            gpu_ms: 0.0,
            gfx_mem_mb: 1.0,
            proc_mem_mb: 2.0,
        };
        let one = row(1).csv().len() as u64 + 1;
        let cap = hud::CSV_HEADER.len() as u64 + 1 + 3 * one;
        let mut csv = HudCsv::new(cap);
        csv.write(d.path(), &[row(1), row(2)]);
        csv.write(d.path(), &[row(3), row(4), row(5)]);
        csv.write(d.path(), &[row(6)]);
        let text = std::fs::read_to_string(d.path().join("hud.csv")).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], hud::CSV_HEADER);
        assert_eq!(lines.len(), 5, "{text}");
        assert_eq!(lines[4], hud::cap_marker(cap, 3));
        assert_eq!(hud::csv_rows(&text).count(), 3);
        // A re-adopted session whose file was capped writes nothing more: no second marker.
        let mut capped = HudCsv::new(cap);
        capped.write(d.path(), &[row(7)]);
        let after = std::fs::read_to_string(d.path().join("hud.csv")).unwrap();
        assert_eq!(after, text, "nothing after the marker");
        // One whose file was not capped appends to it, without a second header, and a marker it
        // writes names the file's last frame (not 0).
        let e = tempfile::tempdir().unwrap();
        let mut first = HudCsv::new(cap);
        first.write(e.path(), &[row(1), row(2)]);
        let mut again = HudCsv::new(cap);
        again.write(e.path(), &[row(3), row(4)]);
        let text = std::fs::read_to_string(e.path().join("hud.csv")).unwrap();
        assert_eq!(text.matches(hud::CSV_HEADER).count(), 1);
        assert_eq!(hud::csv_rows(&text).last().map(|r| r.0), Some(3));
        assert_eq!(text.lines().last(), Some(hud::cap_marker(cap, 3).as_str()));
        let mut unbounded = HudCsv::new(u64::MAX);
        let f = tempfile::tempdir().unwrap();
        HudCsv::new(u64::MAX).write(f.path(), &[row(1)]);
        unbounded.write(f.path(), &[row(2)]);
        let text = std::fs::read_to_string(f.path().join("hud.csv")).unwrap();
        assert_eq!(text.matches(hud::CSV_HEADER).count(), 1);
        assert_eq!(
            hud::csv_rows(&text).map(|r| r.0).collect::<Vec<_>>(),
            [1, 2]
        );
    }

    #[test]
    fn game_mode_probe_stays_quick_until_the_shim_is_seen() {
        let poll = Duration::from_secs(5);
        let s = Duration::from_secs(2);
        assert_eq!(
            next_probe_in(GameModeState::NotEligible, s, poll),
            IDENTIFY_POLL
        );
        assert_eq!(next_probe_in(GameModeState::Identified, s, poll), poll);
        // A session that never identifies drops back to the slow poll.
        assert_eq!(
            next_probe_in(GameModeState::NotEligible, IDENTIFY_FOR, poll),
            poll
        );
    }

    #[test]
    fn game_mode_on_is_only_gamepolicyds_on_for_the_frontmost_game() {
        use GameModeStatus as S;
        // Not identified: nothing else matters.
        for st in [None, Some(S::Off), Some(S::On), Some(S::Paused)] {
            for front in [false, true] {
                assert_eq!(
                    game_mode_state(false, st, front),
                    GameModeState::NotEligible
                );
            }
        }
        assert_eq!(game_mode_state(true, Some(S::On), true), GameModeState::On);
        // gamepolicyd's "on" while another app is in front is not this game's.
        assert_eq!(
            game_mode_state(true, Some(S::On), false),
            GameModeState::Identified
        );
        // Paused stays paused, frontmost or not (run 1, row 6).
        assert_eq!(
            game_mode_state(true, Some(S::Paused), true),
            GameModeState::Paused
        );
        assert_eq!(
            game_mode_state(true, Some(S::Paused), false),
            GameModeState::Paused
        );
        assert_eq!(
            game_mode_state(true, Some(S::Off), true),
            GameModeState::Identified
        );
        assert_eq!(game_mode_state(true, None, true), GameModeState::Identified);
    }

    #[test]
    fn the_rule_over_gamepolicyds_logged_statuses() {
        // Row 6 of run 1 replayed: identified, frontmost throughout, gamepolicyd said
        // paused then off. The best state reached is `paused`, never `on`.
        let log = "2026-11-02 20:54:55.072 Df gamepolicyd[762:4d059c] [com.apple.gamepolicyd:Common] Game mode status is now paused.\n\
                   2026-11-02 20:54:55.906 Df gamepolicyd[762:4ced51] [com.apple.gamepolicyd:Common] Game mode status is now off.";
        let best = GameModeStatus::from_log(log)
            .into_iter()
            .map(|s| game_mode_state(true, Some(s), true))
            .max_by_key(|g| rank(*g));
        assert_eq!(best, Some(GameModeState::Paused));
        // Row 2 (R1 A-lite): gamepolicyd said on with the game in front.
        let log = "2026-11-02 20:47:57.346 Df gamepolicyd[762:4b6ddb] [com.apple.gamepolicyd:Common] Game mode status is now on.";
        let best = GameModeStatus::from_log(log)
            .into_iter()
            .map(|s| game_mode_state(true, Some(s), true))
            .max_by_key(|g| rank(*g));
        assert_eq!(best, Some(GameModeState::On));
    }
}
