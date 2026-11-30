//! The recipe file format as TOML (ARCHITECTURE §14; research 05 §3 is canonical, with the spike
//! deltas of §14 applied). These are the raw shapes: every table is `deny_unknown_fields`, values
//! that need a better message than serde's stay strings here and are checked in
//! [`crate::overlay`] and [`crate::recipe`], which collect every problem of a file instead of
//! stopping at the first.
//!
//! Files, relative to `recipes/`:
//! - `global.toml`: the `Global` layer ([`GlobalFile`]);
//! - `engines/<engine>.toml`: engine profiles ([`EngineFile`]), matched by `ApiProfile.engine`;
//! - `steam/<appid>.toml` and `other/<slug>.toml`: per-game recipes ([`RecipeFile`]), and the
//!   Steam client's recipe (`other/steam-client.toml`, `match.steam_client = true`).
//!
//! Every file is CC0-1.0 and declares `schema = 1`.

use serde::Deserialize;
use std::collections::BTreeMap;

/// The schema every recipe file declares (`schema = 1`).
pub const SCHEMA: u32 = 1;

/// The licence every recipe file declares (research 05 §3 rule 5).
pub const LICENSE: &str = "CC0-1.0";

/// Declares a struct with its own fields followed by the settings sections every layer shares
/// (serde's `flatten` cannot be combined with `deny_unknown_fields`, so the sections are spelled
/// into each file type instead), plus `settings()` to take them out.
macro_rules! with_settings {
    (
        $(#[$m:meta])*
        pub struct $name:ident {
            $( $(#[$fm:meta])* pub $f:ident : $t:ty, )*
        }
    ) => {
        $(#[$m])*
        #[derive(Debug, Clone, Default, PartialEq, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $( $(#[$fm])* pub $f: $t, )*
            /// `[runtime]`: lane, sync, native-feel and Wine knobs.
            #[serde(default)]
            pub runtime: Option<RuntimeSection>,
            /// `[graphics]`: per-API renderer chains (catalog renderer ids) and renderer knobs.
            #[serde(default)]
            pub graphics: Option<GraphicsSection>,
            /// `[input]`: the Mac Driver's modifier keys.
            #[serde(default)]
            pub input: Option<InputSection>,
            /// `[env]`: `KEY = "value"`, plus `env_unset = ["KEY", …]`.
            #[serde(default)]
            pub env: Option<BTreeMap<String, EnvValue>>,
            /// `[dll_overrides]`: `name = "native,builtin" | "n,b" | "builtin" | … | "disabled"`.
            #[serde(default)]
            pub dll_overrides: Option<BTreeMap<String, String>>,
            /// `[[registry]]` rows.
            #[serde(default)]
            pub registry: Vec<RegistryRow>,
            /// `[[file_edit]]` rows (protonfixes' `set_ini_options`/`set_xml_options`).
            #[serde(default)]
            pub file_edit: Vec<FileEditRow>,
            /// `[winetricks] verbs = […]`: allowlisted, macOS-tested verbs only.
            #[serde(default)]
            pub winetricks: Option<WinetricksSection>,
            /// `[launch]`.
            #[serde(default)]
            pub launch: Option<LaunchSection>,
            /// `[steam] launch = "direct" | "applaunch"`.
            #[serde(default)]
            pub steam: Option<SteamSection>,
            /// `[export] launch = "exec" | "spawn"`.
            #[serde(default)]
            pub export: Option<ExportSection>,
        }

        impl $name {
            /// The settings sections of this file (or variant).
            pub fn settings(&self) -> Settings {
                Settings {
                    runtime: self.runtime.clone(),
                    graphics: self.graphics.clone(),
                    input: self.input.clone(),
                    env: self.env.clone(),
                    dll_overrides: self.dll_overrides.clone(),
                    registry: self.registry.clone(),
                    file_edit: self.file_edit.clone(),
                    winetricks: self.winetricks.clone(),
                    launch: self.launch.clone(),
                    steam: self.steam.clone(),
                    export: self.export.clone(),
                }
            }
        }
    };
}

with_settings! {
    /// The settings sections alone: what every layer may set. Also the format of a user or learned
    /// layer written as TOML.
    pub struct Settings {}
}

with_settings! {
    /// `recipes/global.toml`: the `Global` layer. It mirrors `EffectiveConfig::builtin_defaults()`
    /// (a test keeps them equal) and sets no renderer chain: a `Global` chain *is* the selection
    /// table (`catalog/selection.toml`).
    pub struct GlobalFile {
        pub schema: u32,
        pub license: String,
    }
}

with_settings! {
    /// `recipes/engines/<engine>.toml`: an engine profile (`Layer::Engine`), matched by
    /// `ApiProfile.engine`.
    pub struct EngineFile {
        pub schema: u32,
        /// The engine id the scan reports (`unity`, `unreal4`, …); equals the file stem.
        pub engine: String,
        pub title: String,
        pub license: String,
        /// Bumped on every behavioural change.
        pub rev: u32,
    }
}

with_settings! {
    /// `recipes/steam/<appid>.toml` or `recipes/other/<slug>.toml`: one game's recipe
    /// (`Layer::Recipe`).
    pub struct RecipeFile {
        pub schema: u32,
        /// Kebab-case, unique across `recipes/` (`fallout-shelter`).
        pub id: String,
        pub title: String,
        pub license: String,
        /// The recipe revision, bumped on every behavioural change: `Layer::Recipe { rev }`, and so
        /// `LearnKey.recipe_rev` (a new revision outranks a winner learned under the old one).
        pub rev: u32,
        /// A draft (`draft = true`, U4): an imported recipe that no run on macOS has tested yet.
        /// It is linted like any recipe and compiled in, but it changes nothing: it feeds no
        /// resolve layer and no launch (`RecipeDb::find` never returns it). A draft is promoted by
        /// deleting this line when its first `[[tested]]` row is added (`recipes/README.md`).
        #[serde(default)]
        pub draft: bool,
        /// The displayed rating (`platinum|gold|silver|bronze|borked|untested`); defaults to
        /// `untested`. `[[tested]]` rows record the runs behind it.
        #[serde(default)]
        pub rating: Option<String>,
        /// `[match]`: which games (and builds) the recipe applies to.
        #[serde(rename = "match")]
        pub matcher: MatchSection,
        /// `[[variant]]`: conditional overlays (`Layer::Variant(index)`), applied in file order.
        #[serde(default)]
        pub variant: Vec<VariantFile>,
        #[serde(default)]
        pub known_issues: Option<KnownIssuesSection>,
        #[serde(default)]
        pub tested: Vec<TestedRow>,
        #[serde(default)]
        pub sources: Option<SourcesSection>,
    }
}

with_settings! {
    /// One `[[variant]]`: `when` plus the settings it overlays.
    pub struct VariantFile {
        pub when: WhenSection,
    }
}

/// `[runtime]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeSection {
    /// `cx` | `upstream` (DXMT, D3DMetal and msync need `cx`).
    pub lane: Option<String>,
    /// Pin a runtime build (`runtime/sikarugir-11.0_1`), only for known regressions.
    pub pin: Option<String>,
    /// `msync` | `server`. `esync` exists on no lane (see `graphics.d3dmetal.esync_hint`).
    pub sync: Option<String>,
    /// `RetinaMode=y` (and `LogPixels` 192 unless `dpi` is set).
    pub retina: Option<bool>,
    /// `LogPixels`.
    pub dpi: Option<u32>,
    /// `ROSETTA_ADVERTISE_AVX=1`.
    pub advertise_avx: Option<bool>,
    /// Run the Windows Steam client in the prefix (Steamworks DRM).
    pub needs_steam_client: Option<bool>,
    /// `scoped` (no `z:`) | `open` (`z:` → `/`).
    pub drives: Option<String>,
    /// `[]` = real folders in the prefix; otherwise the folders linked into the Mac's home
    /// (`desktop`, `documents`, `downloads`, `music`, `pictures`, `videos`).
    pub user_dirs: Option<Vec<String>>,
    /// `HKCU\Software\Wine` `Version`: `winxp|winxp64|win7|win8|win81|win10|win11`.
    pub windows_version: Option<String>,
    /// `WINE_CPU_TOPOLOGY`, `<count>:<cpu>,<cpu>,…` (`4:0,1,2,3`).
    pub cpu_topology: Option<String>,
    /// `WINE_LARGE_ADDRESS_AWARE=1`.
    pub large_address_aware: Option<bool>,
}

/// `[graphics]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphicsSection {
    /// Per-API chains of catalog renderer ids, first viable wins. Above `Global` a chain is a
    /// head: the table's steps it does not name follow it.
    pub d3d12: Option<Vec<String>>,
    pub d3d11: Option<Vec<String>>,
    pub d3d10: Option<Vec<String>>,
    pub d3d9: Option<Vec<String>>,
    pub d3d8: Option<Vec<String>>,
    pub d3d7: Option<Vec<String>>,
    pub ddraw: Option<Vec<String>>,
    pub opengl: Option<Vec<String>>,
    pub vulkan: Option<Vec<String>>,
    /// The engine's own D3D11 switch (`-dx11`, `-force-d3d11`), for the D3D12 row's
    /// engine-switch step (§10.2).
    pub api_switch: Option<Vec<String>>,
    /// `moltenvk` | `moltenvk-fork` | `kosmickrisp`.
    pub vulkan_driver: Option<String>,
    /// The adapter identity (`dxgi.customVendorId` and friends): it varies by backend [M S02].
    pub vendor_override: Option<VendorOverrideRow>,
    /// Allow experimental-tier renderers that a chain names (never auto-picked).
    pub experimental_ok: Option<bool>,
    /// `DXMT_METALFX_SPATIAL_SWAPCHAIN=1` / `D3DM_ENABLE_METALFX=1`.
    pub metalfx_spatial: Option<bool>,
    /// Backend-native frame cap; `0` = no cap.
    pub max_fps: Option<u32>,
    /// The Metal performance overlay.
    pub hud: Option<bool>,
    /// `D3DM_SUPPORT_DXR=1`.
    pub dxr: Option<bool>,
    /// DXMT options (`d3d11.preferredMaxFrameRate = 60`), merged per option across layers and
    /// passed as `DXMT_CONFIG="k=v;…"`.
    pub dxmt_conf: Option<BTreeMap<String, ConfValue>>,
    /// `[graphics.d3dmetal]`.
    pub d3dmetal: Option<D3dMetalSection>,
}

/// `[graphics.d3dmetal]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct D3dMetalSection {
    /// D3DMetal changes behaviour when it sees `WINEESYNC=1` (Whisky sets it with msync). The
    /// D3DMetal renderer sets it (§11.3); `false` removes it for this game. Applies only when
    /// D3DMetal is the renderer.
    pub esync_hint: Option<bool>,
    /// D3DMetal's Metal 4 path, `D3DM_MTL4=1` (M4 contracts A4; `false` unsets it). Env sugar:
    /// `game explain` shows it as `env.D3DM_MTL4` with this key as its origin.
    pub mtl4: Option<bool>,
}

