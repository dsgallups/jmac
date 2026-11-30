//! `catalog/steam.toml` (owner: Steam team): the client pin, CEF flags, downloader default, Steam
//! prefix drives and Cloud default (§12, §23).

use crate::{
    ArtifactId, CloudPolicy, DownloaderKind, DrivePolicyPref, LibraryLocation, RelPath,
    SteamClientPolicy,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamFile {
    pub schema: u32,
    pub client: SteamClientSection,
    /// Every client build we carry a manifest for (`catalog/steam-client/<build>/…`).
    #[serde(default, rename = "client_build")]
    pub builds: Vec<ClientBuild>,
    pub downloader: DownloaderSection,
    pub library_location: LibraryLocation,
    pub steam_prefix: SteamPrefixSection,
    pub cloud: CloudSection,
    pub components: SteamComponents,
    /// `[handoff]`: the Mac apps a Mac-native or Linux-only title is handed to (M4 contracts
    /// A13, WP-4.6).
    #[serde(default)]
    pub handoff: Option<HandoffCatalog>,
}

/// `[handoff]`. Bundle ids only: research 4.6-R found that steamac claims no `steam://` and takes
/// no app id by argv, URL or AppleEvent, so a launch mechanism is a later contract change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffCatalog {
    /// Valve's native Steam client (`com.valvesoftware.steam`).
    pub native_steam_bundle_id: String,
    /// steamac ("FX Steam Launcher", `es.fxgam.steamac`), for Linux-only titles.
    #[serde(default)]
    pub steamac_bundle_id: Option<String>,
}

/// `[client]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamClientSection {
    pub policy: ClientPinPolicy,
    /// The pinned build (`1792618285`).
    pub build: u32,
    /// `-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox`; never
    /// `-cef-enable-debugging` (validation refuses it).
    pub cef_flags: Vec<String>,
    /// `LC_ALL = "en_US.UTF-8"`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Stop the client after this long with no Steamworks session (10 min, T10).
    pub idle_stop_minutes: u32,
}

impl SteamClientSection {
    pub fn policy(&self) -> SteamClientPolicy {
        match self.policy {
            ClientPinPolicy::Pinned => SteamClientPolicy::Pinned { build: self.build },
            ClientPinPolicy::FollowValve => SteamClientPolicy::FollowValve,
        }
    }
}

/// `client.policy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClientPinPolicy {
    Pinned,
    FollowValve,
}

/// One `[[client_build]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientBuild {
    pub build: u32,
    /// Valve's manifest text, relative to `catalog/` (`steam-client/1792618285/…`).
    pub manifest: RelPath,
    /// `false` for builds kept only to prove pinning (1791918634, WP-0R.4).
    pub live: bool,
    pub note: Option<String>,
}

/// `[downloader]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloaderSection {
    pub default: DownloaderKind,
}

/// `[steam_prefix]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamPrefixSection {
    /// `open` until the M3 Scoped Steam prefix check passes (§9.4).
    pub drives: DrivePolicyPref,
}

/// `[cloud]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudSection {
    pub default: CloudPolicy,
}

/// `[components]`: which `components.toml` artifacts Steam uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamComponents {
    /// `SteamSetup.exe` (2,380,800 B, sha256 `7d365453…12bcb`).
    pub setup: ArtifactId,
    /// DepotDownloader 3.4.0 (`60e80c7c…f6a5`).
    pub depotdownloader: ArtifactId,
}
