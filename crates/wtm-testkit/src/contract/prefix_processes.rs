//! `PrefixProcesses` contract (ARCHITECTURE §4, §7.2): attaching prefixes, handles, long-lived
//! processes with ready probes and deadlines, the registry writer (read back) and the stop ladder
//! (every rung, every target, and GameClass sparing the Steam client). It includes every
//! `WineExec` case, because a `PrefixProcesses` is used wherever a `WineExec` is.

use super::{WineExecHarness, assert_cancelled, assert_kind};
use crate::registry::parse_query_value;
use crate::script::Script;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_model::*;

pub use super::wine_exec::{
    a_hang_is_killed_at_the_deadline, each_run_gets_its_own_log, elapsed_is_measured,
    exit_codes_are_reported, output_lands_in_a_log_file, tools_get_the_prefix_environment,
};

/// What the `prefix_processes` cases need (on top of [`WineExecHarness`]).
pub trait PrefixProcessesHarness: WineExecHarness {
    fn processes(&self) -> Arc<dyn PrefixProcesses>;
    /// The harness prefix (the one `handle()` is for).
    fn prefix(&self) -> PrefixId;
    /// A prefix id the implementation does not know.
    fn unknown_prefix(&self) -> PrefixId;
    /// A fresh session (its own dir, an uncancelled token).
    fn session_io(&self) -> SessionIo;
    /// A fresh log file path for a spawned process.
    fn log_path(&self, name: &str) -> UnixPath;
    /// A program that prints `ready` (when given) and then runs until stopped.
    fn runs_until_stopped(&self, ready: Option<&str>) -> Program {
        let mut s = Script::new();
        if let Some(r) = ready {
            s = s.print(r);
        }
        s.hang().program()
    }
    /// A program that prints `KEY=<value>`, then `ready`, then runs until stopped.
    fn prints_env_then_runs(&self, key: &str, ready: &str) -> Program {
        Script::new().env(key).print(ready).hang().program()
    }
    /// A program that exits with `code` right away.
    fn exits_at_once(&self, code: i32) -> Program {
        Script::exits_with(code).program()
    }
    /// A program that runs until stopped and exits when `taskkill /im` (WM_CLOSE) asks it to,
    /// with the probe that says it is up (so the request cannot race its start). A harness over
    /// real Wine returns a windowed test app and `ReadyProbe::Window`.
    fn closes_on_request(&self) -> (Program, ReadyProbe) {
        (
            self.runs_until_stopped(Some("contract-closable")),
            ReadyProbe::LogLine {
                contains: "contract-closable".into(),
            },
        )
    }
    /// A prefix this implementation does not know yet, bound to a runtime it can run (a fresh one
    /// per call), for `attach`.
    fn fresh_prefix(&self) -> (InstalledPrefix, InstalledRuntime);
    /// Starts a game-class process in the harness prefix **inside a session**, by whatever means
    /// the implementation tracks sessions (the supervisor: `LaunchModelDriver::start`; the fake:
    /// `spawn` + `bind_session`). `None` only for an implementation that starts no sessions at all
    /// (it must then answer every `StopTarget::Session` with `NotFound`).
    fn start_in_session(
        &self,
        program: Program,
    ) -> impl Future<Output = Option<(SessionId, StartedProcess)>>;
    /// Whether a started process is still alive.
    fn is_alive(&self, p: &StartedProcess) -> bool;
    /// How many processes this implementation started in the harness prefix are still alive.
    fn live_processes(&self) -> usize;
    /// How long a stop may take to show (process teardown).
    fn stop_slack(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub const CASES: &[&str] = &[
    "exit_codes_are_reported",
    "a_hang_is_killed_at_the_deadline",
    "output_lands_in_a_log_file",
    "each_run_gets_its_own_log",
    "tools_get_the_prefix_environment",
    "elapsed_is_measured",
    "ensure_server_issues_a_handle_for_the_prefix",
    "ensure_server_is_idempotent",
    "unknown_prefix_is_not_found",
    "spawn_returns_a_live_process_with_its_log",
    "extra_env_reaches_the_process",
    "log_line_probe_waits_for_the_line",
    "ready_deadline_fails_and_leaves_nothing",
    "exit_before_ready_is_an_error",
    "cancelled_session_spawns_nothing",
    "prefix_keys_cannot_be_overridden",
    "reg_import_takes_registry_ops_only",
    "stop_kill_all_ends_every_process",
    "stop_terminate_ends_game_processes",
    "attach_makes_a_prefix_known",
    "attach_refuses_a_runtime_the_prefix_is_not_bound_to",
    "stop_game_class_leaves_the_steam_client",
    "stop_graceful_closes_game_processes",
    "stop_session_ends_only_that_session",
    "server_displays_has_nothing_to_tell_without_a_server",
];

fn spec<H: PrefixProcessesHarness>(
    h: &H,
    name: &str,
    program: Program,
    ready: ReadyProbe,
) -> ProcessSpec {
    ProcessSpec {
        prefix: h.prefix(),
        program,
        extra_env: EnvSet::new(),
        launch_model: LaunchModel::Plain,
        class: ProcClass::Game,
        qos: Qos::UserInteractive,
        log: h.log_path(name),
        ready,
        ready_deadline: Millis::from_secs(20),
    }
}

async fn eventually(what: &str, within: Duration, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < within,
            "{what} did not happen within {within:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn kill_all<H: PrefixProcessesHarness>(h: &H) {
    let _ = h
        .processes()
        .stop(&h.prefix(), StopTarget::All, StopMode::Kill)
        .await;
}

/// `ensure_server` returns a handle for exactly that prefix, with its `WINEPREFIX`.
pub async fn ensure_server_issues_a_handle_for_the_prefix<H: PrefixProcessesHarness>(h: &H) {
    let handle = h
        .processes()
        .ensure_server(&h.prefix(), Linger::GAME)
        .await
        .unwrap_or_else(|e| panic!("ensure_server: {e:?}"));
    assert_eq!(handle.id(), &h.prefix());
    assert_eq!(handle.env().prefix(), &h.prefix());
    assert_eq!(handle.env().get("WINEPREFIX"), Some(handle.pfx().as_str()));
    kill_all(h).await;
}

/// A second `ensure_server` reuses the server and returns an equal handle.
pub async fn ensure_server_is_idempotent<H: PrefixProcessesHarness>(h: &H) {
    let p = h.processes();
    let a = p.ensure_server(&h.prefix(), Linger::GAME).await;
    let b = p.ensure_server(&h.prefix(), Linger::GAME).await;
    match (a, b) {
        (Ok(a), Ok(b)) => assert_eq!(a, b),
        other => panic!("{other:?}"),
    }
    kill_all(h).await;
}

/// `server_displays` is a query: a prefix no server serves, and one the host does not know (and
/// nobody recorded a server for), have nothing to tell. It starts nothing and is never an error.
pub async fn server_displays_has_nothing_to_tell_without_a_server<H: PrefixProcessesHarness>(
    h: &H,
) {
    let p = h.processes();
    for prefix in [h.prefix(), h.unknown_prefix()] {
        assert_eq!(
            p.server_displays(&prefix).await.unwrap(),
            ServerDisplayState::NoServer,
            "{prefix}"
        );
    }
    assert_eq!(
        p.server(&h.prefix()).await.unwrap(),
        None,
        "nothing started"
    );
}

/// An unknown prefix is `NotFound`, for `ensure_server` and `spawn` alike.
pub async fn unknown_prefix_is_not_found<H: PrefixProcessesHarness>(h: &H) {
    let p = h.processes();
    assert_kind(
        p.ensure_server(&h.unknown_prefix(), Linger::GAME).await,
        ErrorKind::NotFound,
    );
    let mut s = spec(h, "unknown", h.runs_until_stopped(None), ReadyProbe::None);
    s.prefix = h.unknown_prefix();
    assert_kind(p.spawn(s, &h.session_io()).await, ErrorKind::NotFound);
}

/// `spawn` returns a live process whose log is the spec's log file.
pub async fn spawn_returns_a_live_process_with_its_log<H: PrefixProcessesHarness>(h: &H) {
    let s = spec(
        h,
        "live",
        h.runs_until_stopped(Some("contract-up")),
        ReadyProbe::LogLine {
            contains: "contract-up".into(),
        },
    );
    let log = s.log.clone();
    let started = h
        .processes()
        .spawn(s, &h.session_io())
        .await
        .unwrap_or_else(|e| panic!("spawn: {e:?}"));
    assert!(started.pid > 0);
    assert_eq!(started.log, log);
    assert!(h.is_alive(&started));
    assert!(std::fs::metadata(log.as_path()).is_ok_and(|m| m.is_file()));
    kill_all(h).await;
}

/// `extra_env` is merged onto the prefix env and reaches the process.
pub async fn extra_env_reaches_the_process<H: PrefixProcessesHarness>(h: &H) {
    let mut s = spec(
        h,
        "env",
        h.prints_env_then_runs("CONTRACT_EXTRA", "env-printed"),
        ReadyProbe::LogLine {
            contains: "env-printed".into(),
        },
    );
    s.extra_env
        .set("CONTRACT_EXTRA", "on", EnvSource::Diagnostics)
        .unwrap_or_else(|e| panic!("{e}"));
    let log = s.log.clone();
    h.processes()
        .spawn(s, &h.session_io())
        .await
        .unwrap_or_else(|e| panic!("spawn: {e:?}"));
    let text = std::fs::read_to_string(log.as_path()).unwrap_or_default();
    assert!(
        text.lines().any(|l| l.trim() == "CONTRACT_EXTRA=on"),
        "{text:?}"
    );
    kill_all(h).await;
}

/// A `LogLine` probe returns only once the line is in the log.
pub async fn log_line_probe_waits_for_the_line<H: PrefixProcessesHarness>(h: &H) {
    let program = Script::new()
        .sleep_ms(300)
        .print("contract-late-ready")
        .hang()
        .program();
    let s = spec(
        h,
        "late",
        program,
        ReadyProbe::LogLine {
            contains: "contract-late-ready".into(),
        },
    );
    let log = s.log.clone();
    let wall = Instant::now();
    h.processes()
        .spawn(s, &h.session_io())
        .await
        .unwrap_or_else(|e| panic!("spawn: {e:?}"));
    assert!(
        wall.elapsed() >= Duration::from_millis(250),
        "returned before the line was printed"
    );
    assert!(
        std::fs::read_to_string(log.as_path())
            .unwrap_or_default()
            .contains("contract-late-ready")
    );
    kill_all(h).await;
}

/// A process that is not ready by `ready_deadline` fails with `Timeout` and is not left running.
pub async fn ready_deadline_fails_and_leaves_nothing<H: PrefixProcessesHarness>(h: &H) {
    let before = h.live_processes();
    let mut s = spec(
        h,
        "never",
        h.runs_until_stopped(None),
        ReadyProbe::LogLine {
            contains: "never-printed".into(),
        },
    );
    s.ready_deadline = Millis(400);
    let wall = Instant::now();
    assert_kind(
        h.processes().spawn(s, &h.session_io()).await,
        ErrorKind::Timeout,
    );
    assert!(wall.elapsed() < Duration::from_millis(400) + h.stop_slack());
    eventually("the unready process to go", h.stop_slack(), || {
        h.live_processes() <= before
    })
    .await;
    kill_all(h).await;
}

/// A process that exits before its ready probe passes is an error, not a hang.
pub async fn exit_before_ready_is_an_error<H: PrefixProcessesHarness>(h: &H) {
    let mut s = spec(
        h,
        "early",
        h.exits_at_once(3),
        ReadyProbe::LogLine {
            contains: "never-printed".into(),
        },
    );
    s.ready_deadline = Millis::from_secs(20);
    let wall = Instant::now();
    let r = h.processes().spawn(s, &h.session_io()).await;
    assert!(r.is_err(), "{r:?}");
    assert!(
        wall.elapsed() < Duration::from_secs(10),
        "waited for the deadline"
    );
    kill_all(h).await;
}

/// A cancelled session starts nothing.
pub async fn cancelled_session_spawns_nothing<H: PrefixProcessesHarness>(h: &H) {
    let before = h.live_processes();
    let io = h.session_io();
    io.cancel.cancel();
    let s = spec(h, "cancelled", h.runs_until_stopped(None), ReadyProbe::None);
    assert_cancelled(h.processes().spawn(s, &io).await);
    assert!(h.live_processes() <= before);
}

/// `extra_env` cannot change `WINEPREFIX`, `WINESERVER` or `WINEMSYNC` (the msync invariant).
pub async fn prefix_keys_cannot_be_overridden<H: PrefixProcessesHarness>(h: &H) {
    for (key, value) in [
        ("WINEPREFIX", "/tmp/elsewhere"),
        ("WINESERVER", "/tmp/wineserver"),
        ("WINEMSYNC", "0"),
    ] {
        let mut s = spec(h, "locked", h.runs_until_stopped(None), ReadyProbe::None);
        s.extra_env
            .set(key, value, EnvSource::Plan)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_kind(
            h.processes().spawn(s, &h.session_io()).await,
            ErrorKind::InvalidInput,
        );
    }
    kill_all(h).await;
}

/// `reg_import` applies registry ops (read back with `reg query`) and refuses anything else.
pub async fn reg_import_takes_registry_ops_only<H: PrefixProcessesHarness>(h: &H) {
    let p = h.processes();
    let key = "Software\\Wine\\Contract";
    let op = PrefixOp::Registry(RegOp {
        hive: Hive::User,
        key: key.into(),
        value: "Marker".into(),
        data: Some(RegData::Sz("on".into())),
    });
    p.reg_import(&h.prefix(), &[op])
        .await
        .unwrap_or_else(|e| panic!("reg_import: {e:?}"));
    let handle = h.handle().await;
    let out = p
        .run_tool(
            &handle,
            WineTool::Reg(RegCmd::Query {
                hive: Hive::User,
                key: key.into(),
                value: Some("Marker".into()),
            }),
            Duration::from_secs(60),
        )
        .await
        .unwrap_or_else(|e| panic!("reg query: {e:?}"));
    let text = std::fs::read_to_string(out.log.as_path()).unwrap_or_default();
    assert_eq!(
        parse_query_value(&text, "Marker"),
        Some(RegData::Sz("on".into())),
        "the imported value is not in the registry: {text:?}"
    );
    assert_kind(
        p.reg_import(
            &h.prefix(),
            &[PrefixOp::Drive {
                letter: DriveLetter::Z,
                target: None,
            }],
        )
        .await,
        ErrorKind::InvalidInput,
    );
    kill_all(h).await;
}

/// `stop(All, Kill)` ends every process it started in the prefix.
pub async fn stop_kill_all_ends_every_process<H: PrefixProcessesHarness>(h: &H) {
    let p = h.processes();
    let mut started = Vec::new();
    for i in 0..2 {
        let s = spec(
            h,
            &format!("kill-{i}"),
            h.runs_until_stopped(None),
            ReadyProbe::None,
        );
        started.push(
            p.spawn(s, &h.session_io())
                .await
                .unwrap_or_else(|e| panic!("spawn: {e:?}")),
        );
    }
    // A process that died at start names itself and its log (that is how the fake-wine prefix
    // init race of contract-changes WP-1.2 item 11 was found, WP-1.10).
    let dead: Vec<String> = started
        .iter()
        .filter(|s| !h.is_alive(s))
        .map(|s| {
            let log = std::fs::read_to_string(s.log.as_path()).unwrap_or_default();
            format!("pid {} (log {}): {log:?}", s.pid, s.log.as_path().display())
        })
        .collect();
    assert!(
        dead.is_empty(),
        "started but not alive before the stop: {dead:?}"
    );
    p.stop(&h.prefix(), StopTarget::All, StopMode::Kill)
        .await
        .unwrap_or_else(|e| panic!("stop: {e:?}"));
    eventually("every process to end", h.stop_slack(), || {
        started.iter().all(|s| !h.is_alive(s))
    })
    .await;
    assert_eq!(h.live_processes(), 0);
}

/// `stop(GameClass, Terminate)` ends game-class processes.
pub async fn stop_terminate_ends_game_processes<H: PrefixProcessesHarness>(h: &H) {
    let p = h.processes();
    let s = spec(h, "term", h.runs_until_stopped(None), ReadyProbe::None);
    let started = p
        .spawn(s, &h.session_io())
        .await
        .unwrap_or_else(|e| panic!("spawn: {e:?}"));
    p.stop(&h.prefix(), StopTarget::GameClass, StopMode::Terminate)
        .await
        .unwrap_or_else(|e| panic!("stop: {e:?}"));
    eventually("the game process to end", h.stop_slack(), || {
        !h.is_alive(&started)
    })
    .await;
    kill_all(h).await;
}

/// `attach` makes an unknown prefix known (it was `NotFound` before) and returns its handle;
/// attaching again returns an equal handle; the other methods then work on it.
pub async fn attach_makes_a_prefix_known<H: PrefixProcessesHarness>(h: &H) {
    let p = h.processes();
    let (prefix, runtime) = h.fresh_prefix();
    let id = prefix.meta.id.clone();
    assert_kind(
        p.ensure_server(&id, Linger::GAME).await,
        ErrorKind::NotFound,
    );
    let a = p
        .attach(&prefix, &runtime)
        .await
        .unwrap_or_else(|e| panic!("attach: {e:?}"));
    assert_eq!(a.id(), &id);
    assert_eq!(a.env().get("WINEPREFIX"), Some(prefix.pfx.as_str()));
    let b = p
        .attach(&prefix, &runtime)
        .await
        .unwrap_or_else(|e| panic!("attach again: {e:?}"));
    assert_eq!(a, b);
    let c = p
        .ensure_server(&id, Linger::GAME)
        .await
        .unwrap_or_else(|e| panic!("ensure_server after attach: {e:?}"));
    assert_eq!(a, c);
    let out = p
        .run_tool(&c, h.exits_with(0), Duration::from_secs(30))
        .await
        .unwrap_or_else(|e| panic!("run_tool after attach: {e:?}"));
    assert_eq!(out.code, 0);
    let _ = p.stop(&id, StopTarget::All, StopMode::Kill).await;
}

/// A runtime the prefix is not bound to (another digest) is `InvalidInput`, and leaves the prefix
/// unknown.
pub async fn attach_refuses_a_runtime_the_prefix_is_not_bound_to<H: PrefixProcessesHarness>(h: &H) {
    let p = h.processes();
    let (prefix, runtime) = h.fresh_prefix();
    let mut other = runtime.clone();
    other.spec.artifact.sha256 = Digest([0x5a; 32]);
    assert_kind(p.attach(&prefix, &other).await, ErrorKind::InvalidInput);
    assert_kind(
        p.ensure_server(&prefix.meta.id, Linger::GAME).await,
        ErrorKind::NotFound,
    );
}

/// `stop(GameClass, …)` ends game-class processes and leaves the Steam client running (§7.2:
/// "the Steam prefix's client stays"), at the `Terminate` and `Kill` rungs alike; only
/// `StopTarget::All` ends it.
pub async fn stop_game_class_leaves_the_steam_client<H: PrefixProcessesHarness>(h: &H) {
    let p = h.processes();
    let mut steam = spec(h, "steam", h.runs_until_stopped(None), ReadyProbe::None);
    steam.class = ProcClass::Steam;
    let steam = p
        .spawn(steam, &h.session_io())
        .await
        .unwrap_or_else(|e| panic!("spawn steam: {e:?}"));
    for mode in [StopMode::Terminate, StopMode::Kill] {
        let game = p
            .spawn(
                spec(h, "game", h.runs_until_stopped(None), ReadyProbe::None),
                &h.session_io(),
            )
            .await
            .unwrap_or_else(|e| panic!("spawn game: {e:?}"));
        p.stop(&h.prefix(), StopTarget::GameClass, mode)
            .await
            .unwrap_or_else(|e| panic!("stop {mode:?}: {e:?}"));
        eventually("the game process to end", h.stop_slack(), || {
            !h.is_alive(&game)
        })
        .await;
        assert!(
            h.is_alive(&steam),
            "stop(GameClass, {mode:?}) ended the Steam client"
        );
    }
    p.stop(&h.prefix(), StopTarget::All, StopMode::Kill)
        .await
        .unwrap_or_else(|e| panic!("stop all: {e:?}"));
    eventually("the Steam client to end", h.stop_slack(), || {
        !h.is_alive(&steam)
    })
    .await;
}

/// `stop(GameClass, Graceful)` (`taskkill /im`, WM_CLOSE) closes a game that honours it within
/// the graceful rung.
pub async fn stop_graceful_closes_game_processes<H: PrefixProcessesHarness>(h: &H) {
    let p = h.processes();
    let (program, ready) = h.closes_on_request();
    let game = p
        .spawn(spec(h, "graceful", program, ready), &h.session_io())
        .await
        .unwrap_or_else(|e| panic!("spawn: {e:?}"));
    let wall = Instant::now();
    p.stop(&h.prefix(), StopTarget::GameClass, StopMode::Graceful)
        .await
        .unwrap_or_else(|e| panic!("stop graceful: {e:?}"));
    eventually("the game to close", h.stop_slack(), || !h.is_alive(&game)).await;
    assert!(
        wall.elapsed() < Duration::from_secs(5) + h.stop_slack(),
        "the graceful rung took {:?}",
        wall.elapsed()
    );
    kill_all(h).await;
}

/// `stop(Session { id }, …)` ends exactly that session's processes; a session the host does not
/// know is `NotFound`.
pub async fn stop_session_ends_only_that_session<H: PrefixProcessesHarness>(h: &H) {
    let p = h.processes();
    let unknown = SessionId::new("01JBX5ZQ8W3T9V6K2M4N7P0R1S").unwrap_or_else(|e| panic!("{e}"));
    assert_kind(
        p.stop(
            &h.prefix(),
            StopTarget::Session { session: unknown },
            StopMode::Kill,
        )
        .await,
        ErrorKind::NotFound,
    );
    let Some((session, inside)) = h.start_in_session(h.runs_until_stopped(None)).await else {
        return; // an implementation without sessions: NotFound for every session (above)
    };
    let outside = p
        .spawn(
            spec(h, "outside", h.runs_until_stopped(None), ReadyProbe::None),
            &h.session_io(),
        )
        .await
        .unwrap_or_else(|e| panic!("spawn: {e:?}"));
    p.stop(&h.prefix(), StopTarget::Session { session }, StopMode::Kill)
        .await
        .unwrap_or_else(|e| panic!("stop session: {e:?}"));
    eventually("the session's process to end", h.stop_slack(), || {
        !h.is_alive(&inside)
    })
    .await;
    assert!(h.is_alive(&outside), "stop(Session) ended another process");
    kill_all(h).await;
}
