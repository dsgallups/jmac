//! Sessions and processes: states, outcomes, the spawn and tool contracts of `PrefixProcesses`
//! (ARCHITECTURE §4 `session.rs` and the cross-team types, §7).

use crate::{
    CancellationToken, Digest, DosPath, EnvSet, EventSink, GameId, Hive, LaunchModel, Millis,
    PrefixId, Program, RegCheck, RegOp, RendererId, SessionId, SignatureId, UnixPath,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

/// A session's lifecycle (IPC: `SessionEvent::State`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum SessionState {
    /// Speculative warm: the wineserver is up, nothing launched (§11.5).
    Warming,
    Starting,
    WaitingWindow,
    Running {
        /// The current Game Mode state, so a snapshot taken after a re-subscribe agrees with the
        /// chip built from `SessionEvent::GameMode` edges (contracts A2, meaning 2).
        game_mode: GameModeState,
    },
    Stopping,
    Exited {
        outcome: Outcome,
    },
}

impl SessionState {
    /// The CLI value of `state=` (`sessions`, `run`).
    pub fn key(&self) -> &'static str {
        match self {
            SessionState::Warming => "warming",
            SessionState::Starting => "starting",
            SessionState::WaitingWindow => "waiting_window",
            SessionState::Running { .. } => "running",
            SessionState::Stopping => "stopping",
            SessionState::Exited { .. } => "exited",
        }
    }
}

/// How a session ended (§7.6, §10.5). The classifier rules out DRM, launcher and disk-full causes
/// before anything may advance the renderer chain.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Outcome {
    CleanExit {
        code: i32,
    },
    /// `signature` is a `catalog/signatures.toml` id; a full disk is `Crash { disk-full }`, never
    /// a renderer failure.
    Crash {
        code: i32,
        signature: Option<SignatureId>,
    },
    /// No window by `first_window`.
    NoWindow,
    Hung,
    StoppedByUser,
    /// A launcher started the real game and exited (tracked by process class).
    LauncherHandoff,
    /// The game needs a third-party launcher (its `catalog/launchers.toml` id).
    NeedsLauncher {
        launcher: String,
    },
    /// DRM signatures (`SteamAPI_Init failed`, `[S_API FAIL]`): reroute to the Steam prefix;
    /// the renderer chain does not advance.
    SteamNotReady,
    /// Found in the journal after a crash of wintomac, with no live process to re-adopt.
    Orphaned,
}

