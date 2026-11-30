//! Games, their builds and installations, and the PE scan profile (ARCHITECTURE §4 `game.rs`,
//! §10.1, §12.2).

use crate::{
    Bitness, CpuArch, Digest, GameId, GfxApi, Platform, RelPath, SteamAccountRef, UnixPath,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A game in the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Game {
    pub id: GameId,
    pub title: String,
    pub sources: Vec<LibrarySource>,
    pub builds: Vec<GameBuild>,
    pub install: Option<Installation>,
    pub preference: SourcePreference,
}

impl Game {
    /// The build the preference order picks among the available ones (§12.2 step 5).
    pub fn preferred_build(&self) -> Option<&GameBuild> {
        let platforms: Vec<Platform> = self.builds.iter().map(|b| b.platform).collect();
        let pick = self.preference.pick(&platforms)?;
        self.builds.iter().find(|b| b.platform == pick)
    }
}

/// Where the library learned about a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub enum LibrarySource {
    Steam {
        appid: u32,
        account: SteamAccountRef,
    },
    /// A Windows program the user added (`game add <exe>`).
    Local { picked_path: UnixPath },
}

/// One platform build of a game, as PICS or a scan describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GameBuild {
    pub platform: Platform,
    pub arches: Vec<CpuArch>,
    pub drm: DrmKind,
}

/// The DRM class, which decides routing (§12.2 step 8): Steamworks and SteamStub run in the Steam
/// prefix; DRM-free games get their own prefix.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum DrmKind {
    None,
    /// `steam_api(64).dll` present: needs the logged-in Windows Steam client.
    Steamworks,
    /// A `.bind` section (SteamStub wrapper).
    SteamStub,
    Denuvo,
    /// A third-party launcher marker from `catalog/launchers.toml` (the launcher's id).
    ThirdPartyLauncher(String),
    Unknown,
}

impl DrmKind {
    /// Whether the game must run in the Steam prefix with the client signed in.
    pub fn needs_steam_client(&self) -> bool {
        matches!(self, DrmKind::Steamworks | DrmKind::SteamStub)
    }

    /// The CLI value of `drm=` (`steam scan --manifest-only`).
    pub fn key(&self) -> &str {
        match self {
            DrmKind::None => "none",
            DrmKind::Steamworks => "steamworks",
            DrmKind::SteamStub => "steam-stub",
            DrmKind::Denuvo => "denuvo",
            DrmKind::ThirdPartyLauncher(_) => "third-party-launcher",
            DrmKind::Unknown => "unknown",
        }
    }
}

/// An installed build on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Installation {
    pub platform: Platform,
    /// The install root (`steamapps/common/<installdir>` or `library/<slug>`).
    pub root: UnixPath,
    pub entry: EntryPoint,
    pub fingerprint: BuildFingerprint,
    pub scan: Option<ApiProfile>,
}

/// What to start inside an installation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryPoint {
    /// Relative to the install root (from PICS `config/launch` or the picked exe).
    pub exe: RelPath,
    #[serde(default)]
    pub args: Vec<String>,
    /// Working directory relative to the install root; `None` = the exe's directory.
    #[serde(default)]
    pub cwd: Option<RelPath>,
}

/// Identifies one build of a game: learned results, recipes and stale exports key on it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildFingerprint {
    pub steam_buildid: Option<u32>,
    pub exe_sha256: Option<Digest>,
    /// The cheap PE pin: `TimeDateStamp` + `SizeOfImage` (research 05 §3).
    pub pe_stamp: Option<PeStamp>,
}

/// `IMAGE_FILE_HEADER.TimeDateStamp` and `IMAGE_OPTIONAL_HEADER.SizeOfImage` of the entry exe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeStamp {
    pub time_date_stamp: u32,
    pub size_of_image: u32,
}

/// The platform preference: native Mac, then Windows, then Linux (DECISIONS), with a per-game
/// override.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePreference {
    pub order: Vec<Platform>,
    /// True when the user reordered it for this game.
    #[serde(default)]
    pub overridden: bool,
}

impl Default for SourcePreference {
    fn default() -> SourcePreference {
        SourcePreference {
            order: vec![Platform::MacOs, Platform::Windows, Platform::Linux],
            overridden: false,
        }
    }
}

impl SourcePreference {
    /// The first platform in preference order that `available` offers.
    pub fn pick(&self, available: &[Platform]) -> Option<Platform> {
        self.order.iter().copied().find(|p| available.contains(p))
    }
}

/// What `wtm-pe::scan()` learned about a build (§10.1), keyed by its fingerprint. The pre-download
/// variant fills the same type from a depot file list and the PICS launch config.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiProfile {
    pub apis: BTreeSet<GfxApi>,
    /// The entry exe's bitness; `None` before the exe is known (manifest-only pass).
    pub bitness: Option<Bitness>,
    /// Engine id for engine profiles (`unity`, `unreal4`, `unreal5`, `source`, `godot`).
    pub engine: Option<String>,
    pub drm: Option<DrmKind>,
    /// Anti-cheat kinds found (`eac`, `battleye`); kernel-level or not comes from the side-car or
    /// the recipe (§14).
    #[serde(default)]
    pub anticheat: Vec<String>,
    /// Third-party launcher id from `catalog/launchers.toml`.
    pub launcher: Option<String>,
    /// Redistributables the game expects (`installscript.vdf`, `_CommonRedist/`), as
    /// `catalog/redists.toml` ids; unknown names are kept verbatim with an `unknown:` prefix.
    #[serde(default)]
    pub redists: Vec<String>,
    /// `nvngx_dlss.dll` present.
    #[serde(default)]
    pub dlss: bool,
}

/// One picture of a game (`wtm://art/<game>/<kind>`, §16.4; contract-changes CCR-3.5-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArtKind {
    /// The library grid's tile (600×900).
    Capsule,
    /// The wide banner (460×215).
    Header,
    /// The game page's hero.
    Hero,
    Logo,
    Icon,
}

/// The planner's view of a game (`PlanInputs.game`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameView {
    pub id: GameId,
    /// `crate::slug(title)`, fixed when the game was added (shim and prefix names depend on it).
    pub slug: String,
    pub title: String,
    pub install: Option<Installation>,
    pub drm: DrmKind,
    pub steam_appid: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_picks_mac_then_windows_then_linux() {
        let p = SourcePreference::default();
        assert_eq!(
            p.pick(&[Platform::Linux, Platform::Windows]),
            Some(Platform::Windows)
        );
        assert_eq!(p.pick(&[Platform::Linux]), Some(Platform::Linux));
        assert_eq!(
            p.pick(&[Platform::Windows, Platform::MacOs]),
            Some(Platform::MacOs)
        );
        assert_eq!(p.pick(&[]), None);
    }

    #[test]
    fn drm_routing() {
        assert!(DrmKind::Steamworks.needs_steam_client());
        assert!(DrmKind::SteamStub.needs_steam_client());
        assert!(!DrmKind::None.needs_steam_client());
        assert!(!DrmKind::ThirdPartyLauncher("ea-app".into()).needs_steam_client());
    }
}
