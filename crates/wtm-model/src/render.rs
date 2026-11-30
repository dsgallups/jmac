//! Renderers and how they are installed into a launch (ARCHITECTURE §4 `render.rs`, §8.3, §10).
//!
//! Data-less variants of internally tagged catalog enums are written `Variant {}` rather than
//! `Variant`: serde ignores extra keys on a unit variant even with `deny_unknown_fields`, so
//! `{ kind = "env-only", dirr = "x" }` would load silently.

use crate::{
    ArtifactRef, Bitness, CpuArch, CxVar, Digest, DllName, EnvQuirk, GfxApi, LaneCaps, LaneId,
    RelPath, RendererId, SeedFile, SignatureId, UnixPath,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A renderer as the catalog describes it (`catalog::RendererEntry` with its artifact resolved).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RendererSpec {
    pub id: RendererId,
    pub kind: RendererKind,
    /// `None` for Wine builtins (wined3d, Wine vkd3d, Apple GL).
    pub artifact: Option<ArtifactRef>,
    pub apis: BTreeSet<GfxApi>,
    pub bitness: BTreeSet<Bitness>,
    pub pe_flavours: PeFlavours,
    /// The architecture of its Unix side, if it has one (KosmicKrisp is arm64-only).
    pub unix_arch: Option<CpuArch>,
    pub needs: LaneCapsReq,
    pub vulkan_driver: Option<VulkanDriverReq>,
    pub tier: Tier,
    /// The first rule whose `when` the lane satisfies decides the install strategy.
    pub strategies: Vec<StrategyRule>,
    pub env: Vec<EnvQuirk>,
    pub dll_overrides: DllOverrides,
    pub signatures: Vec<SignatureId>,
    /// For `VulkanDriver` renderers: the ICD JSON inside the artifact (`VK_DRIVER_FILES`).
    pub icd: Option<RelPath>,
}

impl RendererSpec {
    /// The install strategy for a lane, or `None` if no rule fits (a `Rejection`).
    pub fn strategy_for(&self, lane: &LaneId, caps: &LaneCaps) -> Option<&InstallStrategy> {
        self.strategies
            .iter()
            .find(|r| r.when.satisfied_by(lane, caps))
            .map(|r| &r.strategy)
    }
}

/// What sort of renderer this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum RendererKind {
    /// PE DLLs overlaid on Wine's (DXMT, DXVK, cnc-ddraw).
    Overlay,
    /// Part of Wine itself, selected by env or overrides (wined3d-VK/GL, Wine vkd3d, Apple GL).
    Builtin,
    /// A Wine GL module with a Unix side (WineMetalGL).
    GlModule,
    /// A Vulkan ICD paired with a renderer, never a chain head (MoltenVK, KosmicKrisp).
    VulkanDriver,
    /// The user's GPTK import (D3DMetal).
    Imported,
}

/// Stability tier (§10.2): experimental renderers are opt-in, user-fetched and never auto-picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Tier {
    Stable,
    Experimental,
    UserImported,
}

/// Which PE flavours an artifact (or its derived artifact) provides (§8.3): `builtin` DLLs carry
/// Wine's builtin stamp (for `EnvPrepend`/`AddOnlyPath`), `native` ones do not (for `PrefixLink`;
/// `wtm-prefix` refuses a stamped link target, CCR-0R.3-2).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeFlavours {
    pub builtin: Option<PeDirs>,
    pub native: Option<PeDirs>,
}

/// Where one flavour's DLLs sit inside the artifact.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeDirs {
    pub x64: Option<RelPath>,
    pub x86: Option<RelPath>,
    /// Set when this flavour is a derived artifact (`builtin-stamp`), produced by a deterministic
    /// transform of the verified archive.
    pub transform: Option<String>,
}

/// Lane requirements: every field that is set must hold. Used for a renderer's `needs` and for
/// the `when` of each strategy rule.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaneCapsReq {
    /// Allowed lanes; empty = any.
    #[serde(default)]
    pub lanes: Vec<LaneId>,
    pub msync: Option<bool>,
    /// The lane must offer this `WINEDLLPATH_*` prepend variable.
    pub cx_prepend: Option<CxVar>,
    pub macdrv_functions: Option<bool>,
    pub wow64_wined3d_stable: Option<bool>,
    pub self_contained: Option<bool>,
}