impl Outcome {
    /// The CLI and `outcome.json` value of `outcome=` (snake_case, §16.5).
    pub fn key(&self) -> &'static str {
        match self {
            Outcome::CleanExit { .. } => "clean_exit",
            Outcome::Crash { .. } => "crash",
            Outcome::NoWindow => "no_window",
            Outcome::Hung => "hung",
            Outcome::StoppedByUser => "stopped_by_user",
            Outcome::LauncherHandoff => "launcher_handoff",
            Outcome::NeedsLauncher { .. } => "needs_launcher",
            Outcome::SteamNotReady => "steam_not_ready",
            Outcome::Orphaned => "orphaned",
        }
    }

    /// The inverse of [`Outcome::key`] plus the keys that carry its data (`exit_code=`,
    /// `signature=`, `launcher=`, §16.5), as `outcome.json` stores them. `None` when the key is
    /// unknown or the data a variant needs is missing.
    pub fn from_keys(
        key: &str,
        exit_code: Option<i32>,
        signature: Option<SignatureId>,
        launcher: Option<String>,
    ) -> Option<Outcome> {
        Some(match key {
            "clean_exit" => Outcome::CleanExit { code: exit_code? },
            "crash" => Outcome::Crash {
                code: exit_code?,
                signature,
            },
            "no_window" => Outcome::NoWindow,
            "hung" => Outcome::Hung,
            "stopped_by_user" => Outcome::StoppedByUser,
            "launcher_handoff" => Outcome::LauncherHandoff,
            "needs_launcher" => Outcome::NeedsLauncher {
                launcher: launcher?,
            },
            "steam_not_ready" => Outcome::SteamNotReady,
            "orphaned" => Outcome::Orphaned,
            _ => return None,
        })
    }

    /// `exit_code=` (the Windows exit code of `clean_exit` and `crash`).
    pub fn exit_code(&self) -> Option<i32> {
        match self {
            Outcome::CleanExit { code } | Outcome::Crash { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// Every `key()` value, for the CLI contract and tests.
    pub const KEYS: [&'static str; 9] = [
        "clean_exit",
        "crash",
        "no_window",
        "hung",
        "stopped_by_user",
        "launcher_handoff",
        "needs_launcher",
        "steam_not_ready",
        "orphaned",
    ];
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

/// Game Mode state for the UI chip and diagnostics (§11.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum GameModeState {
    NotEligible,
    /// gamepolicyd identified the process as a game.
    Identified,
    /// Identified, but not frontmost or not fullscreen.
    Paused,
    On,
}

impl GameModeState {
    /// The CLI value of `game_mode=`.
    pub fn key(self) -> &'static str {
        match self {
            GameModeState::NotEligible => "not_eligible",
            GameModeState::Identified => "identified",
            GameModeState::Paused => "paused",
            GameModeState::On => "on",
        }
    }

    /// The inverse of [`GameModeState::key`].
    pub fn from_key(key: &str) -> Option<GameModeState> {
        Some(match key {
            "not_eligible" => GameModeState::NotEligible,
            "identified" => GameModeState::Identified,
            "paused" => GameModeState::Paused,
            "on" => GameModeState::On,
            _ => return None,
        })
    }
}

/// Where the user's attention was during a run; recorded in every `outcome.json` (§19).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum FocusState {
    Frontmost,
    UserActiveElsewhere,
    ScreenLocked,
    /// A CLI or test process: no `NSApplication` to yield activation from.
    Cli,
}

impl FocusState {
    /// The value of `focus=` (§19: frontmost | user-active-elsewhere | locked | cli).
    pub fn key(self) -> &'static str {
        match self {
            FocusState::Frontmost => "frontmost",
            FocusState::UserActiveElsewhere => "user-active-elsewhere",
            FocusState::ScreenLocked => "locked",
            FocusState::Cli => "cli",
        }
    }

    /// The inverse of [`FocusState::key`].
    pub fn from_key(key: &str) -> Option<FocusState> {
        Some(match key {
            "frontmost" => FocusState::Frontmost,
            "user-active-elsewhere" => FocusState::UserActiveElsewhere,
            "locked" => FocusState::ScreenLocked,
            "cli" => FocusState::Cli,
            _ => return None,
        })
    }
}

/// A rung of the stop ladder (§7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum StopMode {
    /// `wine taskkill /im <exe>` (WM_CLOSE), 5 s.
    Graceful,
    /// SIGTERM to the game-class pids, 3 s.
    Terminate,
    /// `wineserver -k` (game prefixes only), `killpg(SIGKILL)`, then sweep.
    Kill,
}

/// What `PrefixProcesses::stop` stops.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum StopTarget {
    Session {
        session: SessionId,
    },
    /// Every game-class process in the prefix (the Steam prefix's client stays).
    GameClass,
    /// Everything in the prefix, the Steam client included.
    All,
}

/// The QoS class a process is spawned with (games: user-interactive, §7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Qos {
    UserInteractive,
    UserInitiated,
    Utility,
    Background,
}

/// The class of a spawned process; session end and drain are decided by class (§7.4 step 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProcClass {
    Game,
    Steam,
    Tool,
}

/// When a long-lived process counts as started.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ReadyProbe {
    None,
    /// An on-screen window owned by a process of this class.
    Window,
    /// A line in the process log containing this text.
    LogLine {
        contains: String,
    },
    /// A registry condition (Steam: `ActiveProcess\ActiveUser != 0`).
    Registry {
        check: RegCheck,
    },
}

