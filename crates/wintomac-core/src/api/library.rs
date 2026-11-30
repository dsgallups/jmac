//! The library, game details, scans, `explain` and `plan` (ARCHITECTURE §10, §14, §16.2
//! `/library`, `/game/[id]`).
//!
//! Owner: WP-1.3b (Team Graphics B). Declared by WP-0.3; changing a DTO is a contract change.

use crate::api::{
    AnticheatSupport, AttentionView, FlagView, HandlerView, LaunchVariantView, LearnedView,
    PathRef, StalenessView,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use wtm_model::{
    ArtifactId, Bitness, Bytes, CloudPolicy, DriveLetter, DrmKind, GameBuild, GameId,
    GameModeState, GfxApi, IssueFlag, Layer, Origin, Outcome, Platform, PrefixId, Rating,
    Rejection, RendererId, SteamLaunch, SyncMode,
};

/// `games_list` query (`/library` filters and search).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GameQuery {
    #[serde(default)]
    pub search: Option<String>,
    /// All filters must match.
    #[serde(default)]
    pub filters: Vec<LibraryFilter>,
    #[serde(default)]
    pub offset: u32,
    /// 0 = no limit.
    #[serde(default)]
    pub limit: u32,
}

/// The `/library` filter chips (§16.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum LibraryFilter {
    Installed,
    PlaysWell,
    Steam,
    NeedsSteamClient,
    MacNative,
    LinuxOnly,
    NeedsAttention,
    NeedsLauncher,
}

/// One page of the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GamePage {
    pub games: Vec<GameSummary>,
    /// Matches before paging.
    pub total: u32,
    pub offset: u32,
}

/// A library tile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GameSummary {
    pub id: GameId,
    pub title: String,
    pub state: GameState,
    pub rating: Rating,
    /// The renderer the next launch starts with ("Metal: DXMT" chip).
    pub renderer: Option<RendererId>,
    pub needs_steam_client: bool,
    pub mac_native: bool,
    pub linux_only: bool,
    /// The cached PICS build of the installed branch is newer (§12.2 step 11): the "Update"
    /// badge, which runs `steam_install` again (job `SteamUpdate`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub update_available: bool,
    /// The recipe's rating is stale for this build or macOS (M4 contracts D2; WP-4.3).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub stale: bool,
    /// Whether its anti-cheat works under Wine (WP-4.3); `None` without one or without data.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub anticheat_support: Option<AnticheatSupport>,
    /// The `catalog/launchers.toml` id of the launcher it needs ("Needs <launcher>"), from the
    /// scan.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub launcher: Option<String>,
    /// The Mac app a Mac-native or Linux-only title is handed to (WP-4.6).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub handler: Option<HandlerView>,
}

/// The Play state of a game (§16.2 `/game/[id]` state machine, coarse).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum GameState {
    NotInstalled,
    Installing,
    Installed,
    Running,
    /// The renderer chain is exhausted, or a launcher is needed.
    NeedsAttention,
    /// Its library folder's volume is not connected.
    Unavailable,
}

impl GameState {
    pub fn key(self) -> &'static str {
        match self {
            GameState::NotInstalled => "not_installed",
            GameState::Installing => "installing",
            GameState::Installed => "installed",
            GameState::Running => "running",
            GameState::NeedsAttention => "needs_attention",
            GameState::Unavailable => "unavailable",
        }
    }
}

