//! Play, run and sessions (ARCHITECTURE §7, §11, §16.2 `/game/[id]`).
//!
//! Owner: WP-1.5 (Team Supervisor). Declared by WP-0.3; changing a DTO is a contract change.

use crate::api::{AttemptView, PlanTarget};
use serde::{Deserialize, Serialize};
use wtm_model::{
    FocusState, GameId, GameModeState, LogLine, Millis, Outcome, OutcomeMetrics, PrefixId,
    RendererId, SessionId, SessionState,
};

/// `game_play` options (IPC input).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PlayOptions {
    /// Start with this renderer instead of the chain head.
    #[serde(default)]
    pub renderer: Option<RendererId>,
    /// Diagnostics mode: verbose `WINEDEBUG`, HUD on (§7.7).
    #[serde(default)]
    pub diagnostics: bool,
    /// Extra launch arguments after the recipe's.
    #[serde(default)]
    pub args: Vec<String>,
}

/// `run <game-id> | --exe <path> [--prefix <id>] [--renderer <id>] [--diagnostics] [--timeout S]
/// [-- <args>]`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRequest {
    pub target: PlanTarget,
    pub prefix: Option<PrefixId>,
    pub renderer: Option<RendererId>,
    pub diagnostics: bool,
    /// Stop the session after this many seconds (the stop ladder, then `outcome=`).
    pub timeout_s: Option<u32>,
    pub args: Vec<String>,
}

/// How to stop a session (`session_stop`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum StopModeDto {
    /// The stop ladder from the top: WM_CLOSE, then SIGTERM, then kill (§7.5).
    Graceful,
    /// Straight to the last rung.
    Force,
}

impl StopModeDto {
    pub fn key(self) -> &'static str {
        match self {
            StopModeDto::Graceful => "graceful",
            StopModeDto::Force => "force",
        }
    }
}

/// One live (or just ended) session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SessionView {
    pub id: SessionId,
    pub game: Option<GameId>,
    pub title: String,
    pub state: SessionState,
    pub renderer: Option<RendererId>,
    pub prefix: Option<PrefixId>,
    /// The native-feel settings this session runs with, from its plan (M4 contracts D9; WP-4.2).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub native_feel: Option<NativeFeelView>,
}

/// The native-feel settings of a running session (`SessionView.native_feel`): the effective
/// values its plan applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct NativeFeelView {
    pub retina: bool,
    /// The Windows DPI (`runtime.dpi`, 96 = 100 %).
    pub log_pixels: u32,
    pub option_is_alt: bool,
    pub command_is_ctrl: bool,
    /// The frame cap, if any (`graphics.max_fps`).
    pub max_fps: Option<u32>,
    /// The Metal HUD is on.
    pub hud: bool,
}

/// A session's frame times for the chart (`session_frames`, M4 contracts D9; WP-4.2), downsampled
/// from its `hud.csv`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct FrameSeries {
    pub session: SessionId,
    /// Frames in the HUD log (before downsampling).
    pub frames: u32,
    /// The index of the first steady frame (Game Mode on + 1 s), if the session got there.
    pub steady_from: Option<u32>,
    /// At most `max_points`, in time order.
    pub points: Vec<FramePoint>,
}

/// One point of a [`FrameSeries`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct FramePoint {
    /// Since Play.
    pub t_ms: u32,
    /// The frame time, in thousandths of a millisecond.
    pub frame_milli: u32,
}

/// How a session ended, as `run` reports it (and `outcome.json` records it). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    pub session: SessionId,
    pub game: Option<GameId>,
    pub exe: Option<String>,
    pub renderer: Option<RendererId>,
    pub outcome: Outcome,
    pub focus: FocusState,
    pub game_mode: GameModeState,
    /// Start → outcome.
    pub elapsed: Millis,
    /// Play → process spawned.
    pub spawn: Millis,
    /// The program's own stdout lines (from `wine.log`), echoed after the keys (§16.5), for a
    /// `run --exe` session only (`exe` is set). Empty for a game: its output stays in the
    /// session's `wine.log`.
    pub program_output: Vec<String>,
    /// One sentence on why the session ended this way, for stderr (not a key): the Steam gate's
    /// reason for `steam_not_ready`.
    pub note: Option<String>,
    /// The last attempt's 0-based index under the self-healing loop (`attempt=`, M4 contracts A1,
    /// D9, E8; WP-4.2): `OutcomeRecord.attempt`.
    pub attempt: Option<u8>,
    /// The last attempt's measured values (`first_window_ms=` … `overlay=`, in A1's order after
    /// `spawn_ms=`): `OutcomeRecord.metrics`.
    pub metrics: OutcomeMetrics,
    /// Every attempt of the loop, in order (`attempts=`, `attempt[i].renderer=`,
    /// `attempt[i].outcome=`). Empty outside the loop.
    pub attempts: Vec<AttemptView>,
}

impl RunReport {
    /// `fallback=<from>-><to>` (E8): the first attempt's renderer and the last one's, when the
    /// loop advanced.
    pub fn fallback(&self) -> Option<(&RendererId, &RendererId)> {
        match (self.attempts.first(), self.attempts.last()) {
            (Some(a), Some(b)) if self.attempts.len() > 1 && a.renderer != b.renderer => {
                Some((&a.renderer, &b.renderer))
            }
            _ => None,
        }
    }
}

/// Receives log lines (`session_log_tail`; the app forwards them over a `Channel<LogLine>`).
pub trait LogSink: Send + Sync + 'static {
    fn line(&self, line: LogLine);
}

impl<F> LogSink for F
where
    F: Fn(LogLine) + Send + Sync + 'static,
{
    fn line(&self, line: LogLine) {
        self(line)
    }
}
