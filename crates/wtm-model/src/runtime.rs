//! Runtimes: the catalog-level spec and the installed facts (ARCHITECTURE §4 `runtime.rs`, §8.2,
//! §20).
//!
//! Data-less variants of internally tagged catalog enums are written `Variant {}` rather than
//! `Variant`: serde ignores extra keys on a unit variant even with `deny_unknown_fields`, so
//! `{ kind = "env-only", dirr = "x" }` would load silently.

use crate::{
    ArtifactId, ArtifactRef, CpuArch, EnvError, EnvSet, EnvSource, LaneId, MacVersion, Provenance,
    RelPath, Tri, UnixPath,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A Wine runtime as the catalog describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeSpec {
    pub artifact: ArtifactRef,
    /// `cx` | `upstream` | later `cx-self`, `arm64-fex`.
    pub lane: LaneId,
    pub flavor: WineFlavor,
    pub translator: Translator,
    /// The architecture of the runtime's Unix binaries; every renderer's `unix_arch` must match.
    pub unix_arch: CpuArch,
    pub layout: RuntimeLayout,
    pub caps: LaneCaps,
    /// Lane quirks applied to every process (`SikarugirAppWine11=1`).
    pub quirks: Vec<EnvQuirk>,
    pub requires: Vec<Requirement>,
    pub vulkan: VulkanHosting,
    pub min_macos: MacVersion,
    pub provenance: Provenance,
    /// An entitlement the loader must be signed with (`com.apple.developer.cross-architecture-
    /// support` for an ARM64 + FEX lane, §20); the planner rejects the lane unless the configured
    /// signing identity can grant it.
    pub requires_entitlement: Option<String>,
}

/// Which Wine tree a runtime was built from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum WineFlavor {
    Upstream {},
    /// CrossOver-derived (`cx` = the CrossOver version it follows).
    #[serde(rename = "crossover-derived")]
    CrossOverDerived {
        cx: String,
    },
    /// Our own build (M7), from CrossOver's published sources.
    SelfBuilt {
        rev: String,
    },
}

/// How x86_64 Windows code runs on Apple Silicon (§20). Written as a table in TOML:
/// `translator = { kind = "rosetta2" }`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Translator {
    Rosetta2 {},
    Fex { build: ArtifactRef },
    NativeArm64 {},
}

/// Where the important files sit inside an extracted runtime.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeLayout {
    /// The tree's top directory inside the artifact (`wswine.bundle`).
    pub root: RelPath,
    /// Relative to `root` from here on.
    pub bin: RelPath,
    /// The loader (`lib/wine/x86_64-unix/wine`): the shim's executable is a clone of it.
    pub loader: RelPath,
    pub ntdll: RelPath,
    pub wineserver: RelPath,
    pub lib_wine: RelPath,
}

/// What a lane can do; renderers and recipes are filtered by it (§10.3).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaneCaps {
    pub msync: bool,
    /// Sikarugir's `WINEDLLPATH_*` true-prepend variables [M S01 Q4].
    pub cx_prepend_vars: BTreeSet<CxVar>,
    /// `winemac.so` exports `macdrv_functions` (DXMT and D3DMetal need it).
    pub macdrv_functions: bool,
    pub winebus: BTreeSet<HidBackend>,
    /// Apple GL rejects 3.2+ core contexts without the forward-compatible bit [M S02 §8].
    pub gl_core_requires_forward_compat: bool,
    pub gstreamer: Tri,
    /// Ships every dylib it needs (no `DylibProvider` requirement).
    pub self_contained: bool,
    /// 32-bit wined3d is stable (false on Gcenx 11.21: 12/26 crashes [M S01 Q6]).
    pub wow64_wined3d_stable: bool,
    /// kernelbase appends ` --in-process-gpu` to a process whose path holds `\Tools\Launcher.exe`,
    /// so Valve's window draws through [`STEAM_EXE_DOS`](crate::STEAM_EXE_DOS). Only Sikarugir
    /// 11.0_1 does; the Steam lane requires it (§9.6) [M M2 sitting 2026-11-04].
    #[serde(default)]
    pub webhelper_in_process_gpu: bool,
}

/// A CrossOver `WINEDLLPATH_<VAR>` prepend variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum CxVar {
    Dxmt,
    Dxvk,
    D9vk,
    D3dmetal,
    Cncd,
}

impl CxVar {
    /// The variable name (`WINEDLLPATH_DXMT`).
    pub fn env_key(self) -> &'static str {
        match self {
            CxVar::Dxmt => "WINEDLLPATH_DXMT",
            CxVar::Dxvk => "WINEDLLPATH_DXVK",
            CxVar::D9vk => "WINEDLLPATH_D9VK",
            CxVar::D3dmetal => "WINEDLLPATH_D3DMETAL",
            CxVar::Cncd => "WINEDLLPATH_CNCD",
        }
    }
}

/// A winebus HID backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HidBackend {
    Sdl2,
    Iohid,
}

