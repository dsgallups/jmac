//! "Export as standalone .app" (ARCHITECTURE §15, §16.2 `/export/[id]`).
//!
//! Owner: WP-5.1 (Team Export); `export_prepare` is WP-5.5's. Declared by WP-0.3; changing a DTO
//! is a contract change.

use crate::api::PathRef;
use serde::{Deserialize, Serialize};
use wtm_model::{Bytes, ExportMode, GameId, Millis};

/// An export request (IPC input; `wtm_model::ExportRequest` once validated).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ExportRequestDto {
    /// `None` = the resolved default (DRM-free → standalone, Steamworks → linked).
    #[serde(default)]
    pub mode: Option<ExportMode>,
    #[serde(default = "yes")]
    pub include_game_files: bool,
    /// A folder the user picked; `None` = `~/Applications/jmac Games/`.
    #[serde(default)]
    pub dest: Option<String>,
    #[serde(default)]
    pub d3dmetal_this_mac: bool,
}

fn yes() -> bool {
    true
}

impl Default for ExportRequestDto {
    fn default() -> ExportRequestDto {
        ExportRequestDto {
            mode: None,
            include_game_files: true,
            dest: None,
            d3dmetal_this_mac: false,
        }
    }
}

/// The export sheet before "Export".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ExportPreview {
    pub mode: ExportMode,
    /// The user's choice overrides the resolved default.
    pub overridden: bool,
    pub bundle_name: String,
    pub size_estimate: Bytes,
    pub warnings: Vec<ExportWarning>,
}

/// A warning on the export sheet (§16.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum ExportWarning {
    /// D3DMetal is excluded from exports (hard rule 2).
    D3dMetalDropped,
    /// A linked export needs wintomac and its Steam client.
    SteamNeeded,
    /// "Use my imported D3DMetal on this Mac only".
    ThisMacOnly,
    /// Standalone export without the game files.
    NoGameFiles,
}

impl ExportWarning {
    pub fn key(self) -> &'static str {
        match self {
            ExportWarning::D3dMetalDropped => "d3dmetal_dropped",
            ExportWarning::SteamNeeded => "steam_needed",
            ExportWarning::ThisMacOnly => "this_mac_only",
            ExportWarning::NoGameFiles => "no_game_files",
        }
    }
}

/// One existing export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ExportView {
    pub bundle_id: String,
    pub game: GameId,
    pub title: String,
    pub mode: ExportMode,
    /// Its game build or runtime changed since the export ("Repair").
    pub stale: bool,
    pub bundle: PathRef,
}

/// `export <game-id> --mode …`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportResult {
    pub game: GameId,
    pub mode: ExportMode,
    /// The `.app` written.
    pub bundle: String,
    pub size: Bytes,
    pub warnings: Vec<ExportWarning>,
    pub elapsed: Millis,
}

/// `export-prepare --game <id> --emit <path>` (internal, used by linked stubs). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPrepareReport {
    pub game: GameId,
    pub emitted: String,
    pub inputs_hash: String,
}
