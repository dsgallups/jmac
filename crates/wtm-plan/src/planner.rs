//! `plan()`: one launch, decided from `PlanInputs` alone (ARCHITECTURE §4 `plan.rs`, §7.4, §10,
//! §11.3).

use crate::chain::{self, Accepted, Selection};
use crate::route::installed_runtime;
use crate::{Error, env, hash, ops, pacing, program, steam};
use wtm_model::{
    BuildFingerprint, Deadlines, EffectiveConfig, FallbackCursor, IssueFlag, LaunchPlan, Layer,
    LearnKey, PlanError, PlanInputs, PlanProvenance, Qos, SessionKind, SyncMode, Telemetry,
    WineDebug,
};

/// `<recipe id>@<rev>` (`fallout-shelter@1`), which `LearnKey.recipe_rev` and
/// `PlanProvenance.recipe_rev` carry: the matched recipe `resolve()` records in
/// `config.recipe` (set even when the recipe sets no value), else the first recipe-layer value
/// in `config` (a config built by hand).
pub(crate) fn recipe_rev(config: &EffectiveConfig) -> Option<String> {
    if let Some(r) = &config.recipe {
        return Some(r.clone());
    }
    let g = &config.graphics;
    let nf = &config.native_feel;
    let mut layers: Vec<&Layer> = vec![
        &config.lane.layer,
        &config.sync.layer,
        &g.api_switch.layer,
        &g.vulkan_driver.layer,
        &g.vendor_override.layer,
        &g.max_fps.layer,
        &g.metalfx.layer,
        &g.experimental_ok.layer,
        &nf.retina.layer,
        &nf.log_pixels.layer,
        &nf.option_is_alt.layer,
        &nf.command_is_ctrl.layer,
        &nf.advertise_avx.layer,
        &nf.hud.layer,
        &config.winetricks.layer,
        &config.launch.layer,
        &config.needs_steam_client.layer,
        &config.drives.layer,
        &config.user_dirs.layer,
        &config.deadlines.layer,
        &config.steam_launch.layer,
        &config.export_launch.layer,
    ];
    layers.extend(g.chains.values().map(|e| &e.layer));
    layers.extend(config.env.iter().map(|e| &e.layer));
    layers.extend(config.dll_overrides.iter().map(|e| &e.layer));
    layers.extend(config.registry.iter().map(|e| &e.layer));
    layers.extend(config.files.iter().map(|e| &e.layer));
    layers.into_iter().find_map(|l| match l {
        Layer::Recipe { id, rev } => Some(format!("{id}@{rev}")),
        _ => None,
    })
}

