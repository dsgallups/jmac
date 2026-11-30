//! The renderer chain (ARCHITECTURE §10.2, §10.4): candidates from the selection table and the
//! config layers in precedence order, then the §10.4 filters. Every dropped candidate becomes a
//! `Rejection` ("Why this renderer?").
//!
//! **Precedence** (§10.4, `Layer::rank`): user override > learned winner > recipe (with
//! variants) > engine profile > table default. A per-API chain in the config whose layer is above
//! `Global` comes first, then the table's steps it does not name (so a forced head or a recipe's
//! favourite keeps the default fallbacks behind it). A valid learned winner moves to the head,
//! unless the user's own chain is in force.

use wtm_model::catalog::{ChainStep, SelectionFile};
use wtm_model::{
    ArtifactId, ArtifactKind, ArtifactRef, Bitness, GfxApi, InstallStrategy, InstalledArtifact,
    InstalledRuntime, LaneCaps, LaneCapsReq, LaneId, Layer, PlanInputs, RejectReason, Rejection,
    RendererChoice, RendererId, RendererKind, RendererSpec, SessionKind, Tier, UnixPath,
    VulkanDriverPref, VulkanHosting,
};

/// What the chain is built for.
pub(crate) struct Ctx<'a> {
    pub inputs: &'a PlanInputs,
    pub runtime: &'a InstalledRuntime,
    /// The entry exe's bitness; `None` = unknown (no bitness filter; x64 rows).
    pub bitness: Option<Bitness>,
    /// `<recipe id>@<rev>` of the config, for the learned winner's key.
    pub recipe_rev: Option<String>,
}

impl Ctx<'_> {
    fn lane(&self) -> &LaneId {
        &self.runtime.spec.lane
    }

    fn caps(&self) -> &LaneCaps {
        &self.runtime.spec.caps
    }

    fn row_bitness(&self) -> Bitness {
        self.bitness.unwrap_or(Bitness::X64)
    }

    pub(crate) fn spec(&self, id: &RendererId) -> Option<&RendererSpec> {
        self.inputs.catalog.renderers.iter().find(|r| &r.id == id)
    }

    fn experimental_ok(&self) -> bool {
        self.inputs.config.graphics.experimental_ok.value
    }
}

/// One chain step before the filters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub renderer: RendererId,
    /// The Vulkan driver the selection step names (`moltenvk-1.4.2`).
    pub vulkan_driver: Option<RendererId>,
    /// The API this step renders: the game's, or the engine switch's target.
    pub api: GfxApi,
    /// Engine switch arguments (`-dx11`) when the step renders another API than the game's.
    pub api_switch: Vec<String>,
    pub why: Layer,
    /// In the `never` list of a row the step came through.
    pub never: bool,
}

/// A step that passed every filter, with what env assembly and provenance need.
#[derive(Debug, Clone)]
pub(crate) struct Accepted<'a> {
    pub choice: RendererChoice,
    pub spec: &'a RendererSpec,
    /// The renderer artifact's (or the import's) installed root; `None` for Wine builtins.
    pub root: Option<UnixPath>,
    /// `VK_DRIVER_FILES` for the paired Vulkan driver (lanes with a Vulkan loader only).
    pub icd: Option<(RendererId, UnixPath)>,
    /// The artifacts this step uses (renderer, import, Vulkan driver).
    pub artifacts: Vec<ArtifactRef>,
}

/// The chosen API, its filtered chain and every rejection.
#[derive(Debug, Clone)]
pub(crate) struct Selection<'a> {
    /// `None` when the scan found no graphics API (a console tool): no chain at all.
    pub api: Option<GfxApi>,
    pub chain: Vec<Accepted<'a>>,
    pub rejected: Vec<Rejection>,
}

/// The selection table's chain for `api`/`bitness`, expanded: an engine switch continues with the
/// switch target's row (its steps carry `switch_args`), and ends the chain when no engine switch
/// is known (`graphics.api_switch` is empty), because the game cannot change API by itself.
pub(crate) fn table(
    selection: &SelectionFile,
    api: GfxApi,
    bitness: Bitness,
    switch_args: &[String],
) -> Vec<Candidate> {
    let mut out = Vec::new();
    if let Some(row) = selection.row(api, bitness) {
        expand(
            selection,
            &row.chain,
            &row.never,
            api,
            bitness,
            switch_args,
            &[],
            &mut out,
            0,
        );
    }
    out
}

