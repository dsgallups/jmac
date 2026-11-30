//! Layered configuration with provenance: the output of `wtm-compat::resolve()` (ARCHITECTURE §4
//! `config.rs`, §14).
//!
//! Every effective value knows the layer and the file/key it came from, so `wintomac game explain`
//! and the UI's "Why?" view can render it.

use crate::{
    ArtifactId, Deadlines, DllOverride, DrivePolicyPref, FileEdit, GfxApi, IssueFlag, LaneId,
    Millis, RegOp, RendererId, SteamLaunch, SyncMode, UserDirPolicy,
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;

/// A configuration layer, lowest precedence first (§14, WP-1.6):
/// `Global < Lane < Engine < Recipe < Variant < Learned < User`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Layer {
    Global,
    Lane,
    /// An engine profile (`recipes/engines/<engine>.toml`).
    Engine(String),
    Recipe {
        id: String,
        rev: String,
    },
    /// The index of a matching `[[variant]]` in the recipe.
    Variant(u16),
    /// The learned winner from the local store (§10.5).
    Learned,
    User,
}

impl Layer {
    /// Precedence rank: a higher rank wins.
    pub fn rank(&self) -> u8 {
        match self {
            Layer::Global => 0,
            Layer::Lane => 1,
            Layer::Engine(_) => 2,
            Layer::Recipe { .. } => 3,
            Layer::Variant(_) => 4,
            Layer::Learned => 5,
            Layer::User => 6,
        }
    }

    /// The CLI value of `layer=` (`game explain`): `global`, `lane`, `engine:<id>`,
    /// `recipe:<id>@<rev>`, `variant:<n>`, `learned`, `user`.
    pub fn key(&self) -> String {
        self.to_string()
    }

    /// Orders by precedence, then by content, so sorting is total and deterministic.
    pub fn precedence_cmp(&self, other: &Layer) -> Ordering {
        self.rank()
            .cmp(&other.rank())
            .then_with(|| self.to_string().cmp(&other.to_string()))
    }
}

impl fmt::Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Layer::Global => f.write_str("global"),
            Layer::Lane => f.write_str("lane"),
            Layer::Engine(e) => write!(f, "engine:{e}"),
            Layer::Recipe { id, rev } => write!(f, "recipe:{id}@{rev}"),
            Layer::Variant(n) => write!(f, "variant:{n}"),
            Layer::Learned => f.write_str("learned"),
            Layer::User => f.write_str("user"),
        }
    }
}

/// Where a value was written: the file and the key path inside it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Origin {
    /// `recipes/steam/588430.toml`, `catalog/runtimes.toml`, `builtin`, `config.toml`, `learned`.
    pub file: String,
    /// `graphics.d3d11`, `runtime.sync`, …
    pub key: String,
}

impl Origin {
    pub fn new(file: impl Into<String>, key: impl Into<String>) -> Origin {
        Origin {
            file: file.into(),
            key: key.into(),
        }
    }

    /// For compiled-in defaults.
    pub fn builtin(key: impl Into<String>) -> Origin {
        Origin::new("builtin", key)
    }
}

/// A value with its layer and origin.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effective<T> {
    pub value: T,
    pub layer: Layer,
    pub origin: Origin,
}

impl<T> Effective<T> {
    pub fn new(value: T, layer: Layer, origin: Origin) -> Effective<T> {
        Effective {
            value,
            layer,
            origin,
        }
    }

    /// A compiled-in global default.
    pub fn global(value: T, key: &str) -> Effective<T> {
        Effective::new(value, Layer::Global, Origin::builtin(key))
    }

    /// Replaces `self` with `candidate` if the candidate's layer ranks at least as high (a later
    /// value from the same layer wins). This is the one merge rule `resolve()` applies per key.
    pub fn layer_over(&mut self, candidate: Effective<T>) {
        if candidate.layer.rank() >= self.layer.rank() {
            *self = candidate;
        }
    }
}

impl<T> Effective<Option<T>> {
    /// An optional seam nobody set: `None` at the global layer, so no prefix op is emitted.
    pub fn unset(key: &str) -> Effective<Option<T>> {
        Effective::global(None, key)
    }

    /// Whether the value is `None`. Optional seams are left out of the serialised config while
    /// unset (M4 contracts field rule 1), so a plain launch's `inputs_hash` does not change.
    pub fn is_unset(&self) -> bool {
        self.value.is_none()
    }
}