impl ReadyProbe {
    /// Steam's readiness gate (§7.4 step 4): `HKCU\Software\Valve\Steam\ActiveProcess`
    /// `ActiveUser != 0`.
    pub fn steam_active_user() -> ReadyProbe {
        ReadyProbe::Registry {
            check: RegCheck {
                hive: Hive::User,
                key: "Software\\Valve\\Steam\\ActiveProcess".into(),
                value: "ActiveUser".into(),
                expect: crate::RegExpect::NonZero,
            },
        }
    }
}

/// A long-lived process to start in a prefix (`PrefixProcesses::spawn`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessSpec {
    pub prefix: PrefixId,
    pub program: Program,
    /// Merged onto the prefix's `PrefixEnv` by `PrefixEnv::compose` (which refuses changes to the
    /// prefix-locked keys).
    pub extra_env: EnvSet,
    pub launch_model: LaunchModel,
    pub class: ProcClass,
    pub qos: Qos,
    /// stdout and stderr, opened `O_APPEND` (a file, never a pipe).
    pub log: UnixPath,
    pub ready: ReadyProbe,
    pub ready_deadline: Millis,
}

/// A pid with its start time from `proc_pidinfo`, so pid reuse cannot fool re-adoption (§7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcRef {
    pub pid: i32,
    /// Microseconds since the epoch, as `proc_pidinfo` reports it.
    pub start_time: u64,
}

/// Whether a wineserver still runs under the macOS displays it started under (ARCHITECTURE §7.2
/// "Displays"): Wine's display state in a live server does not follow a change of the main
/// display, and only a new server repairs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplaysSinceStart {
    /// The server is right for the displays as they are now.
    Same,
    /// The displays changed in a way a live server does not follow: programs started on it now
    /// see a 1024x768 screen with no monitors or modes.
    Changed,
    /// It cannot be told (no window-server session, a host without display state). Treated as
    /// "leave it" by every decision.
    Unknown,
}

/// A prefix's live wineserver and its displays (`PrefixProcesses::server_displays`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerDisplays {
    pub server: ProcRef,
    pub since_start: DisplaysSinceStart,
    /// A program runs in the prefix: any process there other than the server, Wine's own system
    /// processes and the Steam client's. Read only when `since_start` is `Changed` (`false`
    /// otherwise); not knowing counts as `true`.
    pub in_use: bool,
    /// A process of the Windows Steam client (`steam.exe`, `steamwebhelper.exe`, …) runs in the
    /// prefix. Read and defaulted like `in_use`.
    pub steam_client: bool,
}

/// What `PrefixProcesses::server_displays` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerDisplayState {
    /// The host does not know the prefix, and a wineserver with a recorded start may serve it:
    /// attach the prefix and ask again.
    NotAttached,
    /// No wineserver serves the prefix (or none anybody recorded, for a prefix the host does not
    /// know), or the host keeps no display state (the default).
    NoServer,
    Serving(ServerDisplays),
}

/// What `spawn` and `LaunchModelDriver::start` return (journaled before the watch begins).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartedProcess {
    pub pid: i32,
    pub pgid: i32,
    pub start_time: u64,
    pub wineserver: ProcRef,
    pub log: UnixPath,
}

/// What `LaunchModelDriver::recover` did with the journal's sessions whose owner died (§7.6
/// "wintomac crash mid-session"): the core runs it once when it starts (WP-1.10).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveredSessions {
    /// The leader still runs (pid and start time match): this process watches it now.
    pub adopted: Vec<SessionId>,
    /// Nothing left to watch: closed as `Orphaned`, the prefix swept.
    pub orphaned: Vec<SessionId>,
}

impl RecoveredSessions {
    pub fn is_empty(&self) -> bool {
        self.adopted.is_empty() && self.orphaned.is_empty()
    }
}

/// Per-session I/O handed to whoever starts and watches a session.
#[derive(Clone)]
pub struct SessionIo {
    /// `sessions/<game>/<ts>/` (`plan.json`, `wine.log`, `outcome.json`, …).
    pub dir: UnixPath,
    pub events: Arc<dyn EventSink>,
    pub cancel: CancellationToken,
}

