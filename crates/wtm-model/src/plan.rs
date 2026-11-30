//! Launch plans: what `wtm-plan::plan(&PlanInputs)` reads and returns (ARCHITECTURE §4 `plan.rs`,
//! §7.4, §10).
//!
//! `plan()` is pure and deterministic: the same `PlanInputs` give the same `LaunchPlan`, and
//! hashing the inputs gives `PlanProvenance::inputs_hash`. `advance(&LaunchPlan, &Outcome)` walks
//! the fallback chain.

use crate::catalog::{MacosFile, SelectionFile};
use crate::{
    ApiProfile, ArtifactId, ArtifactKind, ArtifactRef, Bitness, BuildFingerprint, CanaryId,
    CatalogRev, CpuArch, Deadlines, Digest, DosPath, DriveMap, EffectiveConfig, EnvSet, GameId,
    GameView, GfxApi, InstallStrategy, InstalledPrefix, InstalledRuntime, LaneId, Layer,
    MacVersion, Outcome, PrefixId, PrefixOp, Qos, RendererId, RendererSpec, RuntimeSpec,
    SteamClientState, SyncMode, Translator, UnixPath, UserSession, ValidationReport, WineTool,
};
use serde::{Deserialize, Serialize};

/// A complete, self-describing launch: written to `plan.json` before anything spawns, and
/// replayable on another Mac (`wintomac replay plan.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchPlan {
    pub plan_version: u32,
    pub kind: SessionKind,
    pub game: Option<GameId>,
    pub runtime: ArtifactRef,
    pub translator: Translator,
    pub prefix: PrefixId,
    pub sync: SyncMode,
    /// The renderer fallback chain (§10.5); `chosen` indexes it.
    pub chain: Vec<RendererChoice>,
    pub chosen: u8,
    /// Every candidate the filters dropped, for "Why this renderer?".
    pub rejected: Vec<Rejection>,
    pub launch_model: LaunchModel,
    pub program: Program,
    /// Complete and ordered, each entry with provenance; nothing is inherited.
    pub env: EnvSet,
    /// Desired prefix state; reconcile applies only the difference (empty on the default path).
    pub prefix_ops: Vec<PrefixOp>,
    /// The allowlisted winetricks verbs the launch's config names (`EffectiveConfig.winetricks`,
    /// §9.5): the prefix service runs the ones `AppliedState.winetricks` lacks before the ops,
    /// through WP-4.3's winetricks stage (M4 Wave 0 review). Skipped while empty, so a plan
    /// without verbs serialises as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub winetricks: Vec<String>,
    pub deadlines: Deadlines,
    pub steam: Option<SteamNeeds>,
    pub qos: Qos,
    pub telemetry: Telemetry,
    pub provenance: PlanProvenance,
}

impl LaunchPlan {
    /// The plan format this build writes.
    pub const VERSION: u32 = 1;

    /// The renderer choice this launch uses.
    pub fn chosen_choice(&self) -> Option<&RendererChoice> {
        self.chain.get(usize::from(self.chosen))
    }
}

/// What a session runs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case")]
pub enum SessionKind {
    Game,
    SteamClient,
    Tool(WineTool),
    Canary(CanaryId),
    /// Planning for an export (§15.4: non-redistributable artifacts dropped, D3DMetal dropped).
    Export(ExportMode),
}

/// Export semantics (DECISIONS): DRM-free → standalone, Steamworks → linked; the user may override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum ExportMode {
    Standalone,
    Linked,
}

impl ExportMode {
    /// The CLI value of `mode=` (the `--mode` spelling).
    pub fn key(self) -> &'static str {
        match self {
            ExportMode::Standalone => "standalone",
            ExportMode::Linked => "linked",
        }
    }
}

/// One step of the renderer chain.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RendererChoice {
    pub renderer: RendererId,
    /// The paired Vulkan driver (`moltenvk-1.4.2`) for Vulkan-based renderers.
    pub vulkan_driver: Option<RendererId>,
    pub strategy: InstallStrategy,
    /// Engine switch arguments added for this step (`-dx11`).
    pub api_switch: Vec<String>,
    /// The layer that put this renderer here.
    pub why: Layer,
}

/// A candidate the planner dropped, and why.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Rejection {
    pub renderer: RendererId,
    pub reason: RejectReason,
}