#[allow(clippy::too_many_arguments)] // a private recursive helper
fn expand(
    selection: &SelectionFile,
    steps: &[ChainStep],
    never: &[RendererId],
    api: GfxApi,
    bitness: Bitness,
    switch_args: &[String],
    current_switch: &[String],
    out: &mut Vec<Candidate>,
    depth: u8,
) {
    let mut switched = false;
    for step in steps {
        match step {
            ChainStep::Renderer {
                id, vulkan_driver, ..
            } => out.push(Candidate {
                renderer: id.clone(),
                vulkan_driver: vulkan_driver.clone(),
                api,
                api_switch: current_switch.to_vec(),
                why: Layer::Global,
                never: never.contains(id),
            }),
            ChainStep::EngineSwitch { .. } => {
                // No known switch (or a second one): a game cannot change API by itself.
                if switch_args.is_empty() || !current_switch.is_empty() {
                    return;
                }
                switched = true;
            }
            ChainStep::Api { api: next } => {
                if !switched || depth >= 3 {
                    return;
                }
                if let Some(row) = selection.row(*next, bitness) {
                    let mut nevers = never.to_vec();
                    nevers.extend(row.never.iter().cloned());
                    expand(
                        selection,
                        &row.chain,
                        &nevers,
                        *next,
                        bitness,
                        switch_args,
                        switch_args,
                        out,
                        depth + 1,
                    );
                }
            }
        }
    }
}

/// The engine switch's target API in `api`'s row, if the row has one.
fn switch_target(selection: &SelectionFile, api: GfxApi, bitness: Bitness) -> Option<GfxApi> {
    selection.row(api, bitness).and_then(|row| {
        row.chain.iter().find_map(|s| match s {
            ChainStep::EngineSwitch { to } => Some(*to),
            _ => None,
        })
    })
}

/// The candidates for `api`, in precedence order, de-duplicated by renderer id.
pub(crate) fn candidates(ctx: &Ctx<'_>, api: GfxApi) -> Vec<Candidate> {
    let sel = &ctx.inputs.catalog.selection;
    let gfx = &ctx.inputs.config.graphics;
    let bitness = ctx.row_bitness();
    let switch_args = &gfx.api_switch.value;
    let defaults = table(sel, api, bitness, switch_args);
    let never: Vec<RendererId> = sel
        .row(api, bitness)
        .map(|r| r.never.clone())
        .unwrap_or_default();
    let configured = gfx.chains.get(&api).filter(|e| e.layer != Layer::Global);
    let mut list: Vec<Candidate> = Vec::new();
    if let Some(chain) = configured {
        let to = switch_target(sel, api, bitness);
        for id in &chain.value {
            let default = defaults.iter().find(|c| &c.renderer == id);
            let spec = ctx.spec(id);
            let (step_api, step_switch) = match (spec, default) {
                (Some(s), _) if s.apis.contains(&api) => (api, Vec::new()),
                (_, Some(d)) => (d.api, d.api_switch.clone()),
                (Some(s), None) => match to {
                    Some(t) if !switch_args.is_empty() && s.apis.contains(&t) => {
                        (t, switch_args.clone())
                    }
                    _ => (api, Vec::new()),
                },
                (None, None) => (api, Vec::new()),
            };
            list.push(Candidate {
                renderer: id.clone(),
                vulkan_driver: default.and_then(|d| d.vulkan_driver.clone()),
                api: step_api,
                api_switch: step_switch,
                why: chain.layer.clone(),
                never: never.contains(id) || default.is_some_and(|d| d.never),
            });
        }
    }
    list.extend(defaults);
    dedup(&mut list);
    let user_chain = configured.is_some_and(|c| c.layer == Layer::User);
    if !user_chain && let Some(w) = learned(ctx) {
        // A learned winner is a step of the chain that produced it (§10.5): only a renderer
        // that is still a candidate moves to the head.
        if let Some(i) = list.iter().position(|c| c.renderer == w.renderer) {
            let mut c = list.remove(i);
            c.why = Layer::Learned;
            if w.vulkan_driver.is_some() {
                c.vulkan_driver = w.vulkan_driver.clone();
            }
            list.insert(0, c);
        }
    }
    list
}

fn dedup(list: &mut Vec<Candidate>) {
    let mut seen: Vec<RendererId> = Vec::new();
    list.retain(|c| {
        if seen.contains(&c.renderer) {
            false
        } else {
            seen.push(c.renderer.clone());
            true
        }
    });
}