impl fmt::Debug for SessionIo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionIo")
            .field("dir", &self.dir)
            .field("cancelled", &self.cancel.is_cancelled())
            .finish_non_exhaustive()
    }
}

/// The result of a bounded tool run (`WineExec::run_tool`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolOutput {
    pub code: i32,
    /// The tool's output, in a file (never a pipe).
    pub log: UnixPath,
    pub elapsed: Millis,
    /// The deadline fired and the tool was killed (`code` is then meaningless).
    pub timed_out: bool,
}

/// A short-lived Wine tool run through a prefix's host.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "tool", content = "args", rename_all = "kebab-case")]
pub enum WineTool {
    Wineboot(crate::WinebootMode),
    Reg(RegCmd),
    /// Allowlisted verbs only, after a snapshot (§14).
    Winetricks(Vec<String>),
    /// `taskkill /im <exe>` (the graceful stop rung).
    Taskkill(String),
    /// `cmd /c …` (e.g. the shim pre-warm `cmd /c exit`).
    Cmd(Vec<String>),
    Exe {
        program: DosPath,
        args: Vec<String>,
    },
}

impl WineTool {
    /// The Windows-side command line the host runs through the runtime's `wine`
    /// (`["wineboot", "-u"]`). Winetricks is a shell script the host runs with the prefix's
    /// environment instead; its argv is `["winetricks", "-q", verbs…]`.
    pub fn argv(&self) -> Vec<String> {
        match self {
            WineTool::Wineboot(m) => vec!["wineboot".into(), m.arg().into()],
            WineTool::Reg(r) => r.argv(),
            WineTool::Winetricks(verbs) => {
                let mut v = vec!["winetricks".to_owned(), "-q".to_owned()];
                v.extend(verbs.iter().cloned());
                v
            }
            WineTool::Taskkill(exe) => vec!["taskkill".into(), "/im".into(), exe.clone()],
            WineTool::Cmd(args) => {
                let mut v = vec!["cmd".to_owned(), "/c".to_owned()];
                v.extend(args.iter().cloned());
                v
            }
            WineTool::Exe { program, args } => {
                let mut v = vec![program.as_str().to_owned()];
                v.extend(args.iter().cloned());
                v
            }
        }
    }

    /// A short label for logs and job steps (`wineboot -u`).
    pub fn label(&self) -> String {
        match self {
            WineTool::Exe { program, .. } => program.file_name().to_owned(),
            _ => {
                let argv = self.argv();
                argv.iter().take(2).cloned().collect::<Vec<_>>().join(" ")
            }
        }
    }
}

/// `reg.exe` operations (the online registry writer, §9.3).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RegCmd {
    /// `reg import <file>`. `file` is the Windows path `reg.exe` opens, so it must lie on a drive
    /// the prefix maps: a Scoped prefix has no `z:` (§9.4), so the host first copies the `.reg`
    /// file into the prefix (`C:\windows\temp\…`) and names that copy here. A host Unix path
    /// cannot be expressed.
    Import {
        file: DosPath,
    },
    Add {
        op: RegOp,
    },
    Delete {
        hive: Hive,
        key: String,
        value: Option<String>,
    },
    Query {
        hive: Hive,
        key: String,
        value: Option<String>,
    },
}

impl RegCmd {
    pub fn argv(&self) -> Vec<String> {
        let full = |hive: &Hive, key: &str| format!("{}\\{key}", hive.root());
        let mut v = vec!["reg".to_owned()];
        match self {
            RegCmd::Import { file } => {
                v.push("import".into());
                v.push(file.as_str().to_owned());
            }
            RegCmd::Add { op } => {
                v.push("add".into());
                v.push(full(&op.hive, &op.key));
                if op.value.is_empty() {
                    v.push("/ve".into());
                } else {
                    v.extend(["/v".into(), op.value.clone()]);
                }
                if let Some(data) = &op.data {
                    let (ty, text) = reg_type_and_text(data);
                    v.extend(["/t".into(), ty.into(), "/d".into(), text]);
                }
                v.push("/f".into());
            }
            RegCmd::Delete { hive, key, value } => {
                v.push("delete".into());
                v.push(full(hive, key));
                if let Some(name) = value {
                    v.extend(["/v".into(), name.clone()]);
                }
                v.push("/f".into());
            }
            RegCmd::Query { hive, key, value } => {
                v.push("query".into());
                v.push(full(hive, key));
                if let Some(name) = value {
                    v.extend(["/v".into(), name.clone()]);
                }
            }
        }
        v
    }
}