/// `/game/[id]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GameDetail {
    pub summary: GameSummary,
    pub builds: Vec<GameBuild>,
    pub scan: Option<ScanView>,
    pub prefix: Option<PrefixId>,
    /// The effective renderer chain, head first.
    pub chain: Vec<RendererId>,
    pub game_mode: Option<GameModeState>,
    pub cloud: Option<CloudPolicy>,
    pub steam_launch: Option<SteamLaunch>,
    pub flags: Vec<IssueFlag>,
    pub last_session: Option<LastSession>,
    pub install_dir: Option<PathRef>,
    /// A Steam job writing this title's files died (§12.2 step 14): "Verify files" is offered
    /// prominently. The page offers it from a menu either way.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub verify_offered: bool,
    /// The known-issue flags with their severity and explanation (M4 contracts D3; WP-4.3); a
    /// `blocks` flag replaces the Play button. `flags` keeps the bare flags.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub flag_views: Vec<FlagView>,
    /// The staleness badge of the recipe's rating (WP-4.3).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub staleness: Option<StalenessView>,
    /// "Needs attention": every renderer failed for this build (WP-4.1).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub attention: Option<AttentionView>,
    /// The learned winner (WP-4.1).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub learned: Option<LearnedView>,
    /// PICS's launch entries, for the Launch options tab (WP-4.6).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub launch_variants: Vec<LaunchVariantView>,
    /// A learned route to the Steam prefix is recorded for this title (`RerouteToSteam` after a
    /// `SteamNotReady` in its own prefix, WP-3.9): the page says that the next Play goes through
    /// Steam (kickoff §11a decision 3). `game explain` prints it as `steam_route=true`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub steam_route: bool,
    /// It plays in the Steam client's prefix (`prefix` is the Steam prefix), which a reset
    /// refuses (repair or rebuild the client instead), so the page offers no Reset Settings
    /// (contract-changes "M4.5: polish" item 6). Sent only while true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub steam_prefix: bool,
    /// A Steam title's copies besides the one that plays (decision 28): while the title reads as
    /// not installed, the copy in a folder whose disk is not connected ("A copy is on drive T:,
    /// which isn't connected"); while it is installed, every extra copy in another connected
    /// folder, which the page offers to delete (it asks first). The copy installed last plays.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub other_copies: Vec<GameCopyView>,
    /// A game wintomac installed itself (an installer run, WP-4.7: its files are under
    /// `library/`): `game_remove` may delete its files (`delete_files`), so the page's Remove
    /// deletes them too (M4.5 WP-4.5.1, G19). `false` for a program the user picked, whose files
    /// stay where they are, and for every Steam title (`steam_uninstall` removes those).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub files_deletable: bool,
}

/// One copy of a Steam title in a library folder (`GameDetail.other_copies`, decision 28).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GameCopyView {
    /// The library folder (`LibraryFolderView.id`; `steam uninstall --library`).
    pub folder: String,
    /// Its drive letter in the Steam prefix (`t`, …), as the page names it ("drive T:").
    pub drive: DriveLetter,
    /// The folder, for Reveal (`library-folder:<id>`).
    pub path: PathRef,
    /// False while its disk is not connected (the copy cannot play or be deleted then).
    pub connected: bool,
    /// The copy's size from its app manifest (`SizeOnDisk`); absent while the disk is not
    /// connected or the manifest gives none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub bytes: Option<Bytes>,
}

/// A cached picture of a game (`CoreApi::art_file`). Rust only: paths never cross IPC, and the
/// app's `wtm://art` handler canonicalises this one against `cache/art/` (§16.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtFile {
    pub path: PathBuf,
    pub mime: &'static str,
}

/// The last session's facts ("last-session frame stats").
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LastSession {
    pub outcome: Outcome,
    pub renderer: Option<RendererId>,
    /// Frame times in thousandths of a millisecond.
    pub p50_milli: Option<u32>,
    pub p99_milli: Option<u32>,
}

/// What a PE scan (or a manifest-only scan) found (§10.1). Also the result of `game scan` and
/// `steam scan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ScanView {
    pub game: GameId,
    pub api: Option<GfxApi>,
    pub bitness: Option<Bitness>,
    /// `unity`, `unreal4`, `gamemaker`, …
    pub engine: Option<String>,
    pub drm: DrmKind,
    /// The anti-cheat label (`eac`, `battleye`, …), if any.
    pub anticheat: Option<String>,
    /// A `catalog/launchers.toml` id, if the game needs one.
    pub launcher: Option<String>,
    /// `catalog/redists.toml` ids the depot installs.
    pub redists: Vec<String>,
    /// Only depot manifests were read (nothing installed).
    pub manifest_only: bool,
}