impl LaneCapsReq {
    pub fn satisfied_by(&self, lane: &LaneId, caps: &LaneCaps) -> bool {
        let eq = |want: Option<bool>, have: bool| want.is_none_or(|w| w == have);
        (self.lanes.is_empty() || self.lanes.contains(lane))
            && eq(self.msync, caps.msync)
            && self
                .cx_prepend
                .is_none_or(|v| caps.cx_prepend_vars.contains(&v))
            && eq(self.macdrv_functions, caps.macdrv_functions)
            && eq(self.wow64_wined3d_stable, caps.wow64_wined3d_stable)
            && eq(self.self_contained, caps.self_contained)
    }
}

/// The Vulkan drivers a renderer can run on, default first (`moltenvk-1.4.2`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VulkanDriverReq {
    pub candidates: Vec<RendererId>,
}

/// One install strategy and the lane caps it needs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrategyRule {
    #[serde(default)]
    pub when: LaneCapsReq,
    pub strategy: InstallStrategy,
}

/// How a renderer reaches the Wine loader (§2 "four renderer install strategies", §8.3).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum InstallStrategy {
    /// `WINEDLLPATH_<VAR>=<artifact>/<dir>` (Sikarugir's true prepend).
    EnvPrepend { var: CxVar, dir: RelPath },
    /// `WINEDLLPATH` for DLL names Wine does not ship (searched after `lib/wine`).
    AddOnlyPath { dir: RelPath },
    /// Symlinks into `system32`/`syswow64` plus `n,b` overrides; Wine's originals are displaced
    /// and restored byte-identical on revert (§9.2).
    PrefixLink {
        links: Vec<DllLinkSpec>,
        overrides: DllOverrides,
    },
    /// A clone of the runtime with mutations (D3DMetal on lanes without CX variables).
    RuntimeClone { mutations: Vec<RuntimeMutation> },
    /// Environment only (`WINE_D3D_CONFIG`, vkd3d, Apple GL).
    EnvOnly {},
}

/// A link the catalog declares: `name` for `arch`, pointing at `file` inside the artifact.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DllLinkSpec {
    pub name: DllName,
    pub arch: Bitness,
    pub file: RelPath,
    /// A config file the DLL reads beside itself, which the product writes there with the link
    /// (`PrefixOp::Seed`): cnc-ddraw's `ddraw.ini`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<LinkConfigSpec>,
}

/// The config file of a linked DLL (`DllLinkSpec::config`): the artifact's own copy `file`, with
/// `set` written into its `[section]`, goes beside the link under `file`'s name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkConfigSpec {
    /// The artifact's copy (`ddraw.ini`).
    pub file: RelPath,
    pub section: String,
    pub set: BTreeMap<String, String>,
}

impl DllLinkSpec {
    /// Resolves against the artifact's installed root.
    pub fn resolve(&self, artifact_root: &UnixPath, sha256: Option<Digest>) -> DllLink {
        DllLink {
            name: self.name.clone(),
            arch: self.arch,
            target: artifact_root.join(&self.file),
            target_sha256: sha256,
        }
    }

    /// The config file this link's DLL reads, beside the link (`drive_c/windows/syswow64/
    /// ddraw.ini` for cnc-ddraw's x86 `ddraw`), from the artifact at `artifact_root`.
    pub fn resolve_config(&self, artifact_root: &UnixPath) -> Option<SeedFile> {
        let c = self.config.as_ref()?;
        let name = c
            .file
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or(c.file.as_str());
        let path = RelPath::new(format!("{}/{name}", self.arch.system_dir())).ok()?;
        Some(SeedFile {
            path,
            template: artifact_root.join(&c.file),
            section: c.section.clone(),
            set: c.set.clone(),
        })
    }
}

/// A resolved link (`PrefixOp::Link`): `<system dir>/<name>.dll` → `target`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DllLink {
    pub name: DllName,
    pub arch: Bitness,
    pub target: UnixPath,
    /// Reconcile compares the target's sha256 too: a `wineboot -u` write-through leaves a healthy
    /// looking link over a rewritten store file (CCR-0R.3-2).
    pub target_sha256: Option<Digest>,
}

impl DllLink {
    /// The link's path inside the prefix (`drive_c/windows/system32/d3d11.dll`).
    pub fn link_path(&self) -> String {
        let name = self.name.as_str();
        let file = if name.contains('.') {
            name.to_owned()
        } else {
            format!("{name}.dll")
        };
        format!("{}/{file}", self.arch.system_dir())
    }
}

