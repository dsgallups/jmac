//! Shared IPC types: the error every command returns, job and session handles, `PathRef`, and the
//! removal preview several domains show (ARCHITECTURE §16.3).
//!
//! Owner: Core (WP-0.3). Changing a type here is a contract change (`CONTRACT_VERSION`).

use crate::errors::is_not_implemented;
use serde::{Deserialize, Serialize};
use std::fmt;
use wtm_model::{Bytes, CoreError, ErrorKind, JobId, SessionId, SpaceShortfall};

/// The error every IPC command returns: `CoreError`'s serde shape plus the M0 stub marker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[error("{kind}: {message}")]
pub struct IpcError {
    pub kind: ErrorKind,
    /// One sentence for the user.
    pub message: String,
    /// Technical detail for "Copy diagnostics".
    pub detail: Option<String>,
    /// Set on `NoSpace`: the job's estimate plus the reserve, and the free space.
    pub space: Option<SpaceShortfall>,
    /// The command exists in the contract but its service is a stub (CLI exit code 3).
    pub not_implemented: bool,
}

impl From<CoreError> for IpcError {
    fn from(e: CoreError) -> IpcError {
        IpcError {
            not_implemented: is_not_implemented(&e),
            kind: e.kind,
            message: e.message,
            detail: e.detail,
            space: e.space,
        }
    }
}

/// A started job (`JobEvent`s carry the same id).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct JobIdDto {
    pub job: JobId,
}

/// A started session (`SessionEvent`s carry the same id).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SessionIdDto {
    pub session: SessionId,
}

/// An opaque reference to a location the core knows (`reveal(PathRef)`): raw paths never cross
/// IPC (§16.3). Id-like, so it is both an output (inside DTOs) and an input (`reveal`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PathRef(pub String);

impl fmt::Display for PathRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a destructive action would remove and keep (artifact uninstall with its referents, §16.2
/// `/engines`; "Uninstall jmac", §24).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UninstallPreview {
    pub items: Vec<PreviewItem>,
    /// Sum of the sizes of the items that are removed.
    pub total: Bytes,
    /// Why the action cannot run as is ("used by 2 prefixes"); empty = it can.
    pub blockers: Vec<String>,
}

/// One line of an [`UninstallPreview`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PreviewItem {
    pub kind: PreviewItemKind,
    /// What the user sees ("Fallout Shelter prefix", "runtime/sikarugir-11.0_1").
    pub label: String,
    pub size: Bytes,
    /// Kept rather than removed (`--keep-games`, `--keep-exports`, a referent).
    pub keep: bool,
}

/// The sort of thing a preview line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum PreviewItemKind {
    Artifact,
    Template,
    Prefix,
    Snapshot,
    Game,
    Export,
    Archive,
    Cache,
    Logs,
    Shim,
    Keychain,
    Data,
}

impl PreviewItemKind {
    /// The CLI value (`remove[i].kind=`).
    pub fn key(self) -> &'static str {
        match self {
            PreviewItemKind::Artifact => "artifact",
            PreviewItemKind::Template => "template",
            PreviewItemKind::Prefix => "prefix",
            PreviewItemKind::Snapshot => "snapshot",
            PreviewItemKind::Game => "game",
            PreviewItemKind::Export => "export",
            PreviewItemKind::Archive => "archive",
            PreviewItemKind::Cache => "cache",
            PreviewItemKind::Logs => "logs",
            PreviewItemKind::Shim => "shim",
            PreviewItemKind::Keychain => "keychain",
            PreviewItemKind::Data => "data",
        }
    }
}

/// The result of a removal job (artifact uninstall, game remove, purge, uninstall). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalResult {
    /// Number of items removed.
    pub removed: u32,
    pub freed: Bytes,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::not_implemented;

    #[test]
    fn ipc_error_keeps_the_core_error_shape_and_the_stub_marker() {
        let e: IpcError = not_implemented("canary", "WP-1.7").into();
        assert!(e.not_implemented);
        assert_eq!(e.kind, ErrorKind::Unsupported);
        let json = serde_json::to_value(&e).unwrap();
        assert_eq!(json["kind"], "unsupported");
        assert_eq!(json["notImplemented"], true);
        let e: IpcError = CoreError::no_space(Bytes::from_gib(7), Bytes::from_gib(2)).into();
        assert!(!e.not_implemented);
        assert_eq!(
            serde_json::to_value(&e).unwrap()["space"]["required"],
            7u64 << 30
        );
    }
}