/// `game add <exe> [--title T]`. CLI and IPC (`game_add_local`) input.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct AddLocalGame {
    /// A path the user picked in the dialog (validated by the core).
    pub exe: String,
    #[serde(default)]
    pub title: Option<String>,
}

/// "Why?": every effective value with its layer and origin (`game explain`, §14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct EffectiveConfigView {
    pub game: GameId,
    pub prefix: Option<PrefixId>,
    pub runtime: Option<ArtifactId>,
    pub chain: Vec<ChainStepView>,
    pub values: Vec<ExplainedValue>,
    pub rejections: Vec<Rejection>,
}

/// One renderer-chain step and the layer that put it there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ChainStepView {
    pub renderer: RendererId,
    pub vulkan_driver: Option<RendererId>,
    pub layer: Layer,
}

/// One effective value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ExplainedValue {
    /// The config key, as the recipe file spells it (`runtime.sync`, `runtime.retina`,
    /// `env.DXVK_HUD`; M4 contracts E9).
    pub key: String,
    /// Display form of the value.
    pub value: String,
    pub layer: Layer,
    pub origin: Origin,
}

/// The user layer for one game (`game_overrides_set`); `None` = not overridden.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UserOverridesDto {
    /// Graphics chain order ("drag to reorder").
    #[serde(default)]
    pub chain: Option<Vec<RendererId>>,
    #[serde(default)]
    pub sync: Option<SyncMode>,
    #[serde(default)]
    pub steam_launch: Option<SteamLaunch>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub env: Option<Vec<EnvPair>>,
    #[serde(default)]
    pub retina: Option<bool>,
    /// The experimental renderer tier for this game (M4 contracts D1; WP-4.3 resolves the whole
    /// user layer).
    #[serde(default)]
    pub experimental: Option<bool>,
    /// The frame cap (`graphics.max_fps`).
    #[serde(default)]
    pub max_fps: Option<u32>,
    /// MetalFX spatial upscaling (`graphics.metalfx_spatial`).
    #[serde(default)]
    pub metalfx: Option<bool>,
    /// The Metal HUD (`graphics.hud`).
    #[serde(default)]
    pub hud: Option<bool>,
    #[serde(default)]
    pub option_is_alt: Option<bool>,
    #[serde(default)]
    pub command_is_ctrl: Option<bool>,
    /// `input.cursor_clipping` (M4 contracts A3).
    #[serde(default)]
    pub cursor_clipping: Option<bool>,
    /// D3DMetal ray tracing (`graphics.dxr`, `D3DM_SUPPORT_DXR`).
    #[serde(default)]
    pub dxr: Option<bool>,
    /// D3DMetal's Metal 4 path (`[graphics.d3dmetal] mtl4`, `D3DM_MTL4`; A4).
    #[serde(default)]
    pub d3dmetal_mtl4: Option<bool>,
    /// PICS's launch entry to use (`LaunchVariantView.index`).
    #[serde(default)]
    pub launch_variant: Option<u32>,
    /// The build to prefer for this game (`macos`, `windows`, `linux`).
    #[serde(default)]
    pub source: Option<Platform>,
}

/// The stored user layer of one game (`game_overrides_get`, M4 contracts D1): a mirror of
/// [`UserOverridesDto`], all `None` when nothing is stored, so the UI can send the whole DTO back
/// (`game_overrides_set` replaces the whole layer).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UserOverridesView {
    pub chain: Option<Vec<RendererId>>,
    pub sync: Option<SyncMode>,
    pub steam_launch: Option<SteamLaunch>,
    pub args: Option<Vec<String>>,
    pub env: Option<Vec<EnvPairView>>,
    pub retina: Option<bool>,
    pub experimental: Option<bool>,
    pub max_fps: Option<u32>,
    pub metalfx: Option<bool>,
    pub hud: Option<bool>,
    pub option_is_alt: Option<bool>,
    pub command_is_ctrl: Option<bool>,
    pub cursor_clipping: Option<bool>,
    pub dxr: Option<bool>,
    pub d3dmetal_mtl4: Option<bool>,
    pub launch_variant: Option<u32>,
    pub source: Option<Platform>,
}