/// The chain index this attempt runs, and whether it is the one `ROSETTA_ADVERTISE_AVX=1` retry.
///
/// Every renderer in `cursor.attempts` has been tried. The next plan starts at the first step not
/// tried yet, except right after `Advance::RetryWithAvx` (`avx_retried` set, no renderer tried
/// twice yet), which runs the last attempt's renderer again.
fn chosen_index(chain: &[Accepted<'_>], cursor: &FallbackCursor) -> Option<(usize, bool)> {
    if chain.is_empty() {
        return Some((0, false));
    }
    let tried =
        |r: &wtm_model::RendererId| cursor.attempts.iter().filter(|a| &a.renderer == r).count();
    let retried_any = cursor.attempts.iter().any(|a| tried(&a.renderer) >= 2);
    if cursor.avx_retried
        && !retried_any
        && let Some(last) = cursor.attempts.last()
        && let Some(i) = chain
            .iter()
            .position(|a| a.choice.renderer == last.renderer)
    {
        return Some((i, true));
    }
    chain
        .iter()
        .position(|a| tried(&a.choice.renderer) == 0)
        .map(|i| (i, false))
}

fn deadlines(config: &EffectiveConfig) -> Deadlines {
    let mut d = config.deadlines.value;
    if let Some(w) = config.launch.value.first_window_timeout {
        d.first_window = w;
    }
    d
}

fn needs_avx(config: &EffectiveConfig) -> Option<Layer> {
    let nf = &config.native_feel.advertise_avx;
    if nf.value {
        return Some(nf.layer.clone());
    }
    let flag = IssueFlag::new("needs-avx").ok()?;
    config.known_issues.contains(&flag).then_some(Layer::Global)
}

/// The launch for `inputs.prefix` (§4 `plan.rs`). Pure and deterministic; see the crate docs and
/// `docs/design/interfaces/wtm-plan.md` for every rule.
pub fn plan(inputs: &PlanInputs) -> Result<LaunchPlan, Error> {
    let prefix = inputs.prefix.as_ref().ok_or(PlanError::PrefixMissing)?;
    let runtime = installed_runtime(inputs, &prefix.meta.runtime)
        .ok_or_else(|| PlanError::ArtifactMissing(prefix.meta.runtime.id.clone()))?;
    let spec = &runtime.spec;
    if spec.min_macos > inputs.host.macos {
        return Err(PlanError::MacosTooOld {
            artifact: spec.artifact.id.clone(),
            needed: spec.min_macos,
            host: inputs.host.macos,
        }
        .into());
    }
    for req in &spec.requires {
        if !runtime
            .requires
            .0
            .iter()
            .any(|r| r.artifact == req.artifact && r.env == req.env)
        {
            return Err(PlanError::ArtifactMissing(req.artifact.clone()).into());
        }
    }
    let sync = prefix.meta.sync;
    let wanted = &inputs.config.sync;
    let unsupported = sync == SyncMode::Msync && !spec.caps.msync;
    let explicit = wanted.layer.rank() > Layer::Lane.rank()
        && wanted.value != sync
        && (wanted.value == SyncMode::Server || spec.caps.msync);
    if unsupported || explicit {
        return Err(PlanError::SyncConflict {
            prefix: prefix.meta.id.clone(),
            prefix_sync: sync,
            wanted: if unsupported {
                SyncMode::Server
            } else {
                wanted.value
            },
        }
        .into());
    }

    let ctx = crate::route::ctx_for(inputs, runtime);
    let renders = matches!(
        inputs.kind,
        SessionKind::Game | SessionKind::Canary(_) | SessionKind::Export(_)
    );
    let selection = if renders {
        chain::select(&ctx)
    } else {
        Selection {
            api: None,
            chain: Vec::new(),
            rejected: Vec::new(),
        }
    };
    if let Some(api) = selection.api
        && selection.chain.is_empty()
    {
        return Err(PlanError::NoViableRenderer {
            api,
            rejected: selection.rejected,
        }
        .into());
    }
    let (chosen, avx_retry) = chosen_index(&selection.chain, &inputs.cursor).ok_or_else(|| {
        PlanError::NoViableRenderer {
            api: selection.api.unwrap_or(wtm_model::GfxApi::D3d11),
            rejected: selection.rejected.clone(),
        }
    })?;
    let accepted = selection.chain.get(chosen);
    // R30: wined3d-GL draws through the game's OpenGL module (WineMetalGL, Metal-paced).
    let gl = pacing::gl_module_for(&ctx, accepted);

    let steam = steam::steam_needs(inputs, prefix);
    let (program, drive_ops) = match &inputs.kind {
        SessionKind::Game | SessionKind::Canary(_) | SessionKind::Export(_) => {
            let game = inputs.game.as_ref().ok_or(Error::GameMissing)?;
            program::game_program(
                inputs,
                prefix,
                game,
                accepted.map(|a| &a.choice),
                steam.as_ref(),
            )?
        }
        SessionKind::Tool(tool) => (program::tool_program(tool)?, Vec::new()),
        SessionKind::SteamClient => (program::steam_client_program(inputs)?, Vec::new()),
    };

    // Probation (§10.5, M4 contracts A6): the chosen renderer has not won for this build. It is
    // not among the renderers whose latest verdict there is a win (`learned_ran`: a recorded
    // failure never ends probation) and is not the learned winner either (inputs made before
    // `learned_ran` existed carry only the winner).
    let learned = chain::learned(&ctx);
    let probation = match &inputs.kind {
        SessionKind::Game | SessionKind::Export(_) => accepted.is_some_and(|a| {
            !inputs.learned_ran.contains(&a.choice.renderer)
                && learned.as_ref().is_none_or(|w| {
                    w.renderer != a.choice.renderer || w.vulkan_driver != a.choice.vulkan_driver
                })
        }),
        _ => false,
    };
    // "Run with diagnostics" (§7.7) and the bench's HUD log come from `inputs.options`, so
    // `inputs_hash` covers them (contract-changes WP-1.3b item 4).
    //
    // Rule R2 (M4 contracts A7; U6, decided 2026-11-09): the Metal HUD writes its per-frame
    // lines only with its visible overlay on (WP-4.2 Q8a: `hud_log_without_overlay: no`), so the
    // planner turns the overlay and its log on only for a bench launch or a diagnostics launch.
    // A plain launch's `frame_stats` request (every session makes it) plans neither: no overlay
    // on plain play, and so no `hud.csv`. The overlay a config layer asks for (`graphics.hud`,
    // the user's Graphics tab) stays that layer's choice, without the log.
    let opts = inputs.options;
    let hud_log = opts.diagnostics || opts.bench_hud_log;
    let telemetry = Telemetry {
        hud: inputs.config.native_feel.hud.value || hud_log,
        hud_log,
        wine_debug: if opts.diagnostics {
            WineDebug::Diagnostics {
                loaddll: opts.loaddll,
            }
        } else if probation || matches!(inputs.kind, SessionKind::Canary(_)) {
            WineDebug::Probation
        } else {
            WineDebug::Quiet
        },
        probation,
    };
    let avx = if avx_retry || inputs.cursor.avx_retried {
        Some(needs_avx(&inputs.config))
    } else {
        needs_avx(&inputs.config).map(Some)
    };
    let default_driver = chain::default_driver(&ctx);
    let env = env::build(
        &ctx,
        prefix,
        &env::Parts {
            chosen: accepted,
            gl: gl.as_ref(),
            default_driver: default_driver.as_ref(),
            telemetry: &telemetry,
            avx,
            steam_appid: steam
                .as_ref()
                .map(|s| s.appid)
                .or_else(|| crate::steam::own_prefix_appid(inputs)),
        },
    )?;
    let prefix_ops = ops::prefix_ops(&inputs.config, prefix, accepted, gl.as_ref(), drive_ops);

    let mut artifacts = vec![&spec.artifact];
    let providers: Vec<_> = spec
        .requires
        .iter()
        .filter_map(|r| {
            inputs
                .installed
                .runtimes
                .iter()
                .find(|i| i.spec.artifact.id == r.artifact)
                .map(|i| &i.spec.artifact)
        })
        .collect();
    artifacts.extend(providers);
    for a in &selection.chain {
        artifacts.extend(a.artifacts.iter());
    }
    if let Some(g) = &gl {
        artifacts.extend(g.artifacts.iter());
    }
    if let Some(d) = &default_driver {
        artifacts.extend(d.artifact.iter());
    }

    Ok(LaunchPlan {
        plan_version: LaunchPlan::VERSION,
        kind: inputs.kind.clone(),
        game: inputs.game.as_ref().map(|g| g.id.clone()),
        runtime: spec.artifact.clone(),
        translator: spec.translator.clone(),
        prefix: prefix.meta.id.clone(),
        sync,
        chain: selection.chain.iter().map(|a| a.choice.clone()).collect(),
        chosen: u8::try_from(chosen).unwrap_or(u8::MAX),
        rejected: selection.rejected.clone(),
        launch_model: program::launch_model(inputs, steam.as_ref()),
        program,
        env,
        prefix_ops,
        // The prefix service runs them before the ops (WP-4.3's stage); empty unless a layer
        // names an allowlisted verb.
        winetricks: inputs.config.winetricks.value.clone(),
        deadlines: deadlines(&inputs.config),
        steam,
        qos: match inputs.kind {
            SessionKind::Game | SessionKind::Canary(_) | SessionKind::Export(_) => {
                Qos::UserInteractive
            }
            SessionKind::SteamClient => Qos::UserInitiated,
            SessionKind::Tool(_) => Qos::Utility,
        },
        telemetry,
        provenance: PlanProvenance {
            catalog_rev: inputs.catalog.rev.clone(),
            recipe_rev: ctx.recipe_rev.clone(),
            artifact_set_hash: hash::artifact_set_hash(artifacts),
            inputs_hash: hash::inputs_hash(inputs),
        },
    })
}

/// The learned-results key of a finished launch (§10.5): the game, its build, the runtime's
/// archive digest, the chosen renderer and Vulkan driver, and the recipe revision. `None` for a
/// launch without a game or a renderer.
pub fn learn_key(plan: &LaunchPlan, fingerprint: &BuildFingerprint) -> Option<LearnKey> {
    let choice = plan.chosen_choice()?;
    Some(LearnKey {
        game: plan.game.clone()?,
        fingerprint: fingerprint.clone(),
        runtime: plan.runtime.sha256,
        renderer: choice.renderer.clone(),
        vulkan_driver: choice.vulkan_driver.clone(),
        recipe_rev: plan.provenance.recipe_rev.clone(),
        renderer_digest: None,
    })
}