/// Why a candidate was dropped (§10.4 filters).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum RejectReason {
    /// Neither installed nor installable from the catalog.
    NotInstalled {
        artifact: ArtifactId,
    },
    /// D3DMetal without a GPTK import.
    NotImported,
    /// In the selection row's `never` list.
    Never,
    ApiUnsupported {
        api: GfxApi,
    },
    Bitness {
        needed: Bitness,
    },
    UnixArch {
        renderer: CpuArch,
        runtime: CpuArch,
    },
    /// The lane lacks a capability the renderer needs.
    LaneCaps {
        lane: LaneId,
        missing: String,
    },
    /// No strategy rule fits the lane.
    NoStrategy {
        lane: LaneId,
    },
    MacosTooOld {
        needed: MacVersion,
        host: MacVersion,
    },
    /// `catalog/macos.toml` lists this macOS build as broken for the artifact.
    KnownBroken {
        macos_build: String,
    },
    /// Experimental tier while `experimental_ok` is off.
    Experimental,
    /// The session kind's licence policy (exports drop non-redistributable artifacts).
    Licence {
        reason: String,
    },
    /// The template's `ValidationReport` disabled it on this runtime.
    ValidationFailed {
        canary: Option<CanaryId>,
    },
    /// No usable Vulkan driver among the renderer's candidates.
    NoVulkanDriver,
}

impl RejectReason {
    /// The CLI value of `rejected[i].reason=` (snake_case).
    pub fn key(&self) -> &'static str {
        match self {
            RejectReason::NotInstalled { .. } => "not_installed",
            RejectReason::NotImported => "not_imported",
            RejectReason::Never => "never",
            RejectReason::ApiUnsupported { .. } => "api_unsupported",
            RejectReason::Bitness { .. } => "bitness",
            RejectReason::UnixArch { .. } => "unix_arch",
            RejectReason::LaneCaps { .. } => "lane_caps",
            RejectReason::NoStrategy { .. } => "no_strategy",
            RejectReason::MacosTooOld { .. } => "macos_too_old",
            RejectReason::KnownBroken { .. } => "known_broken",
            RejectReason::Experimental => "experimental",
            RejectReason::Licence { .. } => "licence",
            RejectReason::ValidationFailed { .. } => "validation_failed",
            RejectReason::NoVulkanDriver => "no_vulkan_driver",
        }
    }
}

/// How the process is started (§7.4, §11.2, §15).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum LaunchModel {
    /// Library default: spawn the hidden per-game shim, whose executable is the loader.
    DirectShim { bundle: UnixPath },
    /// Exports: LaunchServices starts the stub, which waits and `exec`s the loader.
    LaunchServicesStub { bundle: UnixPath },
    /// Fallback: the stub spawns the bundle's loader.
    SpawnEmbedded { bundle: UnixPath },
    /// `open steam://run/<id>` for Mac-native titles.
    NativeMac { url: String },
    /// Hand-off to another app (steamac; later the VM runner).
    External { handler: String },
    /// Tools and canaries in scratch prefixes.
    Plain,
}

impl LaunchModel {
    pub fn key(&self) -> &'static str {
        match self {
            LaunchModel::DirectShim { .. } => "direct-shim",
            LaunchModel::LaunchServicesStub { .. } => "launch-services-stub",
            LaunchModel::SpawnEmbedded { .. } => "spawn-embedded",
            LaunchModel::NativeMac { .. } => "native-mac",
            LaunchModel::External { .. } => "external",
            LaunchModel::Plain => "plain",
        }
    }
}

/// The Windows program and its arguments.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    /// By DOS path (`D:\Game.exe`, `S:\SteamLibrary\steamapps\common\…`): game prefixes have no
    /// `z:`.
    pub exe: DosPath,
    pub args: Vec<String>,
    /// The Unix working directory (`addchdir_np`).
    pub cwd: Option<UnixPath>,
}

/// What the session records and how loudly Wine logs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Telemetry {
    /// Metal HUD overlay (`MTL_HUD_ENABLED`).
    pub hud: bool,
    /// HUD per-frame lines to the log (`MTL_HUD_LOG_ENABLED`) for `hud.csv`.
    pub hud_log: bool,
    pub wine_debug: WineDebug,
    /// The chosen renderer has not won for this `LearnKey`'s build yet (§10.5): no recorded
    /// verdict, or a latest verdict that is a failure.
    pub probation: bool,
}