/// The learned winner's renderer and driver, when its key matches this launch: the same game,
/// build fingerprint, runtime build and recipe revision (§10.4: a new recipe revision outranks a
/// winner learned under the old one), and for an imported renderer the same import (M4 contracts
/// A5: a D3DMetal 3.0 winner does not carry over to a 4.0b3 import).
pub(crate) struct LearnedStep {
    pub renderer: RendererId,
    pub vulkan_driver: Option<RendererId>,
}

pub(crate) fn learned(ctx: &Ctx<'_>) -> Option<LearnedStep> {
    let w = ctx.inputs.learned.as_ref()?;
    let game = ctx.inputs.game.as_ref()?;
    let install = game.install.as_ref()?;
    let k = &w.key;
    let import = ctx
        .spec(&k.renderer)
        .filter(|s| s.kind == RendererKind::Imported)
        .and_then(|s| import(ctx, s))
        .map(|a| a.artifact.sha256);
    (k.game == game.id
        && k.fingerprint == install.fingerprint
        && k.runtime == ctx.runtime.spec.artifact.sha256
        && k.recipe_rev == ctx.recipe_rev
        && k.renderer_digest == import)
        .then(|| LearnedStep {
            renderer: k.renderer.clone(),
            vulkan_driver: k.vulkan_driver.clone(),
        })
}

/// The order in which a game's APIs are tried (§10.2 "Several APIs in one game"): APIs with a
/// recipe (or higher) chain first, then D3D12 if D3DMetal is ready, then the highest API with a
/// viable renderer (`GfxApi` order: D3D11, D3D10, D3D9, …), D3D12 on the Vulkan path last.
pub(crate) fn api_order(ctx: &Ctx<'_>) -> Vec<GfxApi> {
    let Some(scan) = ctx.inputs.scan.as_ref() else {
        return Vec::new();
    };
    let recipe_rank = Layer::Recipe {
        id: String::new(),
        rev: String::new(),
    }
    .rank();
    let mut order: Vec<GfxApi> = Vec::new();
    for api in &scan.apis {
        let chain = ctx.inputs.config.graphics.chains.get(api);
        if chain.is_some_and(|e| e.layer.rank() >= recipe_rank) {
            order.push(*api);
        }
    }
    if scan.apis.contains(&GfxApi::D3d12) && d3dmetal_ready(ctx) {
        order.push(GfxApi::D3d12);
    }
    order.extend(scan.apis.iter().copied().filter(|a| *a != GfxApi::D3d12));
    if scan.apis.contains(&GfxApi::D3d12) {
        order.push(GfxApi::D3d12);
    }
    let mut seen = Vec::new();
    order.retain(|a| {
        let new = !seen.contains(a);
        seen.push(*a);
        new
    });
    order
}

/// Whether an imported renderer (D3DMetal) passes every filter for D3D12.
fn d3dmetal_ready(ctx: &Ctx<'_>) -> bool {
    ctx.inputs
        .catalog
        .renderers
        .iter()
        .filter(|r| r.kind == RendererKind::Imported && r.apis.contains(&GfxApi::D3d12))
        .any(|r| {
            let c = Candidate {
                renderer: r.id.clone(),
                vulkan_driver: None,
                api: GfxApi::D3d12,
                api_switch: Vec::new(),
                why: Layer::Global,
                never: false,
            };
            filter(ctx, &c).is_ok()
        })
}

/// Selects the API and builds its filtered chain. A chain that ends up empty is returned as is
/// (with its rejections); the caller turns it into `PlanError::NoViableRenderer`.
pub(crate) fn select<'a>(ctx: &Ctx<'a>) -> Selection<'a> {
    let mut first: Option<Selection<'a>> = None;
    for api in api_order(ctx) {
        let s = select_api(ctx, api);
        if !s.chain.is_empty() {
            return s;
        }
        first.get_or_insert(s);
    }
    first.unwrap_or(Selection {
        api: None,
        chain: Vec::new(),
        rejected: Vec::new(),
    })
}

pub(crate) fn select_api<'a>(ctx: &Ctx<'a>, api: GfxApi) -> Selection<'a> {
    let mut chain = Vec::new();
    let mut rejected = Vec::new();
    for c in candidates(ctx, api) {
        match filter(ctx, &c) {
            Ok(a) => chain.push(a),
            Err(reason) => rejected.push(Rejection {
                renderer: c.renderer.clone(),
                reason,
            }),
        }
    }
    Selection {
        api: Some(api),
        chain,
        rejected,
    }
}

