//! Linux-only games (ARCHITECTURE §13): label (v1), steamac hand-off (v1), `KrunRunner` (M8).
//!
//! Owner: WP-4.6 (Team Steam). Declared empty by WP-0.3: `wtm_model::LinuxRunnerStatus` already
//! crosses IPC. New DTOs here are additive contract changes. M4 Wave 0 (contracts D2, D7) declares
//! `HandlerView` and `game_open_external`'s `HandOffView`, which WP-4.6 fills.

use serde::Serialize;

/// Which Mac app a title is handed to (`HandlerView.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum HandlerKind {
    /// Valve's native Steam client, for a Mac-native title.
    NativeSteam,
    /// steamac, for a Linux-only title.
    Steamac,
}

impl HandlerKind {
    /// The CLI value of `handler=` (`steam open`, E6).
    pub fn key(self) -> &'static str {
        match self {
            HandlerKind::NativeSteam => "native-steam",
            HandlerKind::Steamac => "steamac",
        }
    }
}

/// The hand-off of a Mac-native or Linux-only title (`GameSummary.handler`, M4 contracts D2;
/// WP-4.6 fills it): "Play in Steam", "Open in steamac", or what to install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct HandlerView {
    pub kind: HandlerKind,
    /// The handler app is installed on this Mac.
    pub available: bool,
}

/// What a hand-off did (`HandOffView.action`, M4 contracts D7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum HandOffAction {
    /// The handler runs the title ("Play in Steam", "Open in steamac").
    Run,
    /// The handler installs the title first.
    Install,
    /// The handler app itself is missing: its download page ("Install Steam for Mac").
    InstallHandler,
}

impl HandOffAction {
    /// The CLI value of `action=` (`steam open`, E6).
    pub fn key(self) -> &'static str {
        match self {
            HandOffAction::Run => "run",
            HandOffAction::Install => "install",
            HandOffAction::InstallHandler => "install-handler",
        }
    }
}

/// `game_open_external(id)` and `steam open <appid>` (M4 contracts D7, E6; WP-4.6): a Mac-native
/// or Linux-only title handed to the Mac app that plays it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct HandOffView {
    pub handler: HandlerKind,
    pub action: HandOffAction,
    /// The handler (or its download page) was opened.
    pub launched: bool,
}