/// `WINEDEBUG` levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum WineDebug {
    /// `-all`
    Quiet,
    /// `err+all,fixme-all` (probation)
    Probation,
    /// "Run with diagnostics": probation's `err+all,fixme-all` plus winecoreaudio's channel
    /// (`+coreaudio`, kickoff WP-4.1 task 18), and `+loaddll` on request. The pinned
    /// winecoreaudio builds print no latency value on that channel, so whether it can feed
    /// `audio_latency_ms` is for the Q8f rerun to decide.
    Diagnostics { loaddll: bool },
}

impl WineDebug {
    pub fn value(self) -> &'static str {
        match self {
            WineDebug::Quiet => "-all",
            WineDebug::Probation => "err+all,fixme-all",
            WineDebug::Diagnostics { loaddll: false } => "err+all,fixme-all,+coreaudio",
            WineDebug::Diagnostics { loaddll: true } => "err+all,fixme-all,+coreaudio,+loaddll",
        }
    }
}

/// Where a plan came from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanProvenance {
    pub catalog_rev: CatalogRev,
    pub recipe_rev: Option<String>,
    /// Hash over every artifact the plan uses (runtime, renderers, the MoltenVK build).
    pub artifact_set_hash: Digest,
    /// Hash over the serialised `PlanInputs`.
    pub inputs_hash: Digest,
}

/// What a Steam launch needs (§12).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamNeeds {
    pub appid: u32,
    /// Wait for `ActiveUser != 0` before spawning.
    pub gate: bool,
    pub launch: SteamLaunch,
    pub cloud: CloudPolicy,
}

/// How a Steam title starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum SteamLaunch {
    /// Spawn the game's shim directly in the Steam prefix (keeps Game Mode identity).
    Direct,
    /// `steam.exe -applaunch <id>` (tracked by process class; loses Game Mode identity).
    Applaunch,
}

/// How a title's Steam Cloud saves sync (§12.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CloudPolicy {
    /// Steamworks titles calling `ISteamRemoteStorage` sync through the running client.
    ViaApi,
    /// Auto-Cloud titles need the client to launch them.
    ViaApplaunch,
    /// DRM-free titles in their own prefix.
    NotSynced,
}

/// Everything `plan()` reads; hashing it gives `PlanProvenance::inputs_hash`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanInputs {
    pub kind: SessionKind,
    pub game: Option<GameView>,
    pub scan: Option<ApiProfile>,
    pub config: EffectiveConfig,
    pub catalog: CatalogView,
    pub installed: InstalledSet,
    /// The prefix this launch runs in (the game's own, the Steam prefix, a scratch prefix) with
    /// its location. `None` lets `plan()` report `PlanError::PrefixMissing` for kinds that need one.
    pub prefix: Option<InstalledPrefix>,
    pub steam: Option<SteamPrefixView>,
    pub template_report: Option<ValidationReport>,
    pub host: HostFacts,
    pub learned: Option<LearnedWinner>,
    /// The renderers whose latest recorded verdict for this game's fingerprint, runtime and
    /// recipe_rev is a win (a recorded failure never puts a renderer here). Probation (§10.5) is
    /// "the chosen renderer is not in here". Left out while empty, so a plain launch hashes as
    /// before (M4 contracts A6).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub learned_ran: Vec<RendererId>,
    pub cursor: FallbackCursor,
    /// The ensured per-game shim (`wtm-shim::ensure` runs before `plan`, §3.2), for `DirectShim`.
    pub shim: Option<ShimRef>,
    /// Per-launch escalations the user asked for (`run --diagnostics`, the bench's HUD log).
    /// Left out of the serialised form while all off, so a plain launch hashes as before.
    #[serde(default, skip_serializing_if = "LaunchOptions::is_default")]
    pub options: LaunchOptions,
}

