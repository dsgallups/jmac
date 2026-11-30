//! Lane routing (ARCHITECTURE §10.3): which installed runtime a launch uses.
//!
//! 1. A prefix fixes its runtime (§8.5: pinned by default). A Steam title that needs the client
//!    (`steam::placement`: Steamworks, SteamStub, or `needs_steam_client` above `Global`) runs in
//!    the Steam prefix on its runtime, found from the Steam prefix id's `<rt8>` when the Steam
//!    prefix is not passed as `PlanInputs.prefix` itself; without `PlanInputs.steam` there is no
//!    Steam prefix to route to (`PrefixMissing`).
//! 2. Otherwise the candidates are the installed runtimes the host can run: a `runtime.lane` pin
//!    first (it must be installed), then the `cutscenes-mf-missing` target on macOS ≥ 26 for
//!    DRM-free games (§10.3 item 4, §14), then the preferred lane (`cx` by default), then the
//!    other lanes, each in catalog order. The first runtime on which the game's API has a viable
//!    renderer wins.
//! 3. Excluded by data: `min_macos`, a `known_broken` macOS build, an entitlement the signing
//!    identity cannot grant (§20), Rosetta missing for a Rosetta runtime.

use crate::Error;
use crate::chain::{self, Ctx};
use crate::steam::{Placement, placement};
use wtm_model::{
    ArtifactRef, CpuArch, GfxApi, InstalledRuntime, IssueFlag, LaneId, Layer, PlanError,
    PlanInputs, PrefixId, PrefixRole, SigningIdentity, SyncMode, Translator, Tri, WineFlavor,
};

/// Where a launch runs: the runtime, its lane, the sync mode a new prefix gets, and whether it
/// goes into the Steam prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub runtime: ArtifactRef,
    pub lane: LaneId,
    /// The configured sync mode, or `Server` on a lane without msync.
    pub sync: SyncMode,
    /// The API the route was decided for (`None`: no graphics API, or a fixed runtime).
    pub api: Option<GfxApi>,
    /// The Steam prefix the launch goes into (§10.3 rule 1); `None` = the game's own prefix (or
    /// the prefix the caller fixed, when that is not the Steam prefix).
    pub steam_prefix: Option<PrefixId>,
}

/// The `<rt8>` of a `g-…-<rt8>`/`steam-…-<rt8>` prefix id.
fn rt8_of(prefix: &str) -> Option<&str> {
    prefix.rsplit('-').next().filter(|s| s.len() == 8)
}

/// The installed runtime of exactly this build.
pub(crate) fn installed_runtime<'a>(
    inputs: &'a PlanInputs,
    r: &ArtifactRef,
) -> Option<&'a InstalledRuntime> {
    inputs
        .installed
        .runtimes
        .iter()
        .find(|i| &i.spec.artifact == r)
}

fn sync_for(inputs: &PlanInputs, rt: &InstalledRuntime) -> SyncMode {
    match inputs.config.sync.value {
        SyncMode::Msync if rt.spec.caps.msync => SyncMode::Msync,
        _ => SyncMode::Server,
    }
}

/// The macOS/host reason a runtime cannot run here, if any.
fn host_problem(inputs: &PlanInputs, rt: &InstalledRuntime) -> Option<PlanError> {
    let host = &inputs.host;
    let spec = &rt.spec;
    if spec.min_macos > host.macos {
        return Some(PlanError::MacosTooOld {
            artifact: spec.artifact.id.clone(),
            needed: spec.min_macos,
            host: host.macos,
        });
    }
    let broken = inputs
        .catalog
        .macos
        .broken(&spec.artifact.id, &host.macos_build)
        .is_some();
    let entitlement =
        spec.requires_entitlement.is_some() && matches!(host.signing, SigningIdentity::AdHoc);
    let rosetta = matches!(spec.translator, Translator::Rosetta2 {})
        && host.cpu == CpuArch::Arm64
        && !host.rosetta;
    let arch = spec.unix_arch == CpuArch::Arm64 && host.cpu != CpuArch::Arm64;
    (broken || entitlement || rosetta || arch)
        .then(|| PlanError::ArtifactMissing(spec.artifact.id.clone()))
}

/// Whether the game runs in its own prefix (DRM-free; `cutscenes-mf-missing` may move it).
fn drm_free(inputs: &PlanInputs) -> bool {
    placement(inputs) == Placement::OwnPrefix
}

fn mf_missing(inputs: &PlanInputs) -> bool {
    IssueFlag::new("cutscenes-mf-missing").is_ok_and(|f| inputs.config.known_issues.contains(&f))
}

/// The routing target of `cutscenes-mf-missing` (§8.2): a self-contained CX runtime with its own
/// GStreamer (dappermint), which needs macOS 26.
fn mf_target(rt: &InstalledRuntime) -> bool {
    matches!(rt.spec.flavor, WineFlavor::CrossOverDerived { .. })
        && rt.spec.caps.self_contained
        && rt.spec.caps.gstreamer == Tri::Yes
}

