//! The one event bus (ARCHITECTURE §16.3): `CoreEvent` and the `EventSink` seam.
//!
//! Serde shape: internally tagged with `type` at the top and `kind` inside, camelCase variants and
//! fields, so TypeScript gets a discriminated union (`ev.type === "job" && ev.kind === "progress"`).
//! The UI rebuilds its state by reducing these events onto the snapshot it got on subscribe.
//!
//! The event types are IPC outputs only, so they are `Serialize`-only (ARCHITECTURE §3.3): nothing
//! persists an event or reads one back. The records they carry (`JobState`, `SessionState`,
//! `Outcome`, `CoreError`, `ValidationReport`) also derive `Deserialize`, because the journal and
//! `outcome.json` are read back; that side is never an IPC input.

use crate::{
    ArtifactId, ArtifactRef, CoreError, Count, GameId, GameModeState, JobId, JobKindTag, Millis,
    Outcome, ProgressUnit, RendererId, SessionId, SessionState, SteamClientState, ValidationReport,
};
use serde::Serialize;

/// Everything the core reports to a UI or the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CoreEvent {
    Job(JobEvent),
    Session(SessionEvent),
    Library(LibraryEvent),
    Steam(SteamEvent),
    Artifact(ArtifactEvent),
    Notice(Notice),
}

/// Job lifecycle and progress (coalesced to ≤ 10 Hz per job).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum JobEvent {
    Started {
        job: JobId,
        job_kind: JobKindTag,
        /// The job as the core names it, ids and paths included (`Installing runtime/…`): the
        /// CLI's progress lines and the logs.
        label: String,
        /// The job in plain words, for the app's job rows and notifications: the game's title,
        /// an artifact's catalog name, never an id or a path (contract-changes "M4.5: polish"
        /// item 1).
        title: String,
        /// The game the job works on (`JobKind::game`); absent for a job with no game
        /// (contract-changes WP-3.5 CCR-3.5-2).
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "specta", specta(optional))]
        game: Option<GameId>,
    },
    Progress {
        job: JobId,
        done: Count,
        total: Option<Count>,
        /// What `done`/`total` count, so a UI that subscribed after the job started can show
        /// "120 MB of 490 MB" rather than a bare percent (contract-changes WP-1.9 CCR-1.9-4).
        unit: ProgressUnit,
        phase: String,
    },
    Step {
        job: JobId,
        step: u16,
        of: u16,
        /// The step's key (`template`, `canaries`, an artifact id): the CLI shows it, and the app
        /// keys its logic on it.
        label: String,
        /// The step in plain words (an artifact's catalog name, "Checking graphics"), or empty
        /// when the core has none for it; the app never shows `label` (contract-changes "M4.5:
        /// polish" item 1).
        title: String,
    },
    Finished {
        job: JobId,
        elapsed: Millis,
    },
    Failed {
        job: JobId,
        error: CoreError,
        retryable: bool,
    },
    Cancelled {
        job: JobId,
    },
    Interrupted {
        job: JobId,
        error: Option<CoreError>,
        /// Paused for a running game ("Pause downloads while playing", decision 17): it continues
        /// by itself when the last game ends. Sent only while true; a pause by hand, a full disk
        /// or a release leaves it out (contract-changes "M4: follow-up downloads-during-play").
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        #[cfg_attr(feature = "specta", specta(optional))]
        held: bool,
    },
}

/// Session lifecycle and live facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum SessionEvent {
    State {
        session: SessionId,
        game: Option<GameId>,
        state: SessionState,
    },
    /// Emitted on every Game Mode edge (`on` ↔ `paused` ↔ `identified`), so the chip follows the
    /// current state (contracts A2, meaning 1). `SessionState::Running.game_mode` is the current
    /// state too (meaning 2); `OutcomeRecord.game_mode` is the highest state reached (meaning 3).
    GameMode {
        session: SessionId,
        game_mode: GameModeState,
    },
    /// The self-healing loop moved to the next renderer (§10.5).
    FallbackAdvanced {
        session: SessionId,
        from: RendererId,
        to: RendererId,
        reason: String,
        /// The 0-based attempt that starts with `to` (contracts A2); absent outside the loop.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "specta", specta(optional))]
        attempt: Option<u8>,
    },
    /// Frame times in thousandths of a millisecond (8.33 ms = 8330): no floats over IPC.
    Frame {
        session: SessionId,
        p50_milli: u32,
        p99_milli: u32,
        /// Frames counted so far in the session's HUD log (contracts A2).
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "specta", specta(optional))]
        frames: Option<u32>,
        /// Whether these frames are in the steady state (from Game Mode on + 1 s).
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "specta", specta(optional))]
        steady: Option<bool>,
    },
    Exited {
        session: SessionId,
        outcome: Outcome,
    },
    /// A Play would exceed `max_gui_sessions` (§7.5 "Concurrency"): "Stop X and start Y?". The
    /// Play itself fails `conflict` with the same facts; the UI answers with `session_stop` for
    /// `running`, then `game_play` again. `wanted` is `None` for a `run --exe` program.
    ConcurrencyPrompt {
        running: Vec<SessionId>,
        running_titles: Vec<String>,
        wanted: Option<GameId>,
        wanted_title: String,
        limit: u8,
    },
}

/// Library changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum LibraryEvent {
    Changed { ids: Vec<GameId> },
    ArtReady { id: GameId },
}