/// Per-launch options that change the plan but belong to no config layer (§7.7): they are
/// picked for one launch and are part of `PlanInputs`, so `inputs_hash` covers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LaunchOptions {
    /// "Run with diagnostics": `WINEDEBUG=err+all,fixme-all,+coreaudio`, the Metal HUD and its log.
    pub diagnostics: bool,
    /// With `diagnostics`: `+loaddll` in `WINEDEBUG`.
    pub loaddll: bool,
    /// The Metal HUD and its per-frame log for `hud.csv` (bench runs); `WINEDEBUG` unchanged.
    pub bench_hud_log: bool,
    /// A session asks for frame statistics (`hud.csv`) on a plain run (M4 contracts A7). The
    /// planner's rule R2 (U6, decided 2026-11-09) plans nothing for it: the HUD logs its frames
    /// only with its visible overlay (WP-4.2 Q8a), which only `diagnostics` and `bench_hud_log`
    /// turn on, so a plain run has no `hud.csv`. Left out while off, so options set before it
    /// existed serialise and hash as before.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub frame_stats: bool,
}

impl LaunchOptions {
    /// All off: a plain launch.
    pub fn is_default(&self) -> bool {
        *self == LaunchOptions::default()
    }
}

/// `sessions/<game>/<ts>/inputs.json`, beside `plan.json` (M4 contracts A12): the `PlanInputs`
/// a plan was made from, written **verbatim**, so `replay` can plan again and compare.
/// `PlanInputs` carries no token and no account name; any redaction would make every replay
/// report `matches=false`. The writer re-reads the file and checks that its `inputs_hash` equals
/// `plan.provenance.inputs_hash`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedInputs {
    pub schema: u32,
    pub inputs: PlanInputs,
}

impl RecordedInputs {
    /// The schema this build writes.
    pub const SCHEMA: u32 = 1;

    /// The file name in a session directory.
    pub const FILE: &'static str = "inputs.json";

    pub fn new(inputs: PlanInputs) -> RecordedInputs {
        RecordedInputs {
            schema: Self::SCHEMA,
            inputs,
        }
    }
}

/// The part of the catalog the planner reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogView {
    pub rev: CatalogRev,
    pub runtimes: Vec<RuntimeSpec>,
    pub renderers: Vec<RendererSpec>,
    pub selection: SelectionFile,
    pub macos: MacosFile,
}

/// What is installed on this Mac.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledSet {
    pub runtimes: Vec<InstalledRuntime>,
    /// Every other installed artifact (renderers, components, imports, derived).
    pub artifacts: Vec<InstalledArtifact>,
}

impl InstalledSet {
    pub fn artifact(&self, id: &ArtifactId) -> Option<&InstalledArtifact> {
        self.artifacts.iter().find(|a| &a.artifact.id == id)
    }

    pub fn runtime(&self, id: &ArtifactId) -> Option<&InstalledRuntime> {
        self.runtimes.iter().find(|r| &r.spec.artifact.id == id)
    }
}

/// An installed artifact and its root (`artifacts/<kind>/<name>-<ver>-<sha8>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledArtifact {
    pub artifact: ArtifactRef,
    pub kind: ArtifactKind,
    pub root: UnixPath,
}

/// The Steam side of a plan (§9.6, §12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamPrefixView {
    pub prefix: PrefixId,
    pub client: SteamClientState,
    /// One letter per library folder (`s:` → `$DATA/steam/library`, then `t:`, …).
    pub library_drives: Vec<DriveMap>,
}

/// Facts about this Mac.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostFacts {
    pub macos: MacVersion,
    /// `25G…`, matched against `catalog/macos.toml`.
    pub macos_build: String,
    pub rosetta: bool,
    pub cpu: CpuArch,
    /// The displays, the main one first (`wtm_sys::display::displays`); empty without a
    /// window-server session. The planner reads the main display's size for the launch-argument
    /// placeholders `{display.width}` and `{display.height}` (`wtm_compat::placeholder`).
    pub displays: Vec<DisplayInfo>,
    pub session: UserSession,
    pub signing: SigningIdentity,
}

/// One display.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayInfo {
    pub id: u32,
    /// The current mode's size in points (the built-in panel: 1728x1117), what a Windows
    /// program sees with `RetinaMode` off [M S04 §2.1].
    pub width: u32,
    pub height: u32,
    /// Refresh rate in millihertz (120 Hz = 120000).
    pub refresh_milli_hz: u32,
    pub builtin: bool,
    /// The current mode's backing size in physical pixels (the built-in panel: 3456x2234), what
    /// a DPI-aware Windows program sees with `RetinaMode=y` [M S04 §2.1]. 0 = not reported
    /// (inputs recorded before it existed), read as the point size.
    #[serde(default)]
    pub pixel_width: u32,
    #[serde(default)]
    pub pixel_height: u32,
}