fn reg_type_and_text(d: &crate::RegData) -> (&'static str, String) {
    use crate::RegData;
    match d {
        RegData::Sz(s) => ("REG_SZ", s.clone()),
        RegData::ExpandSz(s) => ("REG_EXPAND_SZ", s.clone()),
        RegData::MultiSz(v) => ("REG_MULTI_SZ", v.join("\\0")),
        RegData::Dword(n) => ("REG_DWORD", n.to_string()),
        RegData::Qword(n) => ("REG_QWORD", n.to_string()),
        RegData::Binary(b) => (
            "REG_BINARY",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>(),
        ),
    }
}

/// Every deadline a launch uses (§7.4–7.6). A hang is a failure, never a wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deadlines {
    /// No window by then → `NoWindow` (60 s; recipes may raise it).
    pub first_window: Millis,
    /// An exit within this window with a non-zero code is renderer-class (20 s).
    pub early_exit: Millis,
    /// How long to wait for the last game-class process after the leader exits.
    pub exit_grace: Millis,
    /// Graceful stop rung (5 s).
    pub stop_graceful: Millis,
    /// SIGTERM rung (3 s).
    pub stop_term: Millis,
    /// Default deadline of a tool run.
    pub tool_default: Millis,
}

impl Default for Deadlines {
    fn default() -> Deadlines {
        Deadlines {
            first_window: Millis::from_secs(60),
            early_exit: Millis::from_secs(20),
            exit_grace: Millis::from_secs(10),
            stop_graceful: Millis::from_secs(5),
            stop_term: Millis::from_secs(3),
            tool_default: Millis::from_secs(120),
        }
    }
}

/// `sessions/<game>/<ts>/outcome.json`, written by the supervisor, read by `wtm-diag`, the CLI
/// and the learned store. Its keys **and values** are the `run` output keys (§16.5,
/// `interfaces/cli.md` "run"), in the same order: `outcome` is `Outcome::key()` (`clean_exit`),
/// its data is flat (`exit_code`, `signature`, `launcher`, present only when the outcome carries
/// them), `focus` and `game_mode` use the CLI spellings (`locked`, `user-active-elsewhere`,
/// `not_eligible`), and the durations are `elapsed_ms` / `spawn_ms`. Persisted, so it follows the
/// data-type convention (snake_case keys), never the camelCase IPC shape of `Outcome`.
///
/// **Schema 2** (M4 contracts A1) adds `attempt` and the [`OutcomeMetrics`] keys, flat, each
/// omitted while unset, in the `run` order after `spawn_ms`: `attempt`, `first_window_ms`,
/// `fullscreen_ms`, `frontmost_ms`, `game_mode_on_ms`, `activation_ms`, `hitch_ms`, `hud_frames`,
/// `steady_frames`, `steady_p50_milli`, `steady_p99_milli`, `audio_latency_ms`, `overlay`. A
/// reader takes schema 1 and 2 ([`OutcomeRecord::readable_schema`]) and refuses anything else.
/// An M3 binary (which reads any schema but has `deny_unknown_fields`) skips or refuses a schema-2
/// file that carries a new key; one without a new key still parses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "OutcomeWire", try_from = "OutcomeWire")]
pub struct OutcomeRecord {
    pub schema: u32,
    pub session: SessionId,
    pub game: Option<GameId>,
    pub prefix: PrefixId,
    /// The renderer of the plan's `chosen` entry.
    pub renderer: Option<RendererId>,
    /// `PlanProvenance.inputs_hash` of the plan that ran.
    pub plan_inputs_hash: Digest,
    /// `outcome=` plus `exit_code=` / `signature=` / `launcher=`.
    pub outcome: Outcome,
    /// `focus=`.
    pub focus: FocusState,
    /// `game_mode=`: the highest state the session reached (contracts A2, meaning 3), not the
    /// state at exit.
    pub game_mode: GameModeState,
    /// Start → outcome (`elapsed_ms=`).
    pub elapsed_ms: Millis,
    /// Play → process running (`spawn_ms=`).
    pub spawn_ms: Millis,
    /// The 0-based attempt under the self-healing loop (`attempt=`); `None` outside it. Each
    /// attempt is its own session, with its own session dir and `outcome.json` (contracts E8).
    pub attempt: Option<u8>,
    /// What the session measured (`first_window_ms=` … `overlay=`); empty until WP-4.2
    /// measures it.
    pub metrics: OutcomeMetrics,
    /// Leaked processes the sweep found (must be 0; `leaks=`).
    pub leaks: u32,
}