/// The resolved configuration for one launch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectiveConfig {
    pub lane: Effective<LanePreference>,
    pub sync: Effective<SyncMode>,
    pub graphics: GraphicsPrefs,
    pub native_feel: NativeFeel,
    pub env: Vec<Effective<EnvSetting>>,
    pub dll_overrides: Vec<Effective<DllOverride>>,
    pub registry: Vec<Effective<RegOp>>,
    pub files: Vec<Effective<FileEdit>>,
    /// Allowlisted, macOS-tested winetricks verbs.
    pub winetricks: Effective<Vec<String>>,
    pub launch: Effective<LaunchArgs>,
    pub needs_steam_client: Effective<bool>,
    pub drives: Effective<DrivePolicyPref>,
    pub user_dirs: Effective<UserDirPolicy>,
    pub deadlines: Effective<Deadlines>,
    /// `steam.launch = "direct" | "applaunch"` (§12.2 step 10).
    pub steam_launch: Effective<SteamLaunch>,
    /// `export.launch = "exec" | "spawn"` (§15.6 step 4).
    pub export_launch: Effective<ExportLaunch>,
    pub known_issues: Vec<IssueFlag>,
    pub tested: Vec<TestRecord>,
    /// The recipe that matched, as `<id>@<rev>` (`wtm_compat::RecipeRef::rev_key()`), whether or
    /// not it set a value; `None` when no recipe matched. `resolve()` fills it, and the planner
    /// takes `PlanProvenance.recipe_rev`/`LearnKey.recipe_rev` from it (falling back to the
    /// first recipe-layer value for a config built by hand). Omitted from JSON when `None`, so a
    /// config without a recipe serialises, and hashes, as before (CCR WP-1.6 item 5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<String>,
}

impl EffectiveConfig {
    /// The compiled-in global defaults (layer `Global`, origin `builtin`). `resolve()` starts from
    /// this; tests and fakes use it as a neutral config.
    pub fn builtin_defaults() -> EffectiveConfig {
        let mut chains = BTreeMap::new();
        // The default D3D9 chain from §14 ("per-API chains use catalog renderer ids"), GL first
        // since CCR-0R.2-2.
        if let (Ok(gl), Ok(vk)) = (RendererId::new("wined3d-gl"), RendererId::new("wined3d-vk")) {
            chains.insert(
                GfxApi::D3d9,
                Effective::global(vec![gl, vk], "graphics.d3d9"),
            );
        }
        EffectiveConfig {
            lane: Effective::global(LanePreference::default(), "runtime.lane"),
            sync: Effective::global(SyncMode::Msync, "runtime.sync"),
            graphics: GraphicsPrefs {
                chains,
                api_switch: Effective::global(Vec::new(), "graphics.api_switch"),
                vulkan_driver: Effective::global(
                    VulkanDriverPref::Moltenvk,
                    "graphics.vulkan_driver",
                ),
                vendor_override: Effective::global(None, "graphics.vendor_override"),
                max_fps: Effective::global(None, "graphics.max_fps"),
                metalfx: Effective::global(false, "graphics.metalfx_spatial"),
                experimental_ok: Effective::global(false, "graphics.experimental_ok"),
            },
            native_feel: NativeFeel {
                retina: Effective::global(false, "runtime.retina"),
                log_pixels: Effective::global(96, "runtime.dpi"),
                option_is_alt: Effective::global(true, "input.option_is_alt"),
                command_is_ctrl: Effective::global(false, "input.command_is_ctrl"),
                advertise_avx: Effective::global(false, "runtime.advertise_avx"),
                hud: Effective::global(false, "graphics.hud"),
                cursor_clipping: unset_cursor_clipping(),
                capture_displays: unset_capture_displays(),
                keep_desktop_resolution: unset_keep_desktop_resolution(),
                hdr: unset_hdr(),
                avoid_notch: unset_avoid_notch(),
            },
            env: Vec::new(),
            dll_overrides: Vec::new(),
            registry: Vec::new(),
            files: Vec::new(),
            winetricks: Effective::global(Vec::new(), "winetricks.verbs"),
            launch: Effective::global(LaunchArgs::default(), "launch"),
            needs_steam_client: Effective::global(false, "runtime.needs_steam_client"),
            drives: Effective::global(DrivePolicyPref::Scoped, "runtime.drives"),
            user_dirs: Effective::global(UserDirPolicy::RealDirs, "runtime.user_dirs"),
            deadlines: Effective::global(Deadlines::default(), "launch.deadlines"),
            steam_launch: Effective::global(SteamLaunch::Direct, "steam.launch"),
            export_launch: Effective::global(ExportLaunch::Exec, "export.launch"),
            known_issues: Vec::new(),
            tested: Vec::new(),
            recipe: None,
        }
    }
}

/// `runtime.lane` and an optional runtime pin.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanePreference {
    pub lane: LaneId,
    /// Pin a specific runtime build (only for known regressions).
    pub runtime: Option<ArtifactId>,
}

impl Default for LanePreference {
    fn default() -> LanePreference {
        LanePreference {
            lane: LaneId::cx(),
            runtime: None,
        }
    }
}

