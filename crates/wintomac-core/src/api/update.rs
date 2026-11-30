//! The update check (ARCHITECTURE §24): "jmac <ver> is available" with a link to the release
//! page; the app never downloads or installs a release itself. Also where the running app is
//! (translocation and the "Drag jmac to Applications" note, §24 "First run of a downloaded
//! copy").
//!
//! Owner: WP-3.8 (Team Export). Declared by WP-0.3; changing a DTO is a contract change.
//!
//! `AppLocation` is the DTO of `CoreApi::app_location` and the IPC command `app_location`
//! (contract-changes "WP-3.8" item 2, and "WP-4.5.8" for the end of the self-move).

use crate::api::PathRef;
use serde::Serialize;

/// `update_check` result: the newer release, if any (`None` = up to date).
pub type ReleaseInfoDto = wtm_model::ReleaseInfo;

/// Where the running app is, and what to show at start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct AppLocation {
    /// The running `.app` (`None` outside a bundle: the CLI, tests).
    pub bundle: Option<PathRef>,
    /// Running from a read-only randomized mount (App Translocation).
    pub translocated: bool,
    pub prompt: MovePromptView,
}

/// What the app shows at start. Always `none` for a copy that is not translocated (every dev
/// build); a translocated copy always gets `dragInFinder`. jmac never moves itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum MovePromptView {
    None,
    /// "Drag jmac to Applications": the user quits jmac and drags it in Finder. "Show in
    /// Finder" reveals `original` (`null` when macOS does not say where it is).
    DragInFinder {
        original: Option<PathRef>,
    },
}
