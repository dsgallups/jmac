//! The pre-launch canary probe (ARCHITECTURE §10.6).
//!
//! Owner: WP-4.1 (Team Graphics). Core pre-declared [`ProbeKey`] and [`ProbeCase`] in M4 Wave 0
//! (contracts C2); WP-4.1 adds the rules. The sessions composer (WP-4.2) runs the probe that
//! `library::launch_attempt` says is owed, in `prefix::throwaway_clone` (WP-4.7).
//!
//! Before a game's first launch on a renderer this Mac has not validated, the launch path runs
//! the matching test app (`d3d11tri.exe --frames 60 --width 320 --height 180`, 3–5 s, windowed)
//! in a throwaway clone of the game's prefix. A failed probe skips to the next candidate without
//! risking the game's state; the same probes form the post-macOS-update check.
//!
//! - **Validated for what** ([`ProbeKey`]): the renderer (with its Vulkan driver), the API and
//!   bitness it renders, the macOS build, and the sha256 of the **step's own** artifact set (the
//!   runtime, its dylib providers, the renderer's archive or import, its Vulkan driver and, under
//!   wined3d-GL, the GL module it draws through, R30). Not the whole plan's `artifact_set_hash`:
//!   that covers every chain step, so rejecting a renderer for its failed probe would change it
//!   and bring the renderer back. A renderer, runtime or macOS update changes the key, so the
//!   probe runs again.
//! - **Which app** ([`probe_case`]): by the API the step renders and the game's bitness
//!   (`<app>.exe` x64, `<app>32.exe` x86): D3D12 `d3d12tri`, D3D11/10 `d3d11tri`, D3D9 `d3d9tri`,
//!   D3D8/7 `d3d8tri`, DirectDraw `ddrawtri`, OpenGL `gltri`, Vulkan `vktri`. A step with no test
//!   app owes no probe: today only x64 DirectDraw, because `testapps/Makefile` builds `ddrawtri`
//!   for i686 only (DirectDraw titles and cnc-ddraw's `ddraw.dll` are 32-bit). Probing it would
//!   start a file that is not there, and its failure would read as the renderer's
//!   (`validation_failed` for every game with that key on this Mac). `tests/self_healing.rs`
//!   checks every app `probe_case` can name against the Makefile's `X64`/`X86` lists.
//! - **How it runs** ([`probe_inputs`]): a `SessionKind::Canary` plan in the clone, the step's
//!   renderer forced at the user layer, the compiled-in defaults otherwise (a probe validates the
//!   renderer on this Mac, for every game), no Steam, no learned winner, no shim. The probe is a
//!   test app, not the game: its plan names the game `probe:<app stem>-<renderer>`
//!   ([`probe_game_id`]), so its session is never journaled as the game's (the game's last
//!   session, its DRM reroute and its session-dir retention stay the game's own).
//! - **What a verdict does** ([`apply_probes`]): failed probes whose key still holds become failed
//!   `CanaryResult`s in `PlanInputs.template_report`, so `plan()` rejects the renderer
//!   (`validation_failed`, naming the probe) and starts at the next candidate.
//! - **Re-validation** ([`forget_probes`]): a failed verdict is not final. `canary --game` plans
//!   without this Mac's verdicts, so it probes the step again (a renderer named with `--renderer`,
//!   or the head of the chain) and the new verdict replaces the old one (same key). The probe's
//!   own plan ignores its earlier verdict too ([`probe_inputs`]).

use crate::chain::{self, Ctx};
use crate::learn::ProbeRecord;
use crate::route::{ctx_for, installed_runtime};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use wtm_model::{
    ApiProfile, ArtifactKind, ArtifactRef, Bitness, CanaryId, CanaryResult, Digest, DrmKind,
    Effective, EffectiveConfig, EntryPoint, FallbackCursor, GameView, GfxApi, Installation,
    InstalledPrefix, LaunchArgs, LaunchOptions, LaunchPlan, Layer, Origin, PlanInputs, Platform,
    RelPath, RendererId, RendererKind, SessionKind, UnixPath, ValidationReport, VulkanDriverPref,
};

