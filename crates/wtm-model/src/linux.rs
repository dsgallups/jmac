//! The Linux-only seam (ARCHITECTURE §13, §23): label (v1) → steamac hand-off (v1) → `KrunRunner`
//! (M8).

use crate::{GameId, UnixPath};
use serde::{Deserialize, Serialize};

/// Whether Linux-only games can run, and how.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum LinuxRunnerStatus {
    /// "Linux-only: not supported yet".
    Unavailable { reason: String },
    /// Another app handles them (`steamac`, found by bundle id).
    HandOff { handler: String },
    /// A runner of our own (M8).
    Available,
}

/// A Linux launch request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinuxLaunch {
    pub game: GameId,
    pub appid: Option<u32>,
    /// The Linux build's install dir, when installed by us.
    pub install: Option<UnixPath>,
}
