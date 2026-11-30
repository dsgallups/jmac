//! `catalog/macos.toml` (owner: Quality team): known-good and known-broken macOS builds per
//! artifact (§20 "Detection").

use crate::ArtifactId;
use serde::{Deserialize, Serialize};

/// The file: `schema = 1` and `[[entry]]` tables.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacosFile {
    pub schema: u32,
    #[serde(default, rename = "entry")]
    pub entries: Vec<MacosEntry>,
}

impl MacosFile {
    /// The "broken" record for `artifact` on macOS build `build` (`25G…`), if any.
    pub fn broken(&self, artifact: &ArtifactId, build: &str) -> Option<&BrokenBuild> {
        self.entries
            .iter()
            .filter(|e| &e.artifact == artifact)
            .flat_map(|e| &e.known_broken)
            .find(|b| b.build == build)
    }
}

/// One `[[entry]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacosEntry {
    pub artifact: ArtifactId,
    #[serde(default)]
    pub known_good: Vec<String>,
    #[serde(default)]
    pub known_broken: Vec<BrokenBuild>,
}

/// A macOS build an artifact is broken on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrokenBuild {
    pub build: String,
    pub note: String,
}
