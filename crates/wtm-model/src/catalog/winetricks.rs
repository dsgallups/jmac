//! `catalog/winetricks.toml` (owner: Compat team, WP-4.3): the winetricks verbs wintomac may run,
//! and the pinned files each one needs (M4 contracts A13, G1).
//!
//! Each payload is an ordinary `components.toml` artifact (`format = "file"`, sha256-pinned, with
//! its licence; Microsoft redistributables are `redistributable = false`), so payloads go through
//! `wtm-fetch`'s verify path and never reach a bundle or an export. The supervisor's winetricks
//! arm refuses a verb that is not listed here, and starts a listed one only when every payload is
//! in winetricks' cache with its sha256: winetricks never downloads anything itself.

use crate::ArtifactId;
use serde::{Deserialize, Serialize};

/// The file: `schema = 1` and `[[verb]]` tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinetricksFile {
    pub schema: u32,
    #[serde(default, rename = "verb")]
    pub verbs: Vec<WinetricksVerb>,
}

impl WinetricksFile {
    /// The allowlisted verb `verb`.
    pub fn verb(&self, verb: &str) -> Option<&WinetricksVerb> {
        self.verbs.iter().find(|v| v.verb == verb)
    }
}

/// One allowlisted verb.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinetricksVerb {
    /// The winetricks verb (`vcrun2019`, `d3dcompiler_47`).
    pub verb: String,
    /// Run on macOS with this verb's payloads and found to work; recipes may name only tested
    /// verbs.
    #[serde(default)]
    pub macos_tested: bool,
    /// The `components.toml` artifacts the verb needs in winetricks' cache (`W_CACHE`).
    #[serde(default)]
    pub payloads: Vec<ArtifactId>,
}
