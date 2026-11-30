//! `catalog/components.toml` (owner: Store team): SteamSetup, DepotDownloader, winetricks.

use super::ArtifactEntry;
use serde::{Deserialize, Serialize};

/// The file: `schema = 1` and `[[component]]` tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentsFile {
    pub schema: u32,
    #[serde(default, rename = "component")]
    pub components: Vec<ArtifactEntry>,
}
