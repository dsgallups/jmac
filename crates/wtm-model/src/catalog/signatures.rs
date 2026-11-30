//! `catalog/signatures.toml` (owner: Supervisor team): failure strings and their classes (§10.5).

use crate::{RendererId, SignatureId};
use serde::{Deserialize, Serialize};

/// The file: `schema = 1` and `[[signature]]` tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignaturesFile {
    pub schema: u32,
    #[serde(default, rename = "signature")]
    pub signatures: Vec<SignatureEntry>,
}

impl SignaturesFile {
    /// The matching signature for one log line, by class priority (§10.5: DRM, launcher and
    /// disk-full before renderer classes), then file order.
    pub fn first_match(&self, source: LogSource, line: &str) -> Option<&SignatureEntry> {
        self.signatures
            .iter()
            .filter(|s| s.matches(source, line))
            .min_by_key(|s| s.class.priority())
    }
}

/// One `[[signature]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignatureEntry {
    pub id: SignatureId,
    pub class: SignatureClass,
    pub source: LogSource,
    /// Any of these substrings matches (case-sensitive; logs are machine-written).
    pub contains: Vec<String>,
    /// For `launcher` signatures: the `catalog/launchers.toml` id.
    pub launcher: Option<String>,
    /// For renderer signatures tied to specific renderers.
    #[serde(default)]
    pub renderers: Vec<RendererId>,
    pub note: Option<String>,
}

impl SignatureEntry {
    pub fn matches(&self, source: LogSource, line: &str) -> bool {
        self.source == source && self.contains.iter().any(|c| line.contains(c.as_str()))
    }
}

/// What a signature means for classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum SignatureClass {
    /// `SteamAPI_Init failed`, `[S_API FAIL]`: `SteamNotReady`, never a renderer advance.
    Drm,
    /// A launcher hand-off or a needed launcher.
    Launcher,
    /// Disk full: `Crash{disk-full}`, never a renderer advance.
    DiskFull,
    /// `EXCEPTION_ILLEGAL_INSTRUCTION`: one retry with AVX advertised.
    Cpu,
    /// May advance the renderer chain.
    Renderer,
    /// A crash that is not renderer-class.
    Crash,
    /// `err:sync:msync_init`: a tripwire (impossible by construction).
    Msync,
    /// Steam client health (bootstrap, webhelper, connection logs).
    SteamClient,
    /// Known noise that is not a failure (`err:setupapi:create_dest_file … (error=80)` after
    /// `wineboot -u` over PrefixLink links, CCR-0R.3-2).
    Expected,
}

impl SignatureClass {
    /// Lower is checked first (§10.5 "Classification order").
    pub fn priority(self) -> u8 {
        match self {
            SignatureClass::Drm => 0,
            SignatureClass::Launcher => 1,
            SignatureClass::DiskFull => 2,
            SignatureClass::Cpu => 3,
            SignatureClass::Renderer => 4,
            SignatureClass::Crash => 5,
            SignatureClass::Msync => 6,
            SignatureClass::SteamClient => 7,
            SignatureClass::Expected => 8,
        }
    }
}

/// Which log a signature reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LogSource {
    /// The session's `wine.log`.
    WineLog,
    WineserverLog,
    /// Steam's `bootstrap_log.txt`.
    SteamBootstrap,
    /// Steam's `webhelper.txt`.
    SteamWebhelper,
    /// Steam's `steamui_login.txt`.
    SteamUiLogin,
    /// Steam's `connection_log.txt`.
    SteamConnection,
}
