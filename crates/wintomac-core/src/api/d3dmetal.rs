//! D3DMetal: guided import from the user's own GPTK DMG, never downloaded or bundled
//! (ARCHITECTURE §8.4, CLAUDE.md hard rule 2).
//!
//! Owner: WP-1.3a (Team Graphics). Declared by WP-0.3; changing a DTO is a contract change.

use serde::Serialize;
use wtm_model::{Bytes, RendererId};

/// A GPTK DMG found in `~/Downloads` (`d3dmetal_detect`). The path is the user's own download;
/// the UI shows `name` and passes `path` back to `d3dmetal_import`, which re-validates it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct DmgCandidate {
    pub path: String,
    pub name: String,
    pub size: Bytes,
}

/// `d3dmetal status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct D3dMetalStatus {
    pub imported: bool,
    /// GPTK version of the import.
    pub version: Option<String>,
    pub renderer: Option<RendererId>,
    /// A DMG waiting to be imported.
    pub candidate: Option<DmgCandidate>,
}

/// `d3dmetal import`: the read-only mount checked `anchor apple`, then copied unmodified with
/// `License.rtf`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct D3dMetalImportResult {
    pub version: String,
    pub renderer: RendererId,
}