impl OutcomeRecord {
    /// The schema this build writes.
    pub const SCHEMA: u32 = 2;

    /// The schemas this build reads: 1 (M3) and 2 (M4).
    pub fn readable_schema(schema: u32) -> bool {
        (1..=Self::SCHEMA).contains(&schema)
    }
}

/// What a session measured (M4 contracts A1). Durations are measured from Play, except
/// `activation_ms` (first window → frontmost) and `hitch_ms`. Each value is optional: a session
/// that never reached a stage, or a build that does not measure it, leaves it `None`, and
/// `outcome.json` and `run` omit its key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct OutcomeMetrics {
    /// Play → the first window (`first_window_ms=`).
    pub first_window_ms: Option<Millis>,
    /// Play → fullscreen (`fullscreen_ms=`).
    pub fullscreen_ms: Option<Millis>,
    /// Play → frontmost (`frontmost_ms=`).
    pub frontmost_ms: Option<Millis>,
    /// Play → the first Game Mode `on` edge (`game_mode_on_ms=`).
    pub game_mode_on_ms: Option<Millis>,
    /// First window → frontmost (`activation_ms=`).
    pub activation_ms: Option<Millis>,
    /// The longest HUD frame interval within ±2 s of the Game Mode `on` edge (`hitch_ms=`).
    pub hitch_ms: Option<Millis>,
    /// Frames in the session's HUD log (`hud_frames=`; not `frames=`, which a test program's own
    /// output carries after the keys of `run --exe`).
    pub hud_frames: Option<u32>,
    /// The steady state, from Game Mode on + 1 s (`steady_frames=`, `steady_p50_milli=`,
    /// `steady_p99_milli=`: all three keys or none).
    pub steady: Option<SteadyFrames>,
    /// Audio output latency, on diagnostics sessions (`audio_latency_ms=`).
    pub audio_latency_ms: Option<Millis>,
    /// The Steam overlay (`overlay=`; U8 approved research 09's overlay diagnostics, WP-4.2):
    /// for a plan with `steam` set, the best of `absent`, `loaded` (`gameoverlayrenderer*.dll`
    /// mapped in the session) and `ui` (`gameoverlayui*.exe` runs), seen at the first window,
    /// every 10 s and at the leader's exit; unset for other sessions.
    pub overlay: Option<String>,
}

impl OutcomeMetrics {
    /// Nothing measured.
    pub fn is_empty(&self) -> bool {
        *self == OutcomeMetrics::default()
    }
}

/// Steady-state frame statistics (T4: from Game Mode on + 1 s, ≥ 600 frames), in the units of
/// `SessionEvent::Frame`: frame times in thousandths of a millisecond (8.33 ms = 8330).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SteadyFrames {
    pub frames: u32,
    pub p50_milli: u32,
    pub p99_milli: u32,
}

