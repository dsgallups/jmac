//! Strategy resolution per lane caps (ARCHITECTURE §8.3, §10.3, §10.4): which install strategy
//! a renderer uses on a runtime, which PE flavour that strategy loads, and which artifacts must be
//! on disk for it, or the [`RejectReason`] that drops it.
//!
//! `wtm-plan` applies the same rules while it builds a chain (it cannot depend on this crate,
//! §3.2); this module is what the install side (onboarding, `artifacts install`, the D3DMetal
//! status) and the tests use, and it is the reference the planner's filter is checked against.

use std::fmt;
use wtm_model::{
    ArtifactId, ArtifactRef, Bitness, CpuArch, InstallStrategy, LaneCaps, LaneCapsReq, LaneId,
    OverrideMode, PeDirs, RejectReason, RendererId, RendererKind, RendererSpec, RuntimeSpec,
};

/// The name of the builtin-stamp transform (`PeDirs::transform`, §8.3 "Derived artifacts"); the
/// model's constant, re-exported.
pub use wtm_model::BUILTIN_STAMP;

/// What a lane offers a renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lane<'a> {
    pub id: &'a LaneId,
    pub caps: &'a LaneCaps,
    /// The architecture of the runtime's Unix side; every renderer's `unix_arch` must match.
    pub unix_arch: CpuArch,
}

impl<'a> From<&'a RuntimeSpec> for Lane<'a> {
    fn from(r: &'a RuntimeSpec) -> Lane<'a> {
        Lane {
            id: &r.lane,
            caps: &r.caps,
            unix_arch: r.unix_arch,
        }
    }
}

/// Which DLLs a strategy makes Wine load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Flavour {
    /// Builtin-stamped DLLs from the artifact (or its derived artifact), found through a
    /// `WINEDLLPATH*` variable (`EnvPrepend`, `AddOnlyPath`).
    Builtin,
    /// Unstamped DLLs linked into `system32`/`syswow64` (`PrefixLink`).
    Native,
    /// Wine's own DLLs, selected by environment (`EnvOnly` builtins: wined3d, vkd3d, Apple GL).
    Wine,
    /// Files from the user's import (D3DMetal), by variable or in a runtime clone.
    Imported,
}

/// An artifact a resolution needs on disk.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ArtifactNeed {
    /// A catalog artifact, installed through the install transaction (§8.1).
    Catalog(ArtifactRef),
    /// A derived artifact (`derived/<transform>-<in8>`, §5), built from `input` by `transform`.
    Derived {
        id: ArtifactId,
        transform: String,
        input: ArtifactRef,
    },
    /// The user's GPTK import (§8.4).
    Imported,
}

/// A renderer resolved for one lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub renderer: RendererId,
    pub strategy: InstallStrategy,
    pub flavour: Flavour,
    /// Where the flavour's DLLs sit: inside the derived artifact when the flavour has a
    /// `transform`, else inside the renderer's artifact (`None` for Wine builtins and imports).
    pub pe_dirs: Option<PeDirs>,
    /// What must be installed, in install order.
    pub needs: Vec<ArtifactNeed>,
}

impl Resolution {
    /// The artifact the strategy's relative paths (`dir`, link files) are relative to: the
    /// derived artifact for a transformed builtin flavour, else the renderer's own.
    pub fn strategy_root(&self) -> Option<&ArtifactNeed> {
        self.needs
            .iter()
            .find(|n| matches!(n, ArtifactNeed::Derived { .. }))
            .or_else(|| self.needs.first())
    }
}

/// The derived artifact id of a transform over an input (`derived/dxvk-macos-1.10.3-20230507-builtin`
/// for `builtin-stamp` over `renderer/dxvk-macos-1.10.3-20230507`): `wtm_model::derived_artifact_id`,
/// the one definition the planner uses too.
pub fn derived_id(input: &ArtifactId, transform: &str) -> Option<ArtifactId> {
    wtm_model::derived_artifact_id(input, transform)
}

/// The derived artifact's directory name under `artifacts/derived/` (§5: `<transform>-<in8>`).
pub fn derived_dir_name(input: &ArtifactRef, transform: &str) -> String {
    format!("{transform}-{}", input.sha8())
}

/// The first unmet requirement of `req` on `lane`, as `rejected[i]` shows it.
pub fn missing_caps(req: &LaneCapsReq, lane: &Lane<'_>) -> Option<String> {
    let caps = lane.caps;
    if !req.lanes.is_empty() && !req.lanes.contains(lane.id) {
        let lanes: Vec<&str> = req.lanes.iter().map(LaneId::as_str).collect();
        return Some(format!("lane in [{}]", lanes.join(",")));
    }
    let flag = |name: &str, want: Option<bool>, have: bool| {
        want.filter(|w| *w != have).map(|w| format!("{name}={w}"))
    };
    flag("msync", req.msync, caps.msync)
        .or_else(|| {
            req.cx_prepend
                .filter(|v| !caps.cx_prepend_vars.contains(v))
                .map(|v| format!("cx_prepend={}", v.env_key()))
        })
        .or_else(|| {
            flag(
                "macdrv_functions",
                req.macdrv_functions,
                caps.macdrv_functions,
            )
        })
        .or_else(|| {
            flag(
                "wow64_wined3d_stable",
                req.wow64_wined3d_stable,
                caps.wow64_wined3d_stable,
            )
        })
        .or_else(|| flag("self_contained", req.self_contained, caps.self_contained))
}