impl From<&UserOverridesDto> for UserOverridesView {
    /// The stored layer `game_overrides_set` writes from `o` (it replaces the whole layer).
    fn from(o: &UserOverridesDto) -> UserOverridesView {
        UserOverridesView {
            chain: o.chain.clone(),
            sync: o.sync,
            steam_launch: o.steam_launch,
            args: o.args.clone(),
            env: o.env.as_ref().map(|v| {
                v.iter()
                    .map(|p| EnvPairView {
                        key: p.key.clone(),
                        value: p.value.clone(),
                    })
                    .collect()
            }),
            retina: o.retina,
            experimental: o.experimental,
            max_fps: o.max_fps,
            metalfx: o.metalfx,
            hud: o.hud,
            option_is_alt: o.option_is_alt,
            command_is_ctrl: o.command_is_ctrl,
            cursor_clipping: o.cursor_clipping,
            dxr: o.dxr,
            d3dmetal_mtl4: o.d3dmetal_mtl4,
            launch_variant: o.launch_variant,
            source: o.source,
        }
    }
}

/// One stored environment override ([`EnvPair`]'s output mirror).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct EnvPairView {
    pub key: String,
    pub value: String,
}

/// One user environment override (never a secret; never `WINEPREFIX`/`WINESERVER`/`WINEMSYNC`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct EnvPair {
    pub key: String,
    pub value: String,
}

/// `game install-from <installer> [--title T] [--interactive]` (M4 contracts E7). Rust only: the
/// Tauri command `game_run_installer(path)` passes the defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallerOptions {
    /// The game's title (default: what the installer names, else the exe's stem).
    pub title: Option<String>,
    /// Show the installer's own windows instead of running it silently.
    pub interactive: bool,
}

/// What `game install-from` installed (`JobResult::GameInstalled`, M4 contracts E7; WP-4.7 fills
/// it). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallFromResult {
    /// The game it added (`game=`, `title=`, `state=`).
    pub game: GameSummary,
    /// The exe it picked inside the install root (`exe=`).
    pub exe: wtm_model::UnixPath,
    /// The game's new prefix, where the installer ran (`prefix=`).
    pub prefix: PrefixId,
    /// What kind of installer it was (`installer_kind=`).
    pub installer_kind: InstallerKind,
}

/// `installer_kind=` (M4 contracts E7). CLI only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum InstallerKind {
    Inno,
    Nsis,
    Msi,
    /// Recognised as none of the above (run as a plain program).
    Unknown,
}

impl InstallerKind {
    pub fn key(self) -> &'static str {
        match self {
            InstallerKind::Inno => "inno",
            InstallerKind::Nsis => "nsis",
            InstallerKind::Msi => "msi",
            InstallerKind::Unknown => "unknown",
        }
    }
}

/// `plan <game-id> | --exe <path> [--renderer <id>]`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRequest {
    pub target: PlanTarget,
    /// Force this renderer at the head of the chain.
    pub renderer: Option<RendererId>,
}

/// What to plan or run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanTarget {
    Game(GameId),
    /// A Windows program by path (test apps, tools).
    Exe(String),
}

/// The plan as `wintomac plan` prints it. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanView {
    pub game: Option<GameId>,
    pub exe: Option<String>,
    pub prefix: Option<PrefixId>,
    pub runtime: ArtifactId,
    pub lane: String,
    /// `LaunchModel::key()` (`direct-shim`, …).
    pub launch_model: String,
    pub sync: SyncMode,
    pub chain: Vec<ChainStepView>,
    pub values: Vec<ExplainedValue>,
    pub rejections: Vec<Rejection>,
    /// `PlanProvenance::inputs_hash` (64 hex).
    pub inputs_hash: String,
}