/// A change made to a runtime clone (`InstallStrategy::RuntimeClone`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RuntimeMutation {
    /// Symlink `dest` (inside the runtime tree) to `source` (inside the renderer artifact).
    Link { dest: RelPath, source: RelPath },
    /// Replace `dest` with a clone of `source`.
    Replace { dest: RelPath, source: RelPath },
}

/// A Wine DLL override mode, in `WINEDLLOVERRIDES` syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum OverrideMode {
    #[serde(rename = "n")]
    Native,
    #[serde(rename = "b")]
    Builtin,
    #[serde(rename = "n,b")]
    NativeBuiltin,
    #[serde(rename = "b,n")]
    BuiltinNative,
    #[serde(rename = "d")]
    Disabled,
}

impl OverrideMode {
    /// Parses a mode as `WINEDLLOVERRIDES` spells it; an empty mode disables, as in Wine.
    pub fn from_wine(s: &str) -> Option<OverrideMode> {
        Some(match s.trim() {
            "n" => OverrideMode::Native,
            "b" => OverrideMode::Builtin,
            "n,b" => OverrideMode::NativeBuiltin,
            "b,n" => OverrideMode::BuiltinNative,
            "d" | "" => OverrideMode::Disabled,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            OverrideMode::Native => "n",
            OverrideMode::Builtin => "b",
            OverrideMode::NativeBuiltin => "n,b",
            OverrideMode::BuiltinNative => "b,n",
            OverrideMode::Disabled => "d",
        }
    }
}

impl fmt::Display for OverrideMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A set of DLL overrides, one mode per name. In TOML: `dll_overrides = { d3d11 = "b" }`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DllOverrides(pub BTreeMap<DllName, OverrideMode>);

impl DllOverrides {
    /// The defaults every process gets: no menu builder, no WineDbg (WineDbg turns crashes into
    /// hangs [M S01 Q4/Q6, S02 §5]).
    pub fn base() -> DllOverrides {
        let mut m = BTreeMap::new();
        for name in ["winemenubuilder.exe", "winedbg.exe"] {
            if let Ok(n) = DllName::new(name) {
                m.insert(n, OverrideMode::Disabled);
            }
        }
        DllOverrides(m)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn insert(&mut self, name: DllName, mode: OverrideMode) {
        self.0.insert(name, mode);
    }

    /// Applies `other` on top (later wins).
    pub fn merge(&mut self, other: &DllOverrides) {
        for (k, v) in &other.0 {
            self.0.insert(k.clone(), *v);
        }
    }

    /// Parses `WINEDLLOVERRIDES` text (`d3d11,dxgi=b;winedbg.exe=d`, entries separated by `;`,
    /// names by `,`; a later entry for the same name wins). Returns the offending entry on error.
    pub fn parse_wine_string(s: &str) -> Result<DllOverrides, String> {
        let mut out = DllOverrides::default();
        for entry in s.split(';').map(str::trim).filter(|e| !e.is_empty()) {
            let (names, mode) = entry.split_once('=').ok_or_else(|| entry.to_owned())?;
            let mode = OverrideMode::from_wine(mode).ok_or_else(|| entry.to_owned())?;
            for name in names.split(',').map(str::trim) {
                let name = DllName::new(name).map_err(|_| entry.to_owned())?;
                out.insert(name, mode);
            }
        }
        Ok(out)
    }

    /// `WINEDLLOVERRIDES` text: names sharing a mode are grouped, groups ordered by mode then name
    /// (`d3d10core,d3d11,dxgi=b;winedbg.exe,winemenubuilder.exe=d`). Deterministic, so plans hash
    /// stably.
    pub fn to_wine_string(&self) -> String {
        let mut by_mode: BTreeMap<OverrideMode, Vec<&str>> = BTreeMap::new();
        for (name, mode) in &self.0 {
            by_mode.entry(*mode).or_default().push(name.as_str());
        }
        by_mode
            .iter()
            .map(|(mode, names)| format!("{}={}", names.join(","), mode))
            .collect::<Vec<_>>()
            .join(";")
    }
}

/// One override with its name, for layered config (`Effective<DllOverride>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DllOverride {
    pub name: DllName,
    pub mode: OverrideMode,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dll(n: &str) -> DllName {
        DllName::new(n).unwrap()
    }