/// How an environment quirk combines with an existing value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EnvOp {
    #[default]
    Set,
    PrependPath,
    AppendPath,
}

/// One environment entry contributed by catalog data (a lane quirk or a renderer's env). `value`
/// may contain `{root}`, which is replaced by the owning artifact's installed root.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvQuirk {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub op: EnvOp,
}

impl EnvQuirk {
    pub fn set(key: impl Into<String>, value: impl Into<String>) -> EnvQuirk {
        EnvQuirk {
            key: key.into(),
            value: value.into(),
            op: EnvOp::Set,
        }
    }

    /// The value with `{root}` replaced.
    pub fn render(&self, root: &UnixPath) -> String {
        self.value.replace("{root}", root.as_str())
    }

    /// Applies the quirk to `env` with `{root}` replaced.
    pub fn apply(
        &self,
        env: &mut EnvSet,
        root: &UnixPath,
        source: EnvSource,
    ) -> Result<(), EnvError> {
        let value = self.render(root);
        match self.op {
            EnvOp::Set => env.set(self.key.clone(), value, source)?,
            EnvOp::PrependPath => env.prepend_path(&self.key, &value, source)?,
            EnvOp::AppendPath => env.append_path(&self.key, &value, source)?,
        };
        Ok(())
    }
}

/// A runtime's dependency on another artifact (Sikarugir needs the Gcenx 11.21 `lib/`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    pub role: ReqRole,
    pub artifact: ArtifactId,
    /// Inside the provider artifact.
    pub subpath: RelPath,
    /// More directories inside the provider, joined after `subpath` in this order and before
    /// `append` (Sikarugir's provider also exposes `lib/GStreamer.framework/Libraries`, which its
    /// `winegstreamer.so` finds only through the dylib path, CCR-0R.2-1).
    #[serde(default)]
    pub extra_subpaths: Vec<RelPath>,
    /// The variable that carries it (`DYLD_FALLBACK_LIBRARY_PATH`).
    pub env: String,
    /// Appended after the provider path (`["/usr/lib"]`).
    #[serde(default)]
    pub append: Vec<String>,
    /// Processes the variable must reach (`["wine", "wineserver"]`): both get it because both
    /// get the same `PrefixEnv`.
    #[serde(default)]
    pub must_reach: Vec<String>,
}

impl Requirement {
    /// Resolves against the provider's installed root:
    /// `value = <root>/<subpath>[:<root>/<extra_subpath>…][:append…]`, in that order.
    pub fn resolve(&self, provider_root: &UnixPath) -> ResolvedRequirement {
        let path = provider_root.join(&self.subpath);
        let extra_paths: Vec<UnixPath> = self
            .extra_subpaths
            .iter()
            .map(|s| provider_root.join(s))
            .collect();
        let value = std::iter::once(path.as_str())
            .chain(extra_paths.iter().map(UnixPath::as_str))
            .chain(self.append.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(":");
        ResolvedRequirement {
            role: self.role,
            artifact: self.artifact.clone(),
            path,
            extra_paths,
            env: self.env.clone(),
            value,
            must_reach: self.must_reach.clone(),
        }
    }
}

/// What a requirement provides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReqRole {
    DylibProvider,
}

/// How a runtime reaches Vulkan.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "hosting", rename_all = "kebab-case", deny_unknown_fields)]
pub enum VulkanHosting {
    /// Through `libvulkan.1.dylib` (a loader), so `VK_DRIVER_FILES` selects the ICD.
    Loader { icd_required: bool },
    /// Links `libMoltenVK.dylib` directly; `VK_DRIVER_FILES` has no effect (dappermint).
    #[serde(rename = "direct-moltenvk")]
    DirectMoltenVk {},
}

/// An installed runtime: the spec plus where its files are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledRuntime {
    pub spec: RuntimeSpec,
    /// `artifacts/runtimes/<name>-<ver>-<sha8>` (never moved: the Rosetta AOT cache is keyed by path).
    pub root: UnixPath,
    pub loader: UnixPath,
    pub ntdll: UnixPath,
    pub wineserver: UnixPath,
    /// The lane quirks as an environment (source `Runtime`).
    pub base_env: EnvSet,
    pub requires: ResolvedRequirements,
}

impl InstalledRuntime {
    /// Computes the installed facts from the spec's layout. `requires` are the spec's requirements
    /// resolved against their providers' roots, in the spec's order.
    pub fn from_root(
        spec: RuntimeSpec,
        root: UnixPath,
        requires: ResolvedRequirements,
    ) -> Result<InstalledRuntime, EnvError> {
        let tree = root.join(&spec.layout.root);
        let loader = tree.join(&spec.layout.loader);
        let ntdll = tree.join(&spec.layout.ntdll);
        let wineserver = tree.join(&spec.layout.wineserver);
        let mut base_env = EnvSet::new();
        let source = EnvSource::Runtime {
            artifact: spec.artifact.id.clone(),
        };
        for q in &spec.quirks {
            q.apply(&mut base_env, &root, source.clone())?;
        }
        Ok(InstalledRuntime {
            spec,
            root,
            loader,
            ntdll,
            wineserver,
            base_env,
            requires,
        })
    }