/// Resolves a chain renderer (not a Vulkan driver: see [`resolve_vulkan_driver`]) for a lane and,
/// when known, the game's bitness. Checks, in this order: `unix_arch`, bitness, the renderer's
/// `needs`, a strategy rule that fits, and that the rule's flavour exists.
pub fn resolve(
    spec: &RendererSpec,
    lane: &Lane<'_>,
    bitness: Option<Bitness>,
) -> Result<Resolution, RejectReason> {
    if let Some(arch) = spec.unix_arch
        && arch != lane.unix_arch
    {
        return Err(RejectReason::UnixArch {
            renderer: arch,
            runtime: lane.unix_arch,
        });
    }
    if spec.kind == RendererKind::VulkanDriver {
        // A driver is paired with a renderer, never a chain step (§10.2 Vulkan row).
        return Err(RejectReason::LaneCaps {
            lane: lane.id.clone(),
            missing: "a vulkan-driver is not a chain step".into(),
        });
    }
    if let Some(b) = bitness
        && !spec.bitness.contains(&b)
    {
        return Err(RejectReason::Bitness { needed: b });
    }
    if let Some(missing) = missing_caps(&spec.needs, lane) {
        return Err(RejectReason::LaneCaps {
            lane: lane.id.clone(),
            missing,
        });
    }
    let strategy = spec
        .strategy_for(lane.id, lane.caps)
        .ok_or_else(|| RejectReason::NoStrategy {
            lane: lane.id.clone(),
        })?
        .clone();
    let flavour = match (&strategy, spec.kind) {
        (_, RendererKind::Imported) => Flavour::Imported,
        (InstallStrategy::EnvPrepend { .. } | InstallStrategy::AddOnlyPath { .. }, _) => {
            Flavour::Builtin
        }
        (InstallStrategy::PrefixLink { .. }, _) => Flavour::Native,
        (InstallStrategy::EnvOnly {}, _) => Flavour::Wine,
        // Only imports use runtime clones today; a catalog renderer that did would bring its
        // files from its artifact.
        (InstallStrategy::RuntimeClone { .. }, _) => Flavour::Native,
    };
    let pe_dirs = match flavour {
        Flavour::Builtin => spec.pe_flavours.builtin.clone(),
        Flavour::Native => spec.pe_flavours.native.clone(),
        Flavour::Wine | Flavour::Imported => None,
    };
    // A strategy that loads PE files from the artifact needs that flavour declared for the
    // bitness asked for (catalog data checked at load, but a lane-specific rule may pick the
    // flavour an archive does not have).
    if spec.artifact.is_some()
        && matches!(flavour, Flavour::Builtin)
        && let Some(b) = bitness
        && pe_dirs.as_ref().is_none_or(|d| dirs_for(d, b).is_none())
    {
        return Err(RejectReason::NoStrategy {
            lane: lane.id.clone(),
        });
    }
    let mut needs = Vec::new();
    match (&spec.artifact, spec.kind) {
        (_, RendererKind::Imported) => needs.push(ArtifactNeed::Imported),
        (Some(a), _) => {
            needs.push(ArtifactNeed::Catalog(a.clone()));
            if flavour == Flavour::Builtin
                && let Some(t) = pe_dirs.as_ref().and_then(|d| d.transform.clone())
                && let Some(id) = derived_id(&a.id, &t)
            {
                needs.push(ArtifactNeed::Derived {
                    id,
                    transform: t,
                    input: a.clone(),
                });
            }
        }
        (None, _) => {}
    }
    Ok(Resolution {
        renderer: spec.id.clone(),
        strategy,
        flavour,
        pe_dirs,
        needs,
    })
}

/// The flavour directory for a bitness.
pub fn dirs_for(d: &PeDirs, b: Bitness) -> Option<&wtm_model::RelPath> {
    match b {
        Bitness::X64 => d.x64.as_ref(),
        Bitness::X86 => d.x86.as_ref(),
    }
}

/// Checks a Vulkan driver against a lane: only its `unix_arch` can rule it out (KosmicKrisp's
/// dylib is arm64-only, so no x86_64 Wine loads it [M INVENTORY #8, S02 §2]).
pub fn check_vulkan_driver(driver: &RendererSpec, lane: &Lane<'_>) -> Result<(), RejectReason> {
    if driver.kind != RendererKind::VulkanDriver {
        return Err(RejectReason::NoVulkanDriver);
    }
    match driver.unix_arch {
        Some(arch) if arch != lane.unix_arch => Err(RejectReason::UnixArch {
            renderer: arch,
            runtime: lane.unix_arch,
        }),
        _ => Ok(()),
    }
}