/// `graphics.vendor_override`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorOverrideRow {
    /// Four hex digits (`10de`).
    pub vendor_id: String,
    pub device_id: Option<String>,
}

/// A DXMT option value.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum ConfValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
}

impl ConfValue {
    /// The value as the option string spells it.
    pub fn render(&self) -> String {
        match self {
            ConfValue::Bool(b) => b.to_string(),
            ConfValue::Int(n) => n.to_string(),
            ConfValue::Float(x) => x.to_string(),
            ConfValue::Str(s) => s.clone(),
        }
    }
}

/// `[input]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSection {
    /// `Left/RightOptionIsAlt`.
    pub option_is_alt: Option<bool>,
    /// `Left/RightCommandIsCtrl`.
    pub command_is_ctrl: Option<bool>,
    /// The Mac Driver's `UseConfinementCursorClipping` (M4 contracts A3): confine the pointer to
    /// the window by clipping instead of warping it back. Unset by default: no op is planned.
    pub cursor_clipping: Option<bool>,
}

/// A value in `[env]`: a string, or (for `env_unset` only) a list of keys.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum EnvValue {
    Str(String),
    List(Vec<String>),
    /// Rejected with a message: environment values are strings.
    Other(toml::Value),
}

/// One `[[registry]]` row.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryRow {
    /// With its root: `HKCU\Software\Wine\Direct3D`, `HKLM\…`, `HKU\.Default\…` (long root names
    /// work too).
    pub key: String,
    /// The value name; empty = the key's default value.
    #[serde(default)]
    pub name: String,
    /// `sz|expand_sz|multi_sz|dword|qword|binary|delete`.
    #[serde(rename = "type")]
    pub kind: String,
    /// A string (`sz`, `expand_sz`; decimal or `0x` hex for `dword`/`qword`; hex bytes for
    /// `binary`), an integer (`dword`, `qword`) or a list of strings (`multi_sz`); absent for
    /// `delete`.
    pub value: Option<toml::Value>,
}