    #[test]
    fn wine_override_string_is_grouped_and_stable() {
        let mut o = DllOverrides::base();
        for n in ["d3d11", "dxgi", "d3d10core"] {
            o.insert(dll(n), OverrideMode::Builtin);
        }
        o.insert(dll("ddraw"), OverrideMode::NativeBuiltin);
        assert_eq!(
            o.to_wine_string(),
            "d3d10core,d3d11,dxgi=b;ddraw=n,b;winedbg.exe,winemenubuilder.exe=d"
        );
    }

    #[test]
    fn wine_override_string_parses_back() {
        let o = DllOverrides::parse_wine_string("d3d11, dxgi=b; ddraw=n,b;mscoree,mshtml=;x=d")
            .unwrap();
        assert_eq!(
            o.to_wine_string(),
            "d3d11,dxgi=b;ddraw=n,b;mscoree,mshtml,x=d"
        );
        assert_eq!(
            DllOverrides::parse_wine_string(&DllOverrides::base().to_wine_string()).unwrap(),
            DllOverrides::base()
        );
        assert!(DllOverrides::parse_wine_string("").unwrap().is_empty());
        assert_eq!(
            DllOverrides::parse_wine_string("d3d11").unwrap_err(),
            "d3d11"
        );
        assert_eq!(DllOverrides::parse_wine_string("a=q").unwrap_err(), "a=q");
    }

    #[test]
    fn caps_requirements() {
        let caps = LaneCaps {
            msync: true,
            cx_prepend_vars: [CxVar::Dxmt, CxVar::Dxvk].into_iter().collect(),
            macdrv_functions: true,
            ..LaneCaps::default()
        };
        let cx = LaneId::cx();
        assert!(LaneCapsReq::default().satisfied_by(&cx, &caps));
        let dxmt = LaneCapsReq {
            cx_prepend: Some(CxVar::Dxmt),
            macdrv_functions: Some(true),
            ..LaneCapsReq::default()
        };
        assert!(dxmt.satisfied_by(&cx, &caps));
        let d3dm = LaneCapsReq {
            cx_prepend: Some(CxVar::D3dmetal),
            ..LaneCapsReq::default()
        };
        assert!(!d3dm.satisfied_by(&cx, &caps));
        let upstream_only = LaneCapsReq {
            lanes: vec![LaneId::upstream()],
            ..LaneCapsReq::default()
        };
        assert!(!upstream_only.satisfied_by(&cx, &caps));
    }

    #[test]
    fn link_paths() {
        let l = DllLink {
            name: dll("ddraw"),
            arch: Bitness::X86,
            target: UnixPath::new("/a/ddraw.dll").unwrap(),
            target_sha256: None,
        };
        assert_eq!(l.link_path(), "drive_c/windows/syswow64/ddraw.dll");
    }

    #[test]
    fn a_link_config_goes_beside_the_link() {
        let spec: DllLinkSpec = toml::from_str(
            r#"name = "ddraw"
arch = "x86"
file = "ddraw.dll"
config = { file = "cfg/ddraw.ini", section = "ddraw", set = { windowed = "true" } }"#,
        )
        .unwrap();
        let root = UnixPath::new("/store/cnc").unwrap();
        let seed = spec.resolve_config(&root).unwrap();
        assert_eq!(
            seed.path.as_str(),
            "drive_c/windows/syswow64/ddraw.ini",
            "beside {}",
            spec.resolve(&root, None).link_path()
        );
        assert_eq!(seed.template.as_str(), "/store/cnc/cfg/ddraw.ini");
        assert_eq!(seed.section, "ddraw");
        assert_eq!(seed.set.get("windowed").map(String::as_str), Some("true"));
        let x64 = DllLinkSpec {
            arch: Bitness::X64,
            ..spec.clone()
        };
        assert_eq!(
            x64.resolve_config(&root).unwrap().path.as_str(),
            "drive_c/windows/system32/ddraw.ini"
        );
        let plain = DllLinkSpec {
            config: None,
            ..spec
        };
        assert_eq!(plain.resolve_config(&root), None);
        // A link without a config serialises as before.
        assert!(!toml::to_string(&plain).unwrap().contains("config"));
    }
}