/// §10.3 "any artifact whose `unix_arch` differs from the runtime's" is excluded: checks a catalog
/// artifact (the KosmicKrisp SDK is arm64-only) before anything installs or plans it.
pub fn check_artifact_arch(
    artifact: &wtm_model::catalog::ArtifactEntry,
    lane: &Lane<'_>,
) -> Result<(), RejectReason> {
    match artifact.unix_arch {
        Some(arch) if arch != lane.unix_arch => Err(RejectReason::UnixArch {
            renderer: arch,
            runtime: lane.unix_arch,
        }),
        _ => Ok(()),
    }
}

/// The first of a renderer's driver candidates that the lane can load (`moltenvk-1.4.2` first),
/// or `NoVulkanDriver`. `drivers` is every renderer the catalog has; experimental drivers are
/// skipped unless `experimental_ok`.
pub fn resolve_vulkan_driver<'a>(
    spec: &RendererSpec,
    drivers: &'a [RendererSpec],
    lane: &Lane<'_>,
    experimental_ok: bool,
) -> Result<Option<&'a RendererSpec>, RejectReason> {
    let Some(req) = &spec.vulkan_driver else {
        return Ok(None);
    };
    req.candidates
        .iter()
        .filter_map(|id| drivers.iter().find(|d| &d.id == id))
        .find(|d| {
            check_vulkan_driver(d, lane).is_ok()
                && (experimental_ok || d.tier != wtm_model::Tier::Experimental)
        })
        .map(Some)
        .ok_or(RejectReason::NoVulkanDriver)
}

/// The DLL names a renderer loads as builtin (its `b` overrides): the files a `builtin-stamp`
/// derived flavour carries, so the derived tree overrides exactly what the renderer asks for and
/// nothing else (DXVK's `dxgi`/`d3d9` stay Wine's on Sikarugir, as measured [M S01 Q4]).
pub fn builtin_dlls(spec: &RendererSpec) -> Vec<String> {
    spec.dll_overrides
        .0
        .iter()
        .filter(|(_, m)| **m == OverrideMode::Builtin)
        .map(|(n, _)| n.as_str().to_owned())
        .collect()
}

/// A renderer whose catalog data contradicts itself (`consistency`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inconsistency {
    pub renderer: RendererId,
    pub problem: String,
}

impl fmt::Display for Inconsistency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.renderer, self.problem)
    }
}

/// Install-side consistency of renderer data, beyond `Catalog::validate`:
/// - an `env-prepend`/`add-only-path` rule on a renderer with an artifact needs a builtin
///   flavour, and its `dir` must contain that flavour's directories (`<dir>/x86_64-windows`);
/// - a `prefix-link` rule's link files must lie in the native flavour's directories when one is
///   declared, with the link's bitness matching the directory's;
/// - a `builtin-stamp` transform needs a native flavour to read from and at least one `b`
///   override to carry.
pub fn consistency(spec: &RendererSpec) -> Vec<Inconsistency> {
    let mut out = Vec::new();
    let mut bad = |p: String| {
        out.push(Inconsistency {
            renderer: spec.id.clone(),
            problem: p,
        })
    };
    let builtin = spec.pe_flavours.builtin.as_ref();
    let native = spec.pe_flavours.native.as_ref();
    for rule in &spec.strategies {
        match &rule.strategy {
            InstallStrategy::EnvPrepend { dir, .. } | InstallStrategy::AddOnlyPath { dir }
                if spec.artifact.is_some() =>
            {
                let Some(b) = builtin else {
                    bad(format!(
                        "{dir}: a WINEDLLPATH strategy needs a builtin flavour"
                    ));
                    continue;
                };
                for (arch, sub) in [("x86_64-windows", &b.x64), ("i386-windows", &b.x86)] {
                    if let Some(sub) = sub
                        && sub.as_str() != format!("{dir}/{arch}")
                    {
                        bad(format!(
                            "builtin {sub} is not {dir}/{arch}, where WINEDLLPATH finds it"
                        ));
                    }
                }
            }
            InstallStrategy::PrefixLink { links, .. } => {
                if let Some(n) = native {
                    for l in links {
                        let in_dir = dirs_for(n, l.arch).is_some_and(|d| {
                            l.file.as_str().starts_with(&format!("{}/", d.as_str()))
                        });
                        if !in_dir {
                            bad(format!(
                                "link {} ({}) is not in the native {} directory",
                                l.file,
                                l.arch.as_str(),
                                l.arch.as_str()
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if builtin.and_then(|b| b.transform.as_deref()) == Some(BUILTIN_STAMP) {
        if native.is_none() {
            bad("builtin-stamp needs a native flavour to stamp".into());
        }
        if builtin_dlls(spec).is_empty() {
            bad("builtin-stamp needs `b` overrides naming the DLLs to carry".into());
        }
    } else if let Some(t) = builtin.and_then(|b| b.transform.as_deref()) {
        bad(format!("unknown transform {t}"));
    }
    out
}

#[cfg(test)]
pub(crate) mod tests;