/// The on-disk shape of [`OutcomeRecord`]: the `run` keys, flat.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OutcomeWire {
    schema: u32,
    session: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    game: Option<GameId>,
    prefix: PrefixId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    renderer: Option<RendererId>,
    plan_inputs_hash: Digest,
    outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signature: Option<SignatureId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launcher: Option<String>,
    focus: String,
    game_mode: String,
    elapsed_ms: Millis,
    spawn_ms: Millis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attempt: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first_window_ms: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fullscreen_ms: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frontmost_ms: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    game_mode_on_ms: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    activation_ms: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hitch_ms: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hud_frames: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    steady_frames: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    steady_p50_milli: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    steady_p99_milli: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    audio_latency_ms: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    overlay: Option<String>,
    leaks: u32,
}

impl From<OutcomeRecord> for OutcomeWire {
    fn from(r: OutcomeRecord) -> OutcomeWire {
        let (signature, launcher) = match &r.outcome {
            Outcome::Crash { signature, .. } => (signature.clone(), None),
            Outcome::NeedsLauncher { launcher } => (None, Some(launcher.clone())),
            _ => (None, None),
        };
        let m = r.metrics;
        OutcomeWire {
            schema: r.schema,
            session: r.session,
            game: r.game,
            prefix: r.prefix,
            renderer: r.renderer,
            plan_inputs_hash: r.plan_inputs_hash,
            outcome: r.outcome.key().to_owned(),
            exit_code: r.outcome.exit_code(),
            signature,
            launcher,
            focus: r.focus.key().to_owned(),
            game_mode: r.game_mode.key().to_owned(),
            elapsed_ms: r.elapsed_ms,
            spawn_ms: r.spawn_ms,
            attempt: r.attempt,
            first_window_ms: m.first_window_ms,
            fullscreen_ms: m.fullscreen_ms,
            frontmost_ms: m.frontmost_ms,
            game_mode_on_ms: m.game_mode_on_ms,
            activation_ms: m.activation_ms,
            hitch_ms: m.hitch_ms,
            hud_frames: m.hud_frames,
            steady_frames: m.steady.map(|s| s.frames),
            steady_p50_milli: m.steady.map(|s| s.p50_milli),
            steady_p99_milli: m.steady.map(|s| s.p99_milli),
            audio_latency_ms: m.audio_latency_ms,
            overlay: m.overlay,
            leaks: r.leaks,
        }
    }
}

impl TryFrom<OutcomeWire> for OutcomeRecord {
    type Error = String;

    fn try_from(w: OutcomeWire) -> Result<OutcomeRecord, String> {
        if !OutcomeRecord::readable_schema(w.schema) {
            return Err(format!(
                "outcome schema {}: this build reads 1 to {}",
                w.schema,
                OutcomeRecord::SCHEMA
            ));
        }
        let outcome = Outcome::from_keys(&w.outcome, w.exit_code, w.signature, w.launcher)
            .ok_or_else(|| {
                format!(
                    "outcome {:?}: unknown, or missing its exit_code/launcher",
                    w.outcome
                )
            })?;
        let steady = match (w.steady_frames, w.steady_p50_milli, w.steady_p99_milli) {
            (None, None, None) => None,
            (Some(frames), Some(p50_milli), Some(p99_milli)) => Some(SteadyFrames {
                frames,
                p50_milli,
                p99_milli,
            }),
            _ => {
                return Err(
                    "steady_frames, steady_p50_milli and steady_p99_milli come together".into(),
                );
            }
        };
        Ok(OutcomeRecord {
            schema: w.schema,
            session: w.session,
            game: w.game,
            prefix: w.prefix,
            renderer: w.renderer,
            plan_inputs_hash: w.plan_inputs_hash,
            outcome,
            focus: FocusState::from_key(&w.focus)
                .ok_or_else(|| format!("unknown focus {:?}", w.focus))?,
            game_mode: GameModeState::from_key(&w.game_mode)
                .ok_or_else(|| format!("unknown game_mode {:?}", w.game_mode))?,
            elapsed_ms: w.elapsed_ms,
            spawn_ms: w.spawn_ms,
            attempt: w.attempt,
            metrics: OutcomeMetrics {
                first_window_ms: w.first_window_ms,
                fullscreen_ms: w.fullscreen_ms,
                frontmost_ms: w.frontmost_ms,
                game_mode_on_ms: w.game_mode_on_ms,
                activation_ms: w.activation_ms,
                hitch_ms: w.hitch_ms,
                hud_frames: w.hud_frames,
                steady,
                audio_latency_ms: w.audio_latency_ms,
                overlay: w.overlay,
            },
            leaks: w.leaks,
        })
    }
}