/// Steam sign-in and client state. Never carries a token or an account name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum SteamEvent {
    /// The QR code as SVG, rendered in Rust (`qrcode` crate). The challenge URL never crosses
    /// IPC and is never logged.
    QrChallenge {
        svg: String,
        expires_in_s: u32,
        /// Who asks for the scan (M4 contracts D6); absent: the Steam sign-in.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "specta", specta(optional))]
        source: Option<QrSource>,
    },
    QrRotated,
    /// `persona` is the public display name.
    SignedIn {
        persona: String,
    },
    ClientState {
        state: SteamClientState,
    },
    /// The refresh token was revoked or expired: one re-scan.
    NeedsReauth,
    /// A sign-in the app started in the background ended without an account: declined on the
    /// phone, expired, or Steam refused it. `reason` is one sentence for the user. An account
    /// that is signed in stays signed in, which is why this is not `NeedsReauth`.
    SignInFailed {
        reason: String,
    },
    /// Signed out (§12.2 step 13): the account is gone from `steam_status` (contract-changes
    /// WP-3.5 CCR-3.5-5).
    SignedOut,
}

/// Who shows a QR challenge other than the Steam sign-in (`SteamEvent::QrChallenge.source`, M4
/// contracts D6): the same QR panel, so there is no second QR event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum QrSource {
    /// DepotDownloader's own QR sign-in (WP-4.6), for a download only it can make.
    DepotDownloader,
}

/// Artifact install, validation and integrity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum ArtifactEvent {
    Installed {
        artifact: ArtifactRef,
    },
    Validated {
        report: ValidationReport,
    },
    Removed {
        artifact: ArtifactId,
    },
    IntegrityProblem {
        artifact: ArtifactId,
        detail: String,
    },
}

/// A message for the user; `code` selects its copy in `app/src/lib/strings/en.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Notice {
    pub level: NoticeLevel,
    pub code: NoticeCode,
    /// Fallback text (English); the UI prefers the catalog copy for `code`.
    pub message: String,
}

/// How prominent a notice is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

/// Every notice the core can raise. Each has copy and a next action in the string catalog; new
/// codes are additive contract changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum NoticeCode {
    /// `SQLITE_FULL`: the core turned read-only (§5).
    CoreReadOnly,
    /// The last run of jmac panicked: "jmac quit unexpectedly" (§7.6).
    CrashedLastRun,
    /// The sweeper ended a leaked Wine process (§7.5).
    LeakedProcess,
    /// Sustained `Clearing datagram buffer` floods; the run was aborted (§7.5).
    WindowServerFlood,
    /// Activation was refused: "Click <Game> in the Dock" (§11.6).
    ActivationRefused,
    /// "First launch may stutter while shaders compile" (§11.5).
    ShaderWarmup,
    /// A Steam library folder's volume is not connected (§5).
    DriveNotConnected,
    /// "Saves are not synced with Steam Cloud" (§12.3).
    CloudNotSynced,
    /// `-applaunch` mode: Game Mode identity is lost (§12.2 step 10).
    ApplaunchNoGameMode,
    /// A newer wintomac release exists (§24).
    UpdateAvailable,
    /// The renderer chain is exhausted: "Needs attention" (§10.5).
    NeedsAttention,
    /// A title was installed while the Steam client ran and it could not be restarted: the
    /// client does not list the title until it does (§12.2 step 7).
    SteamClientRestart,
    /// "Installing the engine for this game": the route's runtime is installable but was not
    /// installed, and the launch installs it first (`PlanError::RuntimeNotInstalled`, contracts A8).
    InstallingRuntime,
    /// The main display changed while the Windows Steam client ran, and a Play restarts the
    /// client first so the game sees the current displays (§7.2 "Displays").
    SteamRestartForDisplays,
}

impl NoticeCode {
    pub const ALL: [NoticeCode; 14] = [
        NoticeCode::CoreReadOnly,
        NoticeCode::CrashedLastRun,
        NoticeCode::LeakedProcess,
        NoticeCode::WindowServerFlood,
        NoticeCode::ActivationRefused,
        NoticeCode::ShaderWarmup,
        NoticeCode::DriveNotConnected,
        NoticeCode::CloudNotSynced,
        NoticeCode::ApplaunchNoGameMode,
        NoticeCode::UpdateAvailable,
        NoticeCode::NeedsAttention,
        NoticeCode::SteamClientRestart,
        NoticeCode::InstallingRuntime,
        NoticeCode::SteamRestartForDisplays,
    ];
}

/// Where core events go. The CLI prints them, the app forwards them over a Tauri `Channel`.
pub trait EventSink: Send + Sync + 'static {
    fn emit(&self, event: CoreEvent);
}

impl<F> EventSink for F
where
    F: Fn(CoreEvent) + Send + Sync + 'static,
{
    fn emit(&self, event: CoreEvent) {
        self(event)
    }
}

/// Discards every event.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullSink;

impl EventSink for NullSink {
    fn emit(&self, _event: CoreEvent) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn closures_are_sinks() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let sink: Arc<dyn EventSink> = Arc::new(move |e: CoreEvent| s2.lock().unwrap().push(e));
        sink.emit(CoreEvent::Library(LibraryEvent::ArtReady {
            id: GameId::steam(588430),
        }));
        NullSink.emit(CoreEvent::Steam(SteamEvent::QrRotated));
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn notice_codes_listed() {
        for c in NoticeCode::ALL {
            let s = serde_json::to_string(&c).unwrap();
            assert!(s.starts_with('"') && s.ends_with('"'));
        }
    }
}