impl DisplayInfo {
    /// The size a Windows program sees on this display: the point size, or the backing pixels
    /// when the prefix runs with `RetinaMode=y` (a display without a pixel size reads as its
    /// point size; on a 1x display both are the same).
    pub fn windows_size(&self, retina: bool) -> (u32, u32) {
        if retina && self.pixel_width > 0 && self.pixel_height > 0 {
            (self.pixel_width, self.pixel_height)
        } else {
            (self.width, self.height)
        }
    }
}

/// How shims and exports are signed (§20): the ARM64 seam.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SigningIdentity {
    #[default]
    AdHoc,
    DeveloperId {
        team: String,
    },
}

/// The ensured per-game shim bundle (§11.2).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShimRef {
    /// `$DATA/shims/<slug>-<rt8>.app`
    pub bundle: UnixPath,
    /// `<bundle>/Contents/MacOS/<slug>` (the loader clone).
    pub executable: UnixPath,
    /// `io.github.dsgallups.jmac.lib.<slug>`
    pub bundle_id: String,
}

/// The learned winner for a game build (§10.5): it becomes the first chain step (`Layer::Learned`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnedWinner {
    pub key: LearnKey,
    pub wins: u32,
}

/// What a learned result is keyed by.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnKey {
    pub game: GameId,
    pub fingerprint: BuildFingerprint,
    /// The runtime's archive digest.
    pub runtime: Digest,
    pub renderer: RendererId,
    pub vulkan_driver: Option<RendererId>,
    pub recipe_rev: Option<String>,
    /// The import digest of a renderer whose content can change under one id (today only
    /// `d3dmetal`: a 3.0 → 4.0b3 import must not keep the old winner). Left out while `None`, so
    /// older learned results and plans parse and hash as before (M4 contracts A5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer_digest: Option<Digest>,
}

/// Attempts so far in this launch's fallback loop (fed by `advance()`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackCursor {
    pub attempts: Vec<Attempt>,
    /// The one `ROSETTA_ADVERTISE_AVX=1` retry has been used.
    pub avx_retried: bool,
}

impl FallbackCursor {
    /// At most 3 attempts per launch; the planner never loops (§10.5).
    pub const MAX_ATTEMPTS: usize = 3;

    pub fn exhausted(&self) -> bool {
        self.attempts.len() >= Self::MAX_ATTEMPTS
    }
}

/// One attempt of the fallback loop.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    pub chosen: u8,
    pub renderer: RendererId,
    pub outcome: Outcome,
}

/// What `advance(&LaunchPlan, &Outcome)` decides.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Advance {
    /// Not a renderer-class outcome (or a success): no relaunch.
    Keep,
    /// Relaunch with chain step `chosen` (with a toast such as "DXMT failed to start; switched to
    /// DXVK").
    Next { chosen: u8 },
    /// `EXCEPTION_ILLEGAL_INSTRUCTION`: retry once with `ROSETTA_ADVERTISE_AVX=1`.
    RetryWithAvx,
    /// DRM signature: reroute to the Steam prefix and migrate saves.
    RerouteToSteam,
    /// Chain or attempts exhausted: "Needs attention".
    Exhausted,
}

/// Why no plan could be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PlanError {
    #[error("no viable renderer for {}: {} candidates rejected", .api.as_str(), .rejected.len())]
    NoViableRenderer {
        api: GfxApi,
        rejected: Vec<Rejection>,
    },
    #[error("artifact {0} is neither installed nor installable")]
    ArtifactMissing(ArtifactId),
    /// The route's runtime is in the catalog and installable on this Mac, but not installed: the
    /// launch installs it (`prefix::ensure_runtime`) and plans again, showing
    /// `NoticeCode::InstallingRuntime` (contracts A8). WP-4.1's route rule emits it.
    #[error("runtime {0} is not installed yet")]
    RuntimeNotInstalled(ArtifactId),
    #[error("prefix {prefix} uses {prefix_sync:?} sync, the plan needs {wanted:?}")]
    SyncConflict {
        prefix: PrefixId,
        prefix_sync: SyncMode,
        wanted: SyncMode,
    },
    #[error("{artifact} needs macOS {needed}, this Mac runs {host}")]
    MacosTooOld {
        artifact: ArtifactId,
        needed: MacVersion,
        host: MacVersion,
    },
    #[error("lane {wanted} conflicts with the fixed lane {fixed}")]
    LaneConflict { wanted: LaneId, fixed: LaneId },
    #[error("this launch needs a prefix and none was given")]
    PrefixMissing,
}