/// The frames and window of a probe (§10.6: 3–5 s, windowed, small).
pub const PROBE_ARGS: [&str; 6] = ["--frames", "60", "--width", "320", "--height", "180"];

/// Where `probe_inputs` says the probe's settings come from.
pub const PROBE_ORIGIN: (&str, &str) = ("probe", "graphics");

/// What a probe verdict holds for.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeKey {
    pub renderer: RendererId,
    pub vulkan_driver: Option<RendererId>,
    /// The API the step renders (an engine-switched step: the switch target).
    pub api: GfxApi,
    pub bitness: Bitness,
    /// `artifact_set_hash` of the step's own artifacts (see the module docs).
    pub artifacts: Digest,
    /// `HostFacts.macos_build`: a macOS update re-probes.
    pub macos_build: String,
}

/// One probe to run before the launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeCase {
    pub key: ProbeKey,
    /// `probe-<app stem>-<renderer>` (`probe-d3d11tri-dxmt-0.80`).
    pub canary: CanaryId,
    /// The test app's file name (`d3d11tri.exe`, `d3d9tri32.exe`).
    pub app: String,
    pub args: Vec<String>,
}

/// The test app's file name for `api` at `bitness`. The name is always formed; whether
/// `testapps` builds it is `has_probe_app`'s (x64 DirectDraw has none), and [`probe_case`]
/// only names apps that exist.
pub fn probe_app(api: GfxApi, bitness: Bitness) -> String {
    let stem = match api {
        GfxApi::D3d12 => "d3d12tri",
        GfxApi::D3d11 | GfxApi::D3d10 => "d3d11tri",
        GfxApi::D3d9 => "d3d9tri",
        GfxApi::D3d8 | GfxApi::D3d7 => "d3d8tri",
        GfxApi::Ddraw => "ddrawtri",
        GfxApi::OpenGl => "gltri",
        GfxApi::Vulkan => "vktri",
    };
    match bitness {
        Bitness::X64 => format!("{stem}.exe"),
        Bitness::X86 => format!("{stem}32.exe"),
    }
}

/// Whether `testapps/Makefile` builds the test app for `api` at `bitness`: all but x64
/// DirectDraw (`ddrawtri` is i686 only; see the module docs).
fn has_probe_app(api: GfxApi, bitness: Bitness) -> bool {
    !matches!((api, bitness), (GfxApi::Ddraw, Bitness::X64))
}

/// The installed copy of `aref` in the same build.
fn installed_build<'i>(inputs: &'i PlanInputs, aref: &ArtifactRef) -> Option<&'i ArtifactRef> {
    inputs
        .installed
        .artifact(&aref.id)
        .filter(|a| a.artifact.sha256 == aref.sha256)
        .map(|a| &a.artifact)
}

/// The artifacts a launch on `renderer` (with `driver`) uses, without the rest of the chain.
fn step_artifacts<'i>(
    ctx: &Ctx<'i>,
    renderer: &RendererId,
    driver: Option<&RendererId>,
) -> Option<Vec<ArtifactRef>> {
    let inputs = ctx.inputs;
    let spec = ctx.spec(renderer)?;
    let rt = &ctx.runtime.spec;
    let mut out = vec![rt.artifact.clone()];
    for req in &rt.requires {
        if let Some(p) = inputs
            .installed
            .runtimes
            .iter()
            .find(|i| i.spec.artifact.id == req.artifact)
        {
            out.push(p.spec.artifact.clone());
        }
    }
    if spec.kind == RendererKind::Imported {
        let imp = inputs.installed.artifacts.iter().find(|a| {
            a.kind == ArtifactKind::Imported && a.artifact.id.name().starts_with(spec.id.as_str())
        })?;
        out.push(imp.artifact.clone());
    } else if let Some(aref) = &spec.artifact {
        out.push(installed_build(inputs, aref)?.clone());
    }
    if let Some(d) = driver.and_then(|d| ctx.spec(d))
        && let Some(aref) = &d.artifact
    {
        out.push(installed_build(inputs, aref)?.clone());
    }
    if chain::renders_through_opengl(spec)
        && let Some(gl) = chain::gl_module(ctx)
    {
        out.extend(gl.artifacts.iter().cloned());
    }
    Some(out)
}