/// The candidate runtimes in routing order, and the first host problem seen.
fn candidates(inputs: &PlanInputs) -> Result<Vec<&InstalledRuntime>, Error> {
    let pref = &inputs.config.lane.value;
    let catalog_order = |r: &&InstalledRuntime| {
        inputs
            .catalog
            .runtimes
            .iter()
            .position(|c| c.artifact.id == r.spec.artifact.id)
            .unwrap_or(usize::MAX)
    };
    let mut all: Vec<&InstalledRuntime> = inputs.installed.runtimes.iter().collect();
    all.sort_by_key(catalog_order);

    let mut order: Vec<&InstalledRuntime> = Vec::new();
    if let Some(pin) = &pref.runtime {
        let Some(rt) = all.iter().find(|r| &r.spec.artifact.id == pin) else {
            return Err(PlanError::ArtifactMissing(pin.clone()).into());
        };
        order.push(rt);
    }
    if mf_missing(inputs) && drm_free(inputs) && inputs.host.macos.major >= 26 {
        order.extend(all.iter().filter(|r| mf_target(r)));
    }
    order.extend(all.iter().filter(|r| r.spec.lane == pref.lane));
    order.extend(all.iter().filter(|r| r.spec.lane != pref.lane));
    let mut seen = Vec::new();
    order.retain(|r| {
        let new = !seen.contains(&&r.spec.artifact);
        seen.push(&r.spec.artifact);
        new
    });

    let mut first_problem: Option<PlanError> = None;
    order.retain(|r| match host_problem(inputs, r) {
        None => true,
        Some(p) => {
            first_problem.get_or_insert(p);
            false
        }
    });
    if order.is_empty() {
        let missing = first_problem.unwrap_or_else(|| {
            // Nothing installed: name the preferred lane's first catalog runtime.
            let id = inputs
                .catalog
                .runtimes
                .iter()
                .find(|r| r.lane == pref.lane)
                .or_else(|| inputs.catalog.runtimes.first())
                .map(|r| r.artifact.id.clone());
            match id {
                Some(id) => PlanError::ArtifactMissing(id),
                None => PlanError::PrefixMissing,
            }
        });
        return Err(missing.into());
    }
    Ok(order)
}

/// The runtime a launch runs on (§10.3). With `inputs.prefix` set the prefix decides; otherwise
/// the first candidate runtime on which the game's API has a viable renderer.
pub fn route(inputs: &PlanInputs) -> Result<Route, Error> {
    if let Some(p) = &inputs.prefix {
        let rt = installed_runtime(inputs, &p.meta.runtime)
            .ok_or_else(|| PlanError::ArtifactMissing(p.meta.runtime.id.clone()))?;
        let steam = is_steam_prefix(&p.meta.role).then(|| p.meta.id.clone());
        return Ok(fixed(inputs, rt, Some(p.meta.sync), steam));
    }
    if placement(inputs) == Placement::SteamPrefix {
        let steam = inputs.steam.as_ref().ok_or(PlanError::PrefixMissing)?;
        let rt8 = rt8_of(steam.prefix.as_str());
        let rt = inputs
            .installed
            .runtimes
            .iter()
            .find(|r| Some(r.spec.artifact.sha8().as_str()) == rt8)
            .ok_or(PlanError::PrefixMissing)?;
        let pref = &inputs.config.lane;
        if pref.layer.rank() > Layer::Global.rank() && pref.value.lane != rt.spec.lane {
            return Err(PlanError::LaneConflict {
                wanted: pref.value.lane.clone(),
                fixed: rt.spec.lane.clone(),
            }
            .into());
        }
        return Ok(fixed(inputs, rt, None, Some(steam.prefix.clone())));
    }
    let cands = candidates(inputs)?;
    let mut first_failure: Option<PlanError> = None;
    for rt in &cands {
        let ctx = ctx_for(inputs, rt);
        let s = chain::select(&ctx);
        match s.api {
            None => return Ok(fixed(inputs, rt, None, None)),
            Some(api) if !s.chain.is_empty() => {
                return Ok(Route {
                    runtime: rt.spec.artifact.clone(),
                    lane: rt.spec.lane.clone(),
                    sync: sync_for(inputs, rt),
                    api: Some(api),
                    steam_prefix: None,
                });
            }
            Some(api) => {
                first_failure.get_or_insert(PlanError::NoViableRenderer {
                    api,
                    rejected: s.rejected,
                });
            }
        }
    }
    Err(first_failure.unwrap_or(PlanError::PrefixMissing).into())
}

fn fixed(
    inputs: &PlanInputs,
    rt: &InstalledRuntime,
    sync: Option<SyncMode>,
    steam_prefix: Option<PrefixId>,
) -> Route {
    let ctx = ctx_for(inputs, rt);
    Route {
        runtime: rt.spec.artifact.clone(),
        lane: rt.spec.lane.clone(),
        sync: sync.unwrap_or_else(|| sync_for(inputs, rt)),
        api: chain::select(&ctx).api,
        steam_prefix,
    }
}

pub(crate) fn ctx_for<'a>(inputs: &'a PlanInputs, rt: &'a InstalledRuntime) -> Ctx<'a> {
    Ctx {
        inputs,
        runtime: rt,
        bitness: inputs.scan.as_ref().and_then(|s| s.bitness),
        recipe_rev: crate::planner::recipe_rev(&inputs.config),
    }
}

/// Whether `role` is the Steam client's prefix.
pub(crate) fn is_steam_prefix(role: &PrefixRole) -> bool {
    matches!(role, PrefixRole::SteamClient { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rt8_from_prefix_ids() {
        assert_eq!(rt8_of("steam-1a2b3c4d-67e29fb3"), Some("67e29fb3"));
        assert_eq!(rt8_of("g-fallout-shelter-67e29fb3"), Some("67e29fb3"));
        assert_eq!(rt8_of("x-io.github.foo"), None);
    }
}