/// Whether `spec` is a Wine builtin that draws through Wine's `opengl32` (wined3d-GL:
/// `WINE_D3D_CONFIG=renderer=gl`, §10.2 D3D9/D3D8/D3D7/DirectDraw rows).
pub(crate) fn renders_through_opengl(spec: &RendererSpec) -> bool {
    spec.kind == RendererKind::Builtin
        && spec.env.iter().any(|q| {
            q.key == "WINE_D3D_CONFIG" && q.value.split(',').any(|v| v.trim() == "renderer=gl")
        })
}

/// The OpenGL implementation a wined3d-GL launch draws through (R30, the frame cap; see
/// `pacing.rs`): the first viable step of this game's OpenGL chain (the §10.2 OpenGL row, or a
/// recipe/user `graphics.opengl` chain) when it is a GL module with its own files (WineMetalGL,
/// Metal-paced). `None` when that step is Wine's own `opengl32` (Apple GL) or nothing is viable.
pub(crate) fn gl_module<'a>(ctx: &Ctx<'a>) -> Option<Accepted<'a>> {
    select_api(ctx, GfxApi::OpenGl)
        .chain
        .into_iter()
        .next()
        .filter(|a| a.spec.kind != RendererKind::Builtin && a.root.is_some())
}

/// A renderer id the catalog does not know (a recipe or user chain naming a renderer that is not
/// seeded, such as d9vk, CCR-0.5-1): neither installed nor installable.
fn not_installed(id: &RendererId) -> RejectReason {
    match ArtifactId::new(format!("renderer/{id}")) {
        Ok(artifact) => RejectReason::NotInstalled { artifact },
        // Unreachable: a renderer id is always a valid artifact name (same charset, shorter).
        Err(_) => RejectReason::Never,
    }
}

/// Whether `id` is one of Wine's own wined3d renderers (§10.3: no 32-bit wined3d where
/// `wow64_wined3d_stable` is false; applied per bitness here, CCR-0.5-3 item 6).
fn is_wined3d(spec: &RendererSpec) -> bool {
    spec.kind == RendererKind::Builtin && spec.id.as_str().starts_with("wined3d")
}

/// Names the lane capabilities `req` asks for and the lane lacks.
fn missing_caps(req: &LaneCapsReq, lane: &LaneId, caps: &LaneCaps) -> String {
    let mut m: Vec<String> = Vec::new();
    if !req.lanes.is_empty() && !req.lanes.contains(lane) {
        let lanes: Vec<&str> = req.lanes.iter().map(LaneId::as_str).collect();
        m.push(format!("lane in {}", lanes.join("|")));
    }
    let mut flag = |name: &str, want: Option<bool>, have: bool| {
        if want.is_some_and(|w| w != have) {
            m.push(format!("{name}={}", !have));
        }
    };
    flag("msync", req.msync, caps.msync);
    flag(
        "macdrv_functions",
        req.macdrv_functions,
        caps.macdrv_functions,
    );
    flag(
        "wow64_wined3d_stable",
        req.wow64_wined3d_stable,
        caps.wow64_wined3d_stable,
    );
    flag("self_contained", req.self_contained, caps.self_contained);
    if let Some(v) = req.cx_prepend
        && !caps.cx_prepend_vars.contains(&v)
    {
        m.push(v.env_key().to_owned());
    }
    m.join(",")
}

/// The installed copy of `aref` (the same build), if any.
fn installed<'i>(ctx: &'i Ctx<'_>, aref: &ArtifactRef) -> Option<&'i InstalledArtifact> {
    ctx.inputs
        .installed
        .artifact(&aref.id)
        .filter(|a| a.artifact.sha256 == aref.sha256)
}

/// The user's import for an imported renderer (`imported/<renderer id>…`, §8.4).
fn import<'i>(ctx: &'i Ctx<'_>, spec: &RendererSpec) -> Option<&'i InstalledArtifact> {
    ctx.inputs.installed.artifacts.iter().find(|a| {
        a.kind == ArtifactKind::Imported && a.artifact.id.name().starts_with(spec.id.as_str())
    })
}

fn known_broken(ctx: &Ctx<'_>, artifact: &ArtifactId) -> Option<RejectReason> {
    let build = &ctx.inputs.host.macos_build;
    ctx.inputs
        .catalog
        .macos
        .broken(artifact, build)
        .map(|_| RejectReason::KnownBroken {
            macos_build: build.clone(),
        })
}

