//! "Uninstall jmac" (ARCHITECTURE §8.5, §24): `uninstall_preview`, then `uninstall`.
//!
//! Owner: WP-6.8 (Team Export). Declared by WP-0.3; changing a DTO is a contract change.

use serde::Deserialize;

/// What to keep (`uninstall [--keep-games] [--keep-exports]`). IPC and CLI input.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UninstallOptionsDto {
    #[serde(default)]
    pub keep_games: bool,
    #[serde(default)]
    pub keep_exports: bool,
}