/// One `[[file_edit]]` row.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEditRow {
    /// `%USERPROFILE%/…` or `C:/…`, resolved inside the prefix.
    pub path: String,
    /// `ini` | `xml`.
    pub format: String,
    pub section: Option<String>,
    pub key: String,
    /// Absent deletes the key.
    pub value: Option<String>,
}

/// `[winetricks]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinetricksSection {
    pub verbs: Vec<String>,
}

/// `[launch]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchSection {
    pub args: Option<Vec<String>>,
    /// Skip broken launchers: `"Launcher.exe" = "Game.exe"` (case-insensitive file names).
    pub replace_exe: Option<BTreeMap<String, String>>,
    /// Relative to the install root.
    pub working_dir: Option<String>,
    /// No window by then → `NoWindow` (default 60 s).
    pub first_window_timeout_s: Option<u32>,
}

/// `[steam]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamSection {
    /// `direct` | `applaunch`.
    pub launch: Option<String>,
}

/// `[export]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportSection {
    /// `exec` | `spawn`.
    pub launch: Option<String>,
}

/// `[match]`. A recipe names at least one identity (a store id, an exe name or
/// `steam_client`); the pins (`exe_sha256`, `pe_stamp`, `steam_buildid`) narrow it to builds.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchSection {
    #[serde(default)]
    pub steam_appids: Vec<u32>,
    /// Case-insensitive, relative to the install dir; a bare file name matches the entry exe's
    /// file name anywhere.
    #[serde(default)]
    pub exe: Vec<String>,
    /// Pin to builds: the entry exe's sha256.
    #[serde(default)]
    pub exe_sha256: Vec<String>,
    /// Pin to builds: the entry exe's `TimeDateStamp` + `SizeOfImage`.
    #[serde(default)]
    pub pe_stamp: Vec<PeStampRow>,
    /// Pin to a Steam build range.
    #[serde(default)]
    pub steam_buildid: Option<RangeRow>,
    #[serde(default)]
    pub gog_ids: Vec<String>,
    #[serde(default)]
    pub epic_ids: Vec<String>,
    #[serde(default)]
    pub umu_id: Option<String>,
    /// The Windows Steam client's own recipe (§12.2: "a recipe like any other").
    #[serde(default)]
    pub steam_client: bool,
}