/// The §10.4 filters, in a fixed order so the reason is deterministic.
pub(crate) fn filter<'a>(ctx: &Ctx<'a>, c: &Candidate) -> Result<Accepted<'a>, RejectReason> {
    let inputs = ctx.inputs;
    let rt = &ctx.runtime.spec;
    let Some(spec) = inputs.catalog.renderers.iter().find(|r| r.id == c.renderer) else {
        return Err(not_installed(&c.renderer));
    };
    if c.never {
        return Err(RejectReason::Never);
    }
    if spec.kind == RendererKind::VulkanDriver || !spec.apis.contains(&c.api) {
        return Err(RejectReason::ApiUnsupported { api: c.api });
    }
    if let Some(b) = ctx.bitness
        && !spec.bitness.contains(&b)
    {
        return Err(RejectReason::Bitness { needed: b });
    }
    if ctx.bitness == Some(Bitness::X86) && is_wined3d(spec) && !ctx.caps().wow64_wined3d_stable {
        return Err(RejectReason::LaneCaps {
            lane: ctx.lane().clone(),
            missing: "wow64_wined3d_stable".into(),
        });
    }
    if let Some(a) = spec.unix_arch
        && a != rt.unix_arch
    {
        return Err(RejectReason::UnixArch {
            renderer: a,
            runtime: rt.unix_arch,
        });
    }
    if !spec.needs.satisfied_by(ctx.lane(), ctx.caps()) {
        return Err(RejectReason::LaneCaps {
            lane: ctx.lane().clone(),
            missing: missing_caps(&spec.needs, ctx.lane(), ctx.caps()),
        });
    }
    let strategy = match spec.strategy_for(ctx.lane(), ctx.caps()) {
        // A runtime clone (D3DMetal on lanes without CX variables) needs a cloned runtime
        // artifact, which no WP builds yet (WP-2.4): not offered.
        None | Some(InstallStrategy::RuntimeClone { .. }) => {
            return Err(RejectReason::NoStrategy {
                lane: ctx.lane().clone(),
            });
        }
        Some(s) => s.clone(),
    };
    if spec.tier == Tier::Experimental && !ctx.experimental_ok() {
        return Err(RejectReason::Experimental);
    }
    if matches!(inputs.kind, SessionKind::Export(_))
        && matches!(spec.tier, Tier::Experimental | Tier::UserImported)
    {
        return Err(RejectReason::Licence {
            reason: format!(
                "{} is not redistributable: exports drop {} renderers (§15.4)",
                spec.id,
                if spec.tier == Tier::UserImported {
                    "imported"
                } else {
                    "experimental"
                }
            ),
        });
    }
    let mut artifacts = Vec::new();
    let root = if spec.kind == RendererKind::Imported {
        let Some(imp) = import(ctx, spec) else {
            return Err(RejectReason::NotImported);
        };
        artifacts.push(imp.artifact.clone());
        Some(imp.root.clone())
    } else if let Some(aref) = &spec.artifact {
        let Some(inst) = installed(ctx, aref) else {
            return Err(RejectReason::NotInstalled {
                artifact: aref.id.clone(),
            });
        };
        if let Some(r) = known_broken(ctx, &aref.id) {
            return Err(r);
        }
        artifacts.push(aref.clone());
        Some(inst.root.clone())
    } else {
        None
    };
    if let Some(report) = &inputs.template_report
        && report.runtime == rt.artifact
        && let Some(failed) = report
            .results
            .iter()
            .find(|r| !r.passed && r.renderer.as_ref() == Some(&spec.id))
    {
        return Err(RejectReason::ValidationFailed {
            canary: Some(failed.canary.clone()),
        });
    }
    let (driver, icd) = match vulkan_driver(ctx, spec, c.vulkan_driver.as_ref())? {
        Some(d) => {
            artifacts.extend(d.artifact.clone());
            (Some(d.id.clone()), d.icd.map(|p| (d.id, p)))
        }
        None => (None, None),
    };
    Ok(Accepted {
        choice: RendererChoice {
            renderer: spec.id.clone(),
            vulkan_driver: driver,
            strategy,
            api_switch: c.api_switch.clone(),
            why: c.why.clone(),
        },
        spec,
        root,
        icd,
        artifacts,
    })
}