/// Graphics preferences, each value with its own layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphicsPrefs {
    /// Per-API renderer chains (catalog renderer ids, first viable wins).
    pub chains: BTreeMap<GfxApi, Effective<Vec<RendererId>>>,
    /// Engine switch arguments for the "engine DX11 switch" step (`-dx11`, `-force-d3d11`).
    pub api_switch: Effective<Vec<String>>,
    pub vulkan_driver: Effective<VulkanDriverPref>,
    /// Adapter identity override (identity varies by backend [M S02]).
    pub vendor_override: Effective<Option<VendorOverride>>,
    /// Backend-native frame cap, a divisor of the refresh rate (§11.4).
    pub max_fps: Effective<Option<u32>>,
    /// MetalFX spatial upscaling (DXMT) / DLSS→MetalFX (D3DMetal).
    pub metalfx: Effective<bool>,
    /// Allow experimental-tier renderers (§10.4).
    pub experimental_ok: Effective<bool>,
}

/// `graphics.vulkan_driver`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VulkanDriverPref {
    Moltenvk,
    MoltenvkFork,
    Kosmickrisp,
}

/// A GPU identity override (`dxgi.customVendorId` and friends), as hex strings (`10de`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorOverride {
    pub vendor_id: String,
    pub device_id: Option<String>,
}

/// Native-feel settings (§11.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeFeel {
    /// `RetinaMode=y` in the Mac Driver key.
    pub retina: Effective<bool>,
    /// `LogPixels` (96, or 192 with Retina).
    pub log_pixels: Effective<u32>,
    /// `Left/RightOptionIsAlt`.
    pub option_is_alt: Effective<bool>,
    /// `Left/RightCommandIsCtrl`.
    pub command_is_ctrl: Effective<bool>,
    /// `ROSETTA_ADVERTISE_AVX=1`.
    pub advertise_avx: Effective<bool>,
    /// Metal performance overlay.
    pub hud: Effective<bool>,
    /// Mac Driver `UseConfinementCursorClipping` (recipe key `input.cursor_clipping`; WP-4.1
    /// plans its op when `Some`). The M4 seams below are each `None` by default (no op emitted)
    /// and left out of the serialised config while `None` (M4 contracts A3, field rule 1).
    #[serde(
        default = "unset_cursor_clipping",
        skip_serializing_if = "Effective::is_unset"
    )]
    pub cursor_clipping: Effective<Option<bool>>,
    /// Mac Driver `CaptureDisplaysForFullscreen`. Model-only until a WP plans its op: no recipe
    /// key, DTO field, explain key or UI toggle yet (WP-4.2's experiments decide its default).
    #[serde(
        default = "unset_capture_displays",
        skip_serializing_if = "Effective::is_unset"
    )]
    pub capture_displays: Effective<Option<bool>>,
    /// Keep the desktop resolution in fullscreen. Model-only, like `capture_displays`.
    #[serde(
        default = "unset_keep_desktop_resolution",
        skip_serializing_if = "Effective::is_unset"
    )]
    pub keep_desktop_resolution: Effective<Option<bool>>,
    /// HDR output. Model-only, like `capture_displays`.
    #[serde(default = "unset_hdr", skip_serializing_if = "Effective::is_unset")]
    pub hdr: Effective<Option<bool>>,
    /// Keep the game's window out of the notch area. Model-only, like `capture_displays`.
    #[serde(
        default = "unset_avoid_notch",
        skip_serializing_if = "Effective::is_unset"
    )]
    pub avoid_notch: Effective<Option<bool>>,
}

fn unset_cursor_clipping() -> Effective<Option<bool>> {
    Effective::unset("input.cursor_clipping")
}

fn unset_capture_displays() -> Effective<Option<bool>> {
    Effective::unset("native_feel.capture_displays")
}

fn unset_keep_desktop_resolution() -> Effective<Option<bool>> {
    Effective::unset("native_feel.keep_desktop_resolution")
}

fn unset_hdr() -> Effective<Option<bool>> {
    Effective::unset("native_feel.hdr")
}

fn unset_avoid_notch() -> Effective<Option<bool>> {
    Effective::unset("native_feel.avoid_notch")
}

/// One environment setting from config: set a value, or unset (`env_unset`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvSetting {
    pub key: String,
    /// `None` removes the key.
    pub value: Option<String>,
}

/// Launch arguments (`[launch]` in a recipe, plus the user's arguments).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchArgs {
    #[serde(default)]
    pub args: Vec<String>,
    /// Skip broken launchers: `Launcher.exe` → `Game.exe` (case-insensitive file names).
    #[serde(default)]
    pub replace_exe: BTreeMap<String, String>,
    /// Relative to the install root.
    pub working_dir: Option<String>,
    /// `launch.first_window_timeout_s`, already in milliseconds.
    pub first_window_timeout: Option<Millis>,
}