/// The API `renderer` renders for a game of `api`: the game's, or (an engine-switched step) the
/// first API the renderer has.
fn step_api(ctx: &Ctx<'_>, renderer: &RendererId, api: GfxApi) -> Option<GfxApi> {
    let spec = ctx.spec(renderer)?;
    if spec.apis.contains(&api) {
        Some(api)
    } else {
        spec.apis.iter().next().copied()
    }
}

/// The probe key of `renderer` (with `driver`) for the launch `inputs` describe (the prefix's
/// runtime, the scan's bitness, x64 when unknown). `None` when the renderer or one of its
/// artifacts is unknown or not installed in that build (nothing to probe).
pub fn probe_key_for(
    inputs: &PlanInputs,
    renderer: &RendererId,
    driver: Option<&RendererId>,
    api: GfxApi,
) -> Option<ProbeKey> {
    let prefix = inputs.prefix.as_ref()?;
    let rt = installed_runtime(inputs, &prefix.meta.runtime)?;
    let ctx = ctx_for(inputs, rt);
    let artifacts = step_artifacts(&ctx, renderer, driver)?;
    Some(ProbeKey {
        renderer: renderer.clone(),
        vulkan_driver: driver.cloned(),
        api: step_api(&ctx, renderer, api)?,
        bitness: ctx.bitness.unwrap_or(Bitness::X64),
        artifacts: crate::hash::artifact_set_hash(&artifacts),
        macos_build: inputs.host.macos_build.clone(),
    })
}

/// The game's API in `inputs` that `plan` chose (the first scanned API the chosen step renders,
/// directly or through an engine switch).
fn plan_api(inputs: &PlanInputs, plan: &LaunchPlan) -> Option<GfxApi> {
    let choice = plan.chosen_choice()?;
    let scan = inputs.scan.as_ref()?;
    let spec = inputs
        .catalog
        .renderers
        .iter()
        .find(|r| r.id == choice.renderer)?;
    scan.apis
        .iter()
        .copied()
        .find(|a| spec.apis.contains(a))
        .or_else(|| scan.apis.iter().next().copied())
}

/// The probe `plan`'s chosen step needs before this launch: `None` when it is not a game launch,
/// has no renderer, has no test app (x64 DirectDraw), or this Mac already has a verdict for the
/// step's key in `probes`.
pub fn probe_case(
    inputs: &PlanInputs,
    plan: &LaunchPlan,
    probes: &[ProbeRecord],
) -> Option<ProbeCase> {
    if !matches!(inputs.kind, SessionKind::Game) {
        return None;
    }
    let choice = plan.chosen_choice()?;
    let api = plan_api(inputs, plan)?;
    let key = probe_key_for(inputs, &choice.renderer, choice.vulkan_driver.as_ref(), api)?;
    if probes.iter().any(|p| p.key == key) {
        return None;
    }
    if !has_probe_app(key.api, key.bitness) {
        return None;
    }
    let app = probe_app(key.api, key.bitness);
    let stem = app.trim_end_matches(".exe");
    let canary = CanaryId::new(format!("probe-{stem}-{}", key.renderer)).ok()?;
    Some(ProbeCase {
        canary,
        app,
        args: PROBE_ARGS.iter().map(|s| (*s).to_owned()).collect(),
        key,
    })
}