/// A usable Vulkan driver.
pub(crate) struct Driver {
    pub id: RendererId,
    /// `<driver root>/<icd>`: `VK_DRIVER_FILES` on lanes with a Vulkan loader.
    pub icd: Option<UnixPath>,
    pub artifact: Option<ArtifactRef>,
}

/// Whether a driver id matches `graphics.vulkan_driver` (`moltenvk-1.4.2`, `moltenvk-fork-1.4.3`,
/// `kosmickrisp-…`).
fn matches_pref(id: &RendererId, pref: VulkanDriverPref) -> bool {
    let s = id.as_str();
    match pref {
        VulkanDriverPref::Moltenvk => s.starts_with("moltenvk-") && !s.starts_with("moltenvk-fork"),
        VulkanDriverPref::MoltenvkFork => s.starts_with("moltenvk-fork"),
        VulkanDriverPref::Kosmickrisp => s.starts_with("kosmickrisp"),
    }
}

/// Checks one Vulkan driver.
fn usable_driver(ctx: &Ctx<'_>, id: &RendererId) -> Option<Driver> {
    let d = ctx.spec(id)?;
    if d.kind != RendererKind::VulkanDriver {
        return None;
    }
    if d.tier == Tier::Experimental && !ctx.experimental_ok() {
        return None;
    }
    if matches!(ctx.inputs.kind, SessionKind::Export(_)) && d.tier != Tier::Stable {
        return None;
    }
    if d.unix_arch.is_some_and(|a| a != ctx.runtime.spec.unix_arch) {
        return None;
    }
    let (root, artifact) = match &d.artifact {
        Some(aref) => {
            let inst = installed(ctx, aref)?;
            if known_broken(ctx, &aref.id).is_some() {
                return None;
            }
            (Some(inst.root.clone()), Some(aref.clone()))
        }
        None => (None, None),
    };
    let icd = match (&root, &d.icd) {
        (Some(r), Some(icd)) => Some(r.join(icd)),
        _ => None,
    };
    Some(Driver {
        id: d.id.clone(),
        icd,
        artifact,
    })
}

/// The Vulkan driver for `spec`: the preferred one if the config chose it above `Global`, then
/// the selection step's, then the renderer's candidates in order. `Ok(None)` for renderers that
/// need none, and on lanes that link MoltenVK directly (dappermint: `VK_DRIVER_FILES` has no
/// effect, the runtime's own MoltenVK is used).
fn vulkan_driver(
    ctx: &Ctx<'_>,
    spec: &RendererSpec,
    step: Option<&RendererId>,
) -> Result<Option<Driver>, RejectReason> {
    let Some(req) = &spec.vulkan_driver else {
        return Ok(None);
    };
    if matches!(ctx.runtime.spec.vulkan, VulkanHosting::DirectMoltenVk {}) {
        return Ok(None);
    }
    let pref = &ctx.inputs.config.graphics.vulkan_driver;
    let mut order: Vec<&RendererId> = Vec::new();
    if pref.layer != Layer::Global {
        order.extend(
            req.candidates
                .iter()
                .filter(|c| matches_pref(c, pref.value)),
        );
    }
    order.extend(step);
    order.extend(req.candidates.iter());
    for id in order {
        if !req.candidates.contains(id) && Some(id) != step {
            continue;
        }
        if let Some(d) = usable_driver(ctx, id) {
            return Ok(Some(d));
        }
    }
    Err(RejectReason::NoVulkanDriver)
}

/// The driver `VK_DRIVER_FILES` points at when the chosen renderer brings none (DXMT, wined3d-GL):
/// every lane with a Vulkan loader pins the stable MoltenVK ICD (§8.3), honouring
/// `graphics.vulkan_driver`.
pub(crate) fn default_driver(ctx: &Ctx<'_>) -> Option<Driver> {
    if !matches!(ctx.runtime.spec.vulkan, VulkanHosting::Loader { .. }) {
        return None;
    }
    let pref = ctx.inputs.config.graphics.vulkan_driver.value;
    let drivers: Vec<&RendererSpec> = ctx
        .inputs
        .catalog
        .renderers
        .iter()
        .filter(|r| r.kind == RendererKind::VulkanDriver)
        .collect();
    drivers
        .iter()
        .filter(|r| matches_pref(&r.id, pref))
        .chain(drivers.iter().filter(|r| r.tier == Tier::Stable))
        .find_map(|r| usable_driver(ctx, &r.id))
}