impl From<PlanError> for crate::CoreError {
    fn from(e: PlanError) -> crate::CoreError {
        use crate::ErrorKind;
        let kind = match &e {
            PlanError::NoViableRenderer { .. } | PlanError::MacosTooOld { .. } => {
                ErrorKind::Unsupported
            }
            PlanError::ArtifactMissing(_)
            | PlanError::RuntimeNotInstalled(_)
            | PlanError::PrefixMissing => ErrorKind::NotFound,
            PlanError::SyncConflict { .. } | PlanError::LaneConflict { .. } => ErrorKind::Conflict,
        };
        crate::CoreError::new(kind, e.to_string()).with_source(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wine_debug_values() {
        assert_eq!(WineDebug::Quiet.value(), "-all");
        assert_eq!(WineDebug::Probation.value(), "err+all,fixme-all");
        assert_eq!(
            WineDebug::Diagnostics { loaddll: false }.value(),
            "err+all,fixme-all,+coreaudio"
        );
        assert_eq!(
            WineDebug::Diagnostics { loaddll: true }.value(),
            "err+all,fixme-all,+coreaudio,+loaddll"
        );
    }

    /// Only a diagnostics run turns on winecoreaudio's channel (`coreaudio` in its
    /// `winecoreaudio.so`); probation and quiet runs do not.
    #[test]
    fn only_diagnostics_logs_winecoreaudio() {
        let channels = |d: WineDebug| -> Vec<&'static str> { d.value().split(',').collect() };
        for quiet in [WineDebug::Quiet, WineDebug::Probation] {
            assert!(
                !quiet.value().contains("coreaudio"),
                "{quiet:?} logs no coreaudio: {}",
                quiet.value()
            );
        }
        for loaddll in [false, true] {
            let d = WineDebug::Diagnostics { loaddll };
            assert!(channels(d).contains(&"+coreaudio"), "{d:?}: {}", d.value());
            assert_eq!(channels(d).contains(&"+loaddll"), loaddll, "{}", d.value());
            assert!(
                d.value().starts_with(WineDebug::Probation.value()),
                "diagnostics escalate probation's levels: {}",
                d.value()
            );
        }
    }

    #[test]
    fn cursor_bounds_attempts() {
        let mut c = FallbackCursor::default();
        for i in 0..3u8 {
            assert!(!c.exhausted());
            c.attempts.push(Attempt {
                chosen: i,
                renderer: RendererId::new("dxmt-0.80").unwrap(),
                outcome: Outcome::NoWindow,
            });
        }
        assert!(c.exhausted());
    }

    #[test]
    fn plan_errors_map_to_kinds() {
        let e: crate::CoreError = PlanError::PrefixMissing.into();
        assert_eq!(e.kind, crate::ErrorKind::NotFound);
        // A8: maps like `ArtifactMissing`.
        let id = ArtifactId::new("runtime/dappermint-11.0").unwrap();
        let e: crate::CoreError = PlanError::RuntimeNotInstalled(id.clone()).into();
        assert_eq!(e.kind, crate::ErrorKind::NotFound);
        assert_eq!(
            e.message,
            "runtime runtime/dappermint-11.0 is not installed yet"
        );
        let missing: crate::CoreError = PlanError::ArtifactMissing(id).into();
        assert_eq!(missing.kind, e.kind);
        let e: crate::CoreError = PlanError::NoViableRenderer {
            api: GfxApi::D3d12,
            rejected: vec![],
        }
        .into();
        assert_eq!(e.kind, crate::ErrorKind::Unsupported);
        assert_eq!(
            e.message,
            "no viable renderer for d3d12: 0 candidates rejected"
        );
    }
}