/// A `pe_stamp` pin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeStampRow {
    pub time_date_stamp: u32,
    pub size_of_image: u32,
}

/// An inclusive integer range; either end may be open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RangeRow {
    pub min: Option<u32>,
    pub max: Option<u32>,
}

/// A macOS version range (`"26.0"`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionRangeRow {
    pub min: Option<String>,
    pub max: Option<String>,
}

/// One value or a list of them (`renderer = "dxmt-0.80"` or `renderer = ["dxmt-0.80", …]`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    pub fn items(&self) -> Vec<String> {
        match self {
            OneOrMany::One(s) => vec![s.clone()],
            OneOrMany::Many(v) => v.clone(),
        }
    }
}

/// `when = { … }` of a `[[variant]]`: every condition given must hold (within a list, any item).
/// A condition on a fact the resolver was not given does not hold.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhenSection {
    /// The chosen renderer (catalog id). Known only after planning: the composer resolves again
    /// with the chosen renderer (`Facts::renderer`).
    pub renderer: Option<OneOrMany>,
    pub lane: Option<OneOrMany>,
    /// The runtime build (`runtime/sikarugir-11.0_1`).
    pub runtime: Option<OneOrMany>,
    /// The graphics API the launch renders (`d3d11`, `opengl`, …).
    pub api: Option<OneOrMany>,
    /// `x86` | `x64`.
    pub bitness: Option<String>,
    pub macos: Option<VersionRangeRow>,
    pub steam_buildid: Option<RangeRow>,
    pub exe_sha256: Option<Vec<String>>,
    /// An exported `.app` (`true`) or a library launch (`false`).
    pub export: Option<bool>,
}

/// `[known_issues]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownIssuesSection {
    /// The controlled vocabulary of research 05 §3 plus `needs-launcher:<launcher id>`.
    #[serde(default)]
    pub flags: Vec<String>,
    pub notes: Option<String>,
}

/// One `[[tested]]` row.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestedRow {
    /// A TOML date (`2026-10-30`) or the same as a string.
    pub date: DateValue,
    pub wintomac: String,
    /// The lane build (`sikarugir-11.0_1`).
    pub wine: String,
    /// The renderer (`dxmt-0.80`).
    pub backend: String,
    pub macos: String,
    pub hw: String,
    /// `platinum|gold|silver|bronze|borked` (a tested row records a verdict).
    pub rating: String,
    pub fps_median: Option<u32>,
    pub fps_p1_low: Option<u32>,
}

/// A date written as a TOML date or a string.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum DateValue {
    Date(toml::value::Datetime),
    Str(String),
}

impl DateValue {
    /// The text form (`2026-10-30`).
    pub fn text(&self) -> String {
        match self {
            DateValue::Date(d) => d.to_string(),
            DateValue::Str(s) => s.clone(),
        }
    }
}

/// `[sources]`: where the recipe's knowledge comes from.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcesSection {
    /// `https://www.protondb.com/app/<appid>`.
    pub protondb: Option<String>,
    /// `gamefixes-steam/<id>.py@<commit>` when imported (WP-4.3).
    pub protonfixes: Option<String>,
    pub pcgamingwiki: Option<String>,
    /// A licence notice kept with imported content (protonfixes' BSD-2).
    pub notice: Option<String>,
}