/// `export.launch`: how an export stub starts the loader (§15.6 step 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExportLaunch {
    /// Wait for Game Mode identification, then `exec()` the loader.
    Exec,
    /// The spawn-embedded fallback.
    Spawn,
}

/// A `[[tested]]` row of a recipe (§14 "Staleness").
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestRecord {
    /// `YYYY-MM-DD`.
    pub date: String,
    pub wintomac: String,
    /// The lane build (`sikarugir-11.0_1`).
    pub wine: String,
    /// The renderer id (`dxmt-0.80`).
    pub backend: String,
    pub macos: String,
    pub hw: String,
    pub rating: Rating,
    pub fps_median: Option<u32>,
    pub fps_p1_low: Option<u32>,
}

/// The ProtonDB-style rating scale, plus `untested`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Rating {
    Platinum,
    Gold,
    Silver,
    Bronze,
    Borked,
    Untested,
}

impl Rating {
    /// The CLI value of `rating=`.
    pub fn key(self) -> &'static str {
        match self {
            Rating::Platinum => "platinum",
            Rating::Gold => "gold",
            Rating::Silver => "silver",
            Rating::Bronze => "bronze",
            Rating::Borked => "borked",
            Rating::Untested => "untested",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_is_global_to_user() {
        let order = [
            Layer::Global,
            Layer::Lane,
            Layer::Engine("unity".into()),
            Layer::Recipe {
                id: "fallout-shelter".into(),
                rev: "3".into(),
            },
            Layer::Variant(0),
            Layer::Learned,
            Layer::User,
        ];
        for w in order.windows(2) {
            assert!(w[0].rank() < w[1].rank(), "{} < {}", w[0], w[1]);
            assert_eq!(w[0].precedence_cmp(&w[1]), Ordering::Less);
        }
        assert_eq!(order[3].key(), "recipe:fallout-shelter@3");
        assert_eq!(order[2].key(), "engine:unity");
    }

    #[test]
    fn layer_over_keeps_the_higher_layer() {
        let mut v = Effective::global(1, "k");
        v.layer_over(Effective::new(
            2,
            Layer::User,
            Origin::new("config.toml", "k"),
        ));
        v.layer_over(Effective::new(
            3,
            Layer::Recipe {
                id: "r".into(),
                rev: "1".into(),
            },
            Origin::new("r.toml", "k"),
        ));
        assert_eq!(v.value, 2, "a recipe never masks the user's value");
        v.layer_over(Effective::new(
            4,
            Layer::User,
            Origin::new("config.toml", "k"),
        ));
        assert_eq!(v.value, 4, "a later value from the same layer wins");
    }

    #[test]
    fn native_feel_seams_are_unset_and_left_out() {
        let c = EffectiveConfig::builtin_defaults();
        let nf = &c.native_feel;
        for seam in [
            &nf.cursor_clipping,
            &nf.capture_displays,
            &nf.keep_desktop_resolution,
            &nf.hdr,
            &nf.avoid_notch,
        ] {
            assert!(seam.is_unset());
            assert_eq!(seam.layer, Layer::Global);
        }
        assert_eq!(nf.cursor_clipping.origin.key, "input.cursor_clipping");
        let json = serde_json::to_value(nf).unwrap();
        let mut keys: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "advertise_avx",
                "command_is_ctrl",
                "hud",
                "log_pixels",
                "option_is_alt",
                "retina"
            ],
            "unset seams are not serialised (field rule 1)"
        );
        let back: NativeFeel = serde_json::from_value(json).unwrap();
        assert_eq!(
            &back, nf,
            "an older file without the seams parses to the defaults"
        );
        let mut set = nf.clone();
        set.cursor_clipping.layer_over(Effective::new(
            Some(false),
            Layer::User,
            Origin::new("overrides.toml", "input.cursor_clipping"),
        ));
        let json = serde_json::to_value(&set).unwrap();
        assert_eq!(json["cursor_clipping"]["value"], serde_json::json!(false));
        assert_eq!(serde_json::from_value::<NativeFeel>(json).unwrap(), set);
    }

    #[test]
    fn defaults_are_all_global() {
        let c = EffectiveConfig::builtin_defaults();
        assert_eq!(c.sync.value, SyncMode::Msync);
        assert_eq!(c.drives.value, DrivePolicyPref::Scoped);
        assert_eq!(
            c.graphics.chains[&GfxApi::D3d9].value[0].as_str(),
            "wined3d-gl"
        );
        assert!(c.graphics.chains.values().all(|e| e.layer == Layer::Global));
    }
}
