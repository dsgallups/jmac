//! App releases and the update check seam (ARCHITECTURE §23 "App release location", §24).

use serde::{Deserialize, Serialize};

/// A release channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum ReleaseChannel {
    Stable,
    Candidate,
}

/// A published release, as the update check shows it ("jmac <ver> is available").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReleaseInfo {
    pub version: String,
    pub channel: ReleaseChannel,
    /// The release page ("Open download page"); the app never downloads it itself.
    pub url: String,
    pub notes: String,
    /// `YYYY-MM-DD`.
    pub published: String,
}