/// The `graphics.vulkan_driver` family of a driver id.
fn driver_pref(id: &RendererId) -> Option<VulkanDriverPref> {
    let s = id.as_str();
    if s.starts_with("moltenvk-fork") {
        Some(VulkanDriverPref::MoltenvkFork)
    } else if s.starts_with("moltenvk") {
        Some(VulkanDriverPref::Moltenvk)
    } else if s.starts_with("kosmickrisp") {
        Some(VulkanDriverPref::Kosmickrisp)
    } else {
        None
    }
}

/// The game id a probe's plan and session carry: `probe:<app stem>-<renderer>`
/// (`probe:d3d11tri-dxmt-0.80`), never the game's (see the module docs).
pub fn probe_game_id(case: &ProbeCase) -> Option<wtm_model::GameId> {
    let name = case.canary.as_str();
    wtm_model::GameId::new(format!(
        "probe:{}",
        name.strip_prefix("probe-").unwrap_or(name)
    ))
    .ok()
}

/// The inputs of `case`'s probe: the test app `app_dir/<case.app>` in `clone` (a throwaway clone
/// of the game's prefix), the step's renderer forced at the user layer (with its driver, and the
/// experimental tier allowed when the game allowed it), the compiled-in defaults otherwise. The
/// game is [`probe_game_id`]'s; the template report keeps the prefix's own canaries but not this
/// probe's earlier verdict (re-validation).
pub fn probe_inputs(
    inputs: &PlanInputs,
    case: &ProbeCase,
    clone: InstalledPrefix,
    app_dir: &UnixPath,
) -> Option<PlanInputs> {
    let user = |key: &str| Origin::new(PROBE_ORIGIN.0, key);
    let mut config = EffectiveConfig::builtin_defaults();
    config.graphics.chains.insert(
        case.key.api,
        Effective::new(
            vec![case.key.renderer.clone()],
            Layer::User,
            user(PROBE_ORIGIN.1),
        ),
    );
    if let Some(pref) = case.key.vulkan_driver.as_ref().and_then(driver_pref) {
        config.graphics.vulkan_driver = Effective::new(pref, Layer::User, user("vulkan_driver"));
    }
    if inputs.config.graphics.experimental_ok.value {
        config.graphics.experimental_ok = Effective::new(true, Layer::User, user("experimental"));
    }
    config.launch = Effective::new(
        LaunchArgs {
            args: case.args.clone(),
            ..LaunchArgs::default()
        },
        Layer::User,
        user("launch.args"),
    );
    let scan = ApiProfile {
        apis: BTreeSet::from([case.key.api]),
        bitness: Some(case.key.bitness),
        drm: Some(DrmKind::None),
        ..ApiProfile::default()
    };
    let game = inputs.game.as_ref()?;
    let mut template_report = inputs.template_report.clone();
    if let Some(r) = template_report.as_mut() {
        r.results.retain(|c| c.canary != case.canary);
    }
    Some(PlanInputs {
        kind: SessionKind::Canary(case.canary.clone()),
        game: Some(GameView {
            id: probe_game_id(case)?,
            slug: game.slug.clone(),
            title: case.app.clone(),
            install: Some(Installation {
                platform: Platform::Windows,
                root: app_dir.clone(),
                entry: EntryPoint {
                    exe: RelPath::new(&case.app).ok()?,
                    args: Vec::new(),
                    cwd: None,
                },
                fingerprint: Default::default(),
                scan: Some(scan.clone()),
            }),
            drm: DrmKind::None,
            steam_appid: None,
        }),
        scan: Some(scan),
        config,
        catalog: inputs.catalog.clone(),
        installed: inputs.installed.clone(),
        prefix: Some(clone),
        steam: None,
        template_report,
        host: inputs.host.clone(),
        learned: None,
        learned_ran: Vec::new(),
        cursor: FallbackCursor::default(),
        shim: None,
        options: LaunchOptions::default(),
    })
}