    /// `<root>/<layout.root>`: the Wine tree itself.
    pub fn tree(&self) -> UnixPath {
        self.root.join(&self.spec.layout.root)
    }

    /// `<tree>/<layout.bin>`, the first `PATH` entry.
    pub fn bin_dir(&self) -> UnixPath {
        self.tree().join(&self.spec.layout.bin)
    }
}

/// A runtime's requirements, resolved to paths on this Mac.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ResolvedRequirements(pub Vec<ResolvedRequirement>);

/// One resolved requirement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedRequirement {
    pub role: ReqRole,
    pub artifact: ArtifactId,
    /// `<provider root>/<subpath>`.
    pub path: UnixPath,
    /// `<provider root>/<extra_subpath>` for each of the requirement's `extra_subpaths`, in order.
    #[serde(default)]
    pub extra_paths: Vec<UnixPath>,
    pub env: String,
    /// The full value (`<provider lib>:<provider lib>/GStreamer.framework/Libraries:/usr/lib`).
    pub value: String,
    pub must_reach: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requirement_resolves_with_append() {
        let req = Requirement {
            role: ReqRole::DylibProvider,
            artifact: "runtime/gcenx-wine-devel-11.21".parse().unwrap(),
            subpath: RelPath::new("Wine Devel.app/Contents/Resources/wine/lib").unwrap(),
            extra_subpaths: vec![],
            env: "DYLD_FALLBACK_LIBRARY_PATH".into(),
            append: vec!["/usr/lib".into()],
            must_reach: vec!["wine".into(), "wineserver".into()],
        };
        let root = UnixPath::new("/d/artifacts/runtimes/gcenx-wine-devel-11.21-9909b486").unwrap();
        let r = req.resolve(&root);
        assert_eq!(
            r.value,
            "/d/artifacts/runtimes/gcenx-wine-devel-11.21-9909b486/Wine Devel.app/Contents/Resources/wine/lib:/usr/lib"
        );
        assert!(r.extra_paths.is_empty());
    }

    #[test]
    fn requirement_resolves_extra_subpaths_in_order_before_append() {
        let req = Requirement {
            role: ReqRole::DylibProvider,
            artifact: "runtime/gcenx-wine-devel-11.21".parse().unwrap(),
            subpath: RelPath::new("lib").unwrap(),
            extra_subpaths: vec![
                RelPath::new("lib/GStreamer.framework/Libraries").unwrap(),
                RelPath::new("lib/extra").unwrap(),
            ],
            env: "DYLD_FALLBACK_LIBRARY_PATH".into(),
            append: vec!["/usr/lib".into(), "/usr/local/lib".into()],
            must_reach: vec!["wine".into(), "wineserver".into()],
        };
        let r = req.resolve(&UnixPath::new("/p").unwrap());
        assert_eq!(
            r.value,
            "/p/lib:/p/lib/GStreamer.framework/Libraries:/p/lib/extra:/usr/lib:/usr/local/lib"
        );
        assert_eq!(r.path.as_str(), "/p/lib");
        assert_eq!(
            r.extra_paths
                .iter()
                .map(UnixPath::as_str)
                .collect::<Vec<_>>(),
            ["/p/lib/GStreamer.framework/Libraries", "/p/lib/extra"]
        );
    }

    #[test]
    fn requirement_extra_subpaths_default_to_empty() {
        let toml = r#"
            role = "dylib-provider"
            artifact = "runtime/gcenx-wine-devel-11.21"
            subpath = "lib"
            env = "DYLD_FALLBACK_LIBRARY_PATH"
        "#;
        let req: Requirement = toml::from_str(toml).unwrap();
        assert!(req.extra_subpaths.is_empty());
        assert!(req.append.is_empty());
        let with: Requirement = toml::from_str(&format!(
            "{toml}\nextra_subpaths = [\"lib/GStreamer.framework/Libraries\"]"
        ))
        .unwrap();
        assert_eq!(
            with.extra_subpaths,
            [RelPath::new("lib/GStreamer.framework/Libraries").unwrap()]
        );
        // `extra_subpaths` are relative paths inside the provider, validated like `subpath`.
        assert!(
            toml::from_str::<Requirement>(&format!("{toml}\nextra_subpaths = [\"/abs\"]")).is_err()
        );
        assert!(
            toml::from_str::<Requirement>(&format!("{toml}\nextra_subpaths = [\"../up\"]"))
                .is_err()
        );
    }

    #[test]
    fn quirk_root_placeholder() {
        let q = EnvQuirk {
            key: "VK_DRIVER_FILES".into(),
            value: "{root}/MoltenVK/MoltenVK_icd.json".into(),
            op: EnvOp::Set,
        };
        assert_eq!(
            q.render(&UnixPath::new("/r").unwrap()),
            "/r/MoltenVK/MoltenVK_icd.json"
        );
    }
}