/// A log line streamed to the UI (`session_log_tail`, a 2,000-line ring per call).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LogLine {
    /// Monotonic per tail call, so the UI can detect gaps.
    pub seq: u32,
    pub stream: LogStream,
    pub text: String,
}

/// Which log a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum LogStream {
    Wine,
    Wineserver,
    Wintomac,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_keys_are_snake_case_and_listed() {
        let all = [
            Outcome::CleanExit { code: 0 },
            Outcome::Crash {
                code: 5,
                signature: None,
            },
            Outcome::NoWindow,
            Outcome::Hung,
            Outcome::StoppedByUser,
            Outcome::LauncherHandoff,
            Outcome::NeedsLauncher {
                launcher: "ea-app".into(),
            },
            Outcome::SteamNotReady,
            Outcome::Orphaned,
        ];
        let keys: Vec<_> = all.iter().map(Outcome::key).collect();
        assert_eq!(keys, Outcome::KEYS);
    }

    #[test]
    fn cli_keys_round_trip() {
        for s in [
            FocusState::Frontmost,
            FocusState::UserActiveElsewhere,
            FocusState::ScreenLocked,
            FocusState::Cli,
        ] {
            assert_eq!(FocusState::from_key(s.key()), Some(s));
        }
        for g in [
            GameModeState::NotEligible,
            GameModeState::Identified,
            GameModeState::Paused,
            GameModeState::On,
        ] {
            assert_eq!(GameModeState::from_key(g.key()), Some(g));
        }
        let crash = Outcome::Crash {
            code: 5,
            signature: Some(SignatureId::new("disk-full").unwrap()),
        };
        assert_eq!(
            Outcome::from_keys(
                "crash",
                Some(5),
                Some(SignatureId::new("disk-full").unwrap()),
                None
            ),
            Some(crash)
        );
        assert_eq!(Outcome::from_keys("clean_exit", None, None, None), None);
        assert_eq!(Outcome::from_keys("needs_launcher", None, None, None), None);
        assert_eq!(Outcome::from_keys("nope", None, None, None), None);
    }

    #[test]
    fn deadlines_default_to_the_architecture_values() {
        let d = Deadlines::default();
        assert_eq!(d.first_window, Millis(60_000));
        assert_eq!(d.early_exit, Millis(20_000));
        assert_eq!(d.stop_graceful, Millis(5_000));
        assert_eq!(d.stop_term, Millis(3_000));
    }

    #[test]
    fn tool_argv() {
        assert_eq!(
            WineTool::Wineboot(crate::WinebootMode::Update).argv(),
            ["wineboot", "-u"]
        );
        assert_eq!(
            WineTool::Cmd(vec!["exit".into()]).argv(),
            ["cmd", "/c", "exit"]
        );
        let add = RegCmd::Add {
            op: RegOp {
                hive: Hive::User,
                key: "Software\\Wine\\Mac Driver".into(),
                value: "RetinaMode".into(),
                data: Some(crate::RegData::Sz("y".into())),
            },
        };
        assert_eq!(
            add.argv(),
            [
                "reg",
                "add",
                "HKEY_CURRENT_USER\\Software\\Wine\\Mac Driver",
                "/v",
                "RetinaMode",
                "/t",
                "REG_SZ",
                "/d",
                "y",
                "/f"
            ]
        );
        assert_eq!(
            WineTool::Taskkill("Game.exe".into()).label(),
            "taskkill /im"
        );
    }
}