/// The failed probes in `probes` whose key still holds for `inputs` (same step artifacts, same
/// macOS build), as failed canary results.
pub fn failed_probes(inputs: &PlanInputs, probes: &[ProbeRecord]) -> Vec<CanaryResult> {
    probes
        .iter()
        .filter(|p| !p.passed)
        .filter(|p| {
            probe_key_for(
                inputs,
                &p.key.renderer,
                p.key.vulkan_driver.as_ref(),
                p.key.api,
            )
            .is_some_and(|k| k == p.key)
        })
        .map(|p| CanaryResult {
            canary: p.canary.clone(),
            app: p.app.clone(),
            renderer: Some(p.key.renderer.clone()),
            bitness: p.key.bitness,
            passed: false,
            elapsed: p.elapsed,
            signature: None,
        })
        .collect()
}

/// Adds the failed probes that still hold to `inputs.template_report` (a report for the prefix's
/// runtime is created when there is none; one for another runtime is left alone), so `plan()`
/// rejects their renderers with `validation_failed`. Returns how many were added.
pub fn apply_probes(inputs: &mut PlanInputs, probes: &[ProbeRecord]) -> usize {
    let failed = failed_probes(inputs, probes);
    if failed.is_empty() {
        return 0;
    }
    let Some(prefix) = inputs.prefix.as_ref() else {
        return 0;
    };
    let runtime = prefix.meta.runtime.clone();
    let report = inputs
        .template_report
        .get_or_insert_with(|| ValidationReport {
            runtime: runtime.clone(),
            template: prefix.meta.template.clone(),
            profile_rev: prefix.meta.profile_rev,
            ready: true,
            results: Vec::new(),
        });
    if report.runtime != runtime {
        return 0;
    }
    let mut added = 0;
    for f in failed {
        if !report.results.contains(&f) {
            report.results.push(f);
            added += 1;
        }
    }
    added
}

/// Undoes [`apply_probes`] for `probes`: drops from `inputs.template_report` the failed results
/// it adds, so a plan made from `inputs` puts a renderer whose probe failed back in its place.
/// For `canary --game`'s re-validation (see the module docs); a launch never calls it. Returns
/// how many were dropped.
pub fn forget_probes(inputs: &mut PlanInputs, probes: &[ProbeRecord]) -> usize {
    let failed = failed_probes(inputs, probes);
    let Some(report) = inputs.template_report.as_mut() else {
        return 0;
    };
    let before = report.results.len();
    report.results.retain(|r| !failed.contains(r));
    before - report.results.len()
}

/// Whether a probe passed: a clean exit (code 0), a `PASS <api>` line, and no `FAIL` or readback
/// `MISMATCH` line (every `*tri` app reads its back buffer back, so API success alone is not proof
/// of pixels: CCR-0R.2-2).
pub fn probe_passed<S: AsRef<str>>(outcome: &wtm_model::Outcome, lines: &[S]) -> bool {
    let clean = matches!(outcome, wtm_model::Outcome::CleanExit { code: 0 });
    let mut pass = false;
    for l in lines {
        let l = l.as_ref().trim();
        if l.starts_with("FAIL") || l.contains("MISMATCH") {
            return false;
        }
        pass |= l.starts_with("PASS ");
    }
    clean && pass
}

/// The verdict of `case`'s probe run, to keep (`learn::record_probe`, the core's per-Mac probe
/// store).
pub fn probe_record<S: AsRef<str>>(
    case: &ProbeCase,
    outcome: &wtm_model::Outcome,
    lines: &[S],
    elapsed: wtm_model::Millis,
    now: u64,
) -> ProbeRecord {
    ProbeRecord {
        key: case.key.clone(),
        canary: case.canary.clone(),
        app: case.app.clone(),
        passed: probe_passed(outcome, lines),
        elapsed,
        at: now,
    }
}
