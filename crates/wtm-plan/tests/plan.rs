//! `plan()` and `route()` rules beyond the selection table: precedence, lane routing, the
//! environment, prefix ops, the fallback cursor, provenance and Appendix A.

mod common;

use common::*;
use wtm_model::*;

fn plan(i: &PlanInputs) -> LaunchPlan {
    wtm_plan::plan(i).unwrap()
}

// --- precedence (§10.4): user > learned > recipe > engine > table ------------------------------

fn learned_for(i: &PlanInputs, renderer: &str) -> LearnedWinner {
    let g = i.game.as_ref().unwrap();
    LearnedWinner {
        key: LearnKey {
            game: g.id.clone(),
            fingerprint: g.install.as_ref().unwrap().fingerprint.clone(),
            runtime: i.prefix.as_ref().unwrap().meta.runtime.sha256,
            renderer: rid(renderer),
            vulkan_driver: (renderer.starts_with("dxvk")).then(|| rid("moltenvk-1.4.2")),
            recipe_rev: Some("app@3".into()),
            renderer_digest: None,
        },
        wins: 2,
    }
}

#[test]
fn precedence_user_over_learned_over_recipe_over_table() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    // Recipe: DXVK first; the table's DXMT follows it.
    i.config.graphics.chains.insert(
        GfxApi::D3d11,
        eff(
            vec![rid("dxvk-macos-1.10.3")],
            recipe_layer(),
            "graphics.d3d11",
        ),
    );
    let p = plan(&i);
    assert_eq!(chain_ids(&p), ["dxvk-macos-1.10.3", "dxmt-0.80"]);
    assert_eq!(p.chain[0].why, recipe_layer());
    assert_eq!(p.chain[1].why, Layer::Global);
    assert_eq!(p.provenance.recipe_rev.as_deref(), Some("app@3"));
    assert!(p.telemetry.probation);

    // A learned winner (same game, build, runtime and recipe revision) outranks the recipe.
    i.learned = Some(learned_for(&i, "dxmt-0.80"));
    let p = plan(&i);
    assert_eq!(chain_ids(&p), ["dxmt-0.80", "dxvk-macos-1.10.3"]);
    assert_eq!(p.chain[0].why, Layer::Learned);
    assert!(
        !p.telemetry.probation,
        "the learned step is not on probation"
    );
    assert_eq!(p.env.get("WINEDEBUG"), Some("-all"));

    // A winner learned under another recipe revision does not count (§10.4).
    let mut stale = learned_for(&i, "dxmt-0.80");
    stale.key.recipe_rev = Some("app@2".into());
    i.learned = Some(stale);
    assert_eq!(chain_ids(&plan(&i))[0], "dxvk-macos-1.10.3");

    // The user's own order beats the learned winner.
    i.learned = Some(learned_for(&i, "dxmt-0.80"));
    i.config.graphics.chains.insert(
        GfxApi::D3d11,
        eff(
            vec![rid("dxvk-macos-1.10.3")],
            Layer::User,
            "graphics.d3d11",
        ),
    );
    let p = plan(&i);
    assert_eq!(chain_ids(&p), ["dxvk-macos-1.10.3", "dxmt-0.80"]);
    assert_eq!(p.chain[0].why, Layer::User);
}

/// The matched recipe `resolve()` records in `config.recipe` names the revision even when the
/// recipe sets no value, so a winner learned before that recipe existed no longer counts
/// (CCR WP-1.6 item 5); a config without it plans exactly as before.
#[test]
fn the_matched_recipe_names_the_revision_without_a_recipe_value() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    let before = plan(&i);
    assert_eq!(before.provenance.recipe_rev, None);

    // A winner learned with no recipe in play outranks the table.
    let mut learned = learned_for(&i, "dxvk-macos-1.10.3");
    learned.key.recipe_rev = None;
    i.learned = Some(learned);
    assert_eq!(chain_ids(&plan(&i))[0], "dxvk-macos-1.10.3");

    // A value-free recipe now matches: the plan names it and the old winner no longer counts.
    i.config.recipe = Some("app@4".into());
    let p = plan(&i);
    assert_eq!(p.provenance.recipe_rev.as_deref(), Some("app@4"));
    assert_eq!(chain_ids(&p)[0], "dxmt-0.80");
    assert_ne!(p.provenance.inputs_hash, before.provenance.inputs_hash);

    // `config.recipe` wins over a recipe-layer value's own id and rev.
    i.config.graphics.chains.insert(
        GfxApi::D3d11,
        eff(
            vec![rid("dxvk-macos-1.10.3")],
            recipe_layer(),
            "graphics.d3d11",
        ),
    );
    assert_eq!(plan(&i).provenance.recipe_rev.as_deref(), Some("app@4"));
}

/// A `Global` config chain is the table itself (`builtin_defaults` carries the D3D9 one).
#[test]
fn a_global_config_chain_is_the_table() {
    let i = inputs(&[GfxApi::D3d9], Bitness::X64);
    assert_eq!(i.config.graphics.chains[&GfxApi::D3d9].layer, Layer::Global);
    let p = plan(&i);
    assert!(p.chain.iter().all(|c| c.why == Layer::Global));
    assert_eq!(p.chain[1].vulkan_driver, Some(rid("moltenvk-1.4.2")));
}

// --- the fallback cursor (§10.5) -----------------------------------------------------------------

fn attempt(chosen: u8, renderer: &str, outcome: Outcome) -> Attempt {
    Attempt {
        chosen,
        renderer: rid(renderer),
        outcome,
    }
}

#[test]
fn the_cursor_moves_past_tried_renderers_and_retries_once_with_avx() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.cursor
        .attempts
        .push(attempt(0, "dxmt-0.80", Outcome::NoWindow));
    let p = plan(&i);
    assert_eq!(p.chosen, 1);
    assert_eq!(
        p.chosen_choice().unwrap().renderer.as_str(),
        "dxvk-macos-1.10.3"
    );
    assert_eq!(p.env.get("ROSETTA_ADVERTISE_AVX"), None);
    assert!(
        p.env
            .get("DXVK_STATE_CACHE_PATH")
            .unwrap()
            .ends_with("/g-app-67e29fb3/cache/dxvk")
    );
    assert_eq!(
        p.env.get("WINEDLLOVERRIDES"),
        Some("d3d10core,d3d11=b;winedbg.exe,winemenubuilder.exe=d")
    );

    // RetryWithAvx: the same renderer again, with AVX advertised.
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.cursor.attempts.push(attempt(
        0,
        "dxmt-0.80",
        Outcome::Crash {
            code: -1073741795,
            signature: Some(SignatureId::new("illegal-instruction").unwrap()),
        },
    ));
    i.cursor.avx_retried = true;
    let p = plan(&i);
    assert_eq!(p.chosen, 0);
    assert_eq!(p.env.get("ROSETTA_ADVERTISE_AVX"), Some("1"));
    assert_eq!(
        p.env.entry("ROSETTA_ADVERTISE_AVX").unwrap().source,
        EnvSource::Plan
    );

    // After the AVX retry failed too, the next renderer keeps AVX on.
    i.cursor
        .attempts
        .push(attempt(0, "dxmt-0.80", Outcome::NoWindow));
    let p = plan(&i);
    assert_eq!(p.chosen, 1);
    assert_eq!(p.env.get("ROSETTA_ADVERTISE_AVX"), Some("1"));

    // Every step tried: no plan.
    i.cursor
        .attempts
        .push(attempt(1, "dxvk-macos-1.10.3", Outcome::NoWindow));
    assert!(matches!(
        wtm_plan::plan(&i),
        Err(wtm_plan::Error::Plan(PlanError::NoViableRenderer { .. }))
    ));
}

// --- routing (§10.3) -----------------------------------------------------------------------------

fn without_prefix(mut i: PlanInputs) -> PlanInputs {
    i.prefix = None;
    i
}

fn only_runtimes(i: &mut PlanInputs, keep: &[&str]) {
    i.installed
        .runtimes
        .retain(|r| keep.contains(&r.spec.artifact.id.as_str()));
}

#[test]
fn route_prefers_the_cx_lane_then_the_first_viable_runtime() {
    let i = without_prefix(inputs(&[GfxApi::D3d11], Bitness::X64));
    let r = wtm_plan::route(&i).unwrap();
    assert_eq!(r.runtime.id.as_str(), SIKARUGIR);
    assert_eq!(r.lane.as_str(), "cx");
    assert_eq!(r.sync, SyncMode::Msync);
    assert_eq!(r.api, Some(GfxApi::D3d11));
    // plan() without a prefix is refused: the caller creates it from the route first.
    assert_eq!(
        wtm_plan::plan(&i).unwrap_err(),
        wtm_plan::Error::Plan(PlanError::PrefixMissing)
    );

    // Only the upstream lane installed: D3D9 x64 runs there with server sync…
    let mut i = without_prefix(inputs(&[GfxApi::D3d9], Bitness::X64));
    only_runtimes(&mut i, &[GCENX]);
    let r = wtm_plan::route(&i).unwrap();
    assert_eq!(r.runtime.id.as_str(), GCENX);
    assert_eq!(r.sync, SyncMode::Server, "Gcenx has no msync");
    // …but D3D11 has no viable renderer on it.
    let mut i = without_prefix(inputs(&[GfxApi::D3d11], Bitness::X64));
    only_runtimes(&mut i, &[GCENX]);
    assert!(matches!(
        wtm_plan::route(&i),
        Err(wtm_plan::Error::Plan(PlanError::NoViableRenderer {
            api: GfxApi::D3d11,
            ..
        }))
    ));

    // A preferred lane is tried first; the first viable runtime wins.
    let mut i = without_prefix(inputs(&[GfxApi::D3d11], Bitness::X64));
    i.config.lane = eff(
        LanePreference {
            lane: LaneId::upstream(),
            runtime: None,
        },
        Layer::User,
        "runtime.lane",
    );
    assert_eq!(wtm_plan::route(&i).unwrap().runtime.id.as_str(), SIKARUGIR);
    let mut i9 = without_prefix(inputs(&[GfxApi::D3d9], Bitness::X64));
    i9.config.lane = i.config.lane.clone();
    assert_eq!(wtm_plan::route(&i9).unwrap().runtime.id.as_str(), GCENX);
}

#[test]
fn route_honours_min_macos_pins_and_cutscenes_mf_missing() {
    // dappermint needs macOS 26.
    let mut i = without_prefix(inputs(&[GfxApi::D3d11], Bitness::X64));
    only_runtimes(&mut i, &[DAPPERMINT]);
    assert!(matches!(
        wtm_plan::route(&i),
        Err(wtm_plan::Error::Plan(PlanError::MacosTooOld { .. }))
    ));
    // A pin to a runtime that is not installed is an error, not a silent fallback.
    let mut i = without_prefix(inputs(&[GfxApi::D3d11], Bitness::X64));
    only_runtimes(&mut i, &[SIKARUGIR, GCENX]);
    i.config.lane = eff(
        LanePreference {
            lane: LaneId::cx(),
            runtime: Some(ArtifactId::new(DAPPERMINT).unwrap()),
        },
        recipe_layer(),
        "runtime.lane",
    );
    assert_eq!(
        wtm_plan::route(&i).unwrap_err(),
        wtm_plan::Error::Plan(PlanError::ArtifactMissing(
            ArtifactId::new(DAPPERMINT).unwrap()
        ))
    );
    // `cutscenes-mf-missing` moves a DRM-free game to dappermint on macOS 26+ only (§10.3).
    let mut i = without_prefix(inputs(&[GfxApi::D3d9], Bitness::X64));
    i.config
        .known_issues
        .push(IssueFlag::new("cutscenes-mf-missing").unwrap());
    assert_eq!(wtm_plan::route(&i).unwrap().runtime.id.as_str(), SIKARUGIR);
    i.host = host((26, 0));
    assert_eq!(wtm_plan::route(&i).unwrap().runtime.id.as_str(), DAPPERMINT);
}

// --- environment (§11.3) -------------------------------------------------------------------------

#[test]
fn environment_is_built_from_nothing_and_keeps_the_prefix_invariants() {
    let p = plan(&inputs(&[GfxApi::D3d11], Bitness::X64));
    let keys: Vec<&str> = p.env.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(
        &keys[..5],
        ["HOME", "USER", "LOGNAME", "TMPDIR", "LANG"],
        "the session keys come first"
    );
    assert_eq!(p.env.get("WINEMSYNC"), Some("1"));
    assert!(
        p.env
            .get("WINEDLLOVERRIDES")
            .unwrap()
            .ends_with("winedbg.exe,winemenubuilder.exe=d")
    );
    assert!(
        p.env.check_exec(std::path::Path::new("/bin/sh")).is_err(),
        "SIP guard armed"
    );

    // A recipe may not change a prefix-locked key…
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.config.env.push(eff(
        EnvSetting {
            key: "WINEMSYNC".into(),
            value: Some("0".into()),
        },
        recipe_layer(),
        "env.WINEMSYNC",
    ));
    assert!(matches!(
        wtm_plan::plan(&i),
        Err(wtm_plan::Error::Env(EnvError::Locked { .. }))
    ));
    // …nor re-enable WineDbg…
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.config.dll_overrides.push(eff(
        DllOverride {
            name: DllName::new("winedbg.exe").unwrap(),
            mode: OverrideMode::Builtin,
        },
        recipe_layer(),
        "dll_overrides",
    ));
    assert!(matches!(
        wtm_plan::plan(&i),
        Err(wtm_plan::Error::Env(EnvError::DllOverrideLocked { .. }))
    ));
    // …but it can add keys and overrides, which carry its layer.
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.config.env.push(eff(
        EnvSetting {
            key: "DXMT_LOG_LEVEL".into(),
            value: Some("none".into()),
        },
        recipe_layer(),
        "env.DXMT_LOG_LEVEL",
    ));
    i.config.dll_overrides.push(eff(
        DllOverride {
            name: DllName::new("xinput1_3").unwrap(),
            mode: OverrideMode::NativeBuiltin,
        },
        recipe_layer(),
        "dll_overrides",
    ));
    i.config.native_feel.hud = eff(true, Layer::User, "graphics.hud");
    i.config.graphics.metalfx = eff(true, Layer::User, "graphics.metalfx_spatial");
    let p = plan(&i);
    assert_eq!(p.env.get("DXMT_LOG_LEVEL"), Some("none"));
    assert_eq!(
        p.env.entry("DXMT_LOG_LEVEL").unwrap().source,
        EnvSource::Config {
            layer: recipe_layer()
        }
    );
    assert_eq!(
        p.env.get("WINEDLLOVERRIDES"),
        Some("d3d10core,d3d11,dxgi=b;xinput1_3=n,b;winedbg.exe,winemenubuilder.exe=d")
    );
    assert_eq!(p.env.get("MTL_HUD_ENABLED"), Some("1"));
    assert_eq!(p.env.get("DXMT_METALFX_SPATIAL_SWAPCHAIN"), Some("1"));
    assert!(p.telemetry.hud);
}

#[test]
fn diagnostics_option_escalates_logging_and_changes_the_inputs_hash() {
    let base = inputs(&[GfxApi::D3d11], Bitness::X64);
    let plain = plan(&base);
    assert_eq!(plain.env.get("MTL_HUD_LOG_ENABLED"), None);
    assert!(!plain.telemetry.hud_log);

    let mut i = base.clone();
    i.options = LaunchOptions {
        diagnostics: true,
        loaddll: true,
        bench_hud_log: false,
        frame_stats: false,
    };
    let p = plan(&i);
    assert_eq!(
        p.env.get("WINEDEBUG"),
        Some("err+all,fixme-all,+coreaudio,+loaddll")
    );
    assert_eq!(
        p.env.entry("WINEDEBUG").unwrap().source,
        EnvSource::Diagnostics
    );
    assert_eq!(p.env.get("MTL_HUD_ENABLED"), Some("1"));
    assert_eq!(p.env.get("MTL_HUD_LOG_ENABLED"), Some("1"));
    assert_eq!(
        p.telemetry.wine_debug,
        WineDebug::Diagnostics { loaddll: true }
    );
    assert!(p.telemetry.hud && p.telemetry.hud_log);
    assert_ne!(p.provenance.inputs_hash, plain.provenance.inputs_hash);
    assert_eq!(
        p.chain, plain.chain,
        "diagnostics never change the renderer"
    );

    i.options.loaddll = false;
    let p = plan(&i);
    assert_eq!(
        p.env.get("WINEDEBUG"),
        Some("err+all,fixme-all,+coreaudio"),
        "diagnostics log winecoreaudio's channel even without +loaddll"
    );
}

#[test]
fn bench_hud_log_option_keeps_wine_logging_as_it_is() {
    let base = inputs(&[GfxApi::D3d11], Bitness::X64);
    let plain = plan(&base);
    let mut i = base.clone();
    i.options.bench_hud_log = true;
    let p = plan(&i);
    assert_eq!(p.env.get("MTL_HUD_ENABLED"), Some("1"));
    assert_eq!(p.env.get("MTL_HUD_LOG_ENABLED"), Some("1"));
    assert_eq!(p.env.get("WINEDEBUG"), plain.env.get("WINEDEBUG"));
    assert_eq!(p.telemetry.wine_debug, plain.telemetry.wine_debug);
    assert_ne!(p.provenance.inputs_hash, plain.provenance.inputs_hash);
}

/// The `MTL_HUD_*` keys a plan sets, with their sources.
fn hud_env(p: &LaunchPlan) -> Vec<(String, EnvSource)> {
    p.env
        .iter()
        .filter(|e| e.key.starts_with("MTL_HUD"))
        .map(|e| (e.key.clone(), e.source.clone()))
        .collect()
}

/// Rule R2 (M4 contracts A7, U6 decided 2026-11-09): every session asks for frame statistics,
/// and a plain launch gets neither the Metal HUD overlay nor its log for it (the log needs the
/// visible overlay, WP-4.2 Q8a), on probation and off it.
#[test]
fn a_plain_launch_asking_for_frame_stats_plans_no_hud() {
    let base = inputs(&[GfxApi::D3d11], Bitness::X64);
    let none = plan(&base);
    let mut i = base.clone();
    i.options.frame_stats = true;
    for ran in [false, true] {
        if ran {
            // The chosen renderer's latest verdict is a win: off probation (§10.5, A6).
            i.learned_ran = vec![plan(&i).chain[0].renderer.clone()];
        }
        let p = plan(&i);
        assert_eq!(p.telemetry.probation, !ran, "{:?}", p.chain);
        assert_eq!(hud_env(&p), Vec::new(), "probation={}", !ran);
        assert!(
            !p.telemetry.hud && !p.telemetry.hud_log,
            "probation={}: {:?}",
            !ran,
            p.telemetry
        );
        assert!(
            !matches!(p.telemetry.wine_debug, WineDebug::Diagnostics { .. }),
            "probation={}",
            !ran
        );
    }
    // The request itself is an input (A7), so only the hash moves.
    let p = plan(&{
        let mut j = base.clone();
        j.options.frame_stats = true;
        j
    });
    assert_ne!(p.provenance.inputs_hash, none.provenance.inputs_hash);
    assert_eq!(p.env, none.env);
    assert_eq!(p.telemetry, none.telemetry);

    // The user's own `graphics.hud` still shows the overlay on a plain launch, without the log.
    i.config.native_feel.hud = eff(true, Layer::User, "graphics.hud");
    let p = plan(&i);
    assert_eq!(
        hud_env(&p),
        vec![(
            "MTL_HUD_ENABLED".to_owned(),
            EnvSource::Config { layer: Layer::User }
        )]
    );
    assert!(p.telemetry.hud && !p.telemetry.hud_log);
}

/// Rule R2: a diagnostics launch and a bench launch plan the overlay and its log (the source is
/// `Diagnostics`, not a config layer), with or without the session's `frame_stats` request.
#[test]
fn diagnostics_and_bench_launches_plan_the_hud_and_its_log() {
    let both = vec![
        ("MTL_HUD_ENABLED".to_owned(), EnvSource::Diagnostics),
        ("MTL_HUD_LOG_ENABLED".to_owned(), EnvSource::Diagnostics),
    ];
    for frame_stats in [false, true] {
        for (what, options) in [
            (
                "diagnostics",
                LaunchOptions {
                    diagnostics: true,
                    frame_stats,
                    ..LaunchOptions::default()
                },
            ),
            (
                "bench",
                LaunchOptions {
                    bench_hud_log: true,
                    frame_stats,
                    ..LaunchOptions::default()
                },
            ),
        ] {
            let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
            i.options = options;
            let p = plan(&i);
            let mut got = hud_env(&p);
            got.sort_by(|a, b| a.0.cmp(&b.0));
            assert_eq!(got, both, "{what}, frame_stats={frame_stats}");
            assert!(
                p.telemetry.hud && p.telemetry.hud_log,
                "{what}, frame_stats={frame_stats}: {:?}",
                p.telemetry
            );
        }
    }
}

// --- prefix ops (§9.2, §11.4) --------------------------------------------------------------------

#[test]
fn prefix_ops_are_empty_on_the_default_path_and_follow_renderer_switches() {
    let p = plan(&inputs(&[GfxApi::D3d11], Bitness::X64));
    assert!(p.prefix_ops.is_empty(), "{:?}", p.prefix_ops);

    // WineMetalGL links four DLLs. The list is the desired state (reconcile diffs it against
    // `AppliedState` and undoes what it drops), so once applied the same links stay in it.
    let mut i = inputs(&[GfxApi::OpenGl], Bitness::X64);
    let p = plan(&i);
    let links: Vec<DllLink> = p
        .prefix_ops
        .iter()
        .filter_map(|o| match o {
            PrefixOp::Link(l) => Some(l.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(links.len(), 4);
    let overlay: Vec<OverlayLink> = links
        .iter()
        .map(|l| OverlayLink {
            name: l.name.clone(),
            arch: l.arch,
            target: l.target.clone(),
            target_sha256: Digest([7; 32]),
            displaced: None,
        })
        .collect();
    let prefix = i.prefix.as_mut().unwrap();
    prefix.meta.overlay.links = overlay.clone();
    prefix.meta.applied.ops = p.prefix_ops.clone();
    assert_eq!(plan(&i).prefix_ops, p.prefix_ops);

    // The same prefix launching a D3D11 game wants none: reconcile reverts the links its applied
    // ops made, so the list holds no explicit unlinks (renderer switches are safe).
    i.scan = Some(scan(&[GfxApi::D3d11], Bitness::X64));
    assert!(plan(&i).prefix_ops.is_empty());

    // Links no applied op made (an older manifest) are unlinked explicitly.
    i.prefix.as_mut().unwrap().meta.applied.ops.clear();
    let p = plan(&i);
    assert_eq!(p.prefix_ops.len(), 4);
    assert!(
        p.prefix_ops
            .iter()
            .all(|o| matches!(o, PrefixOp::Unlink { .. }))
    );
}

/// cnc-ddraw reads `ddraw.ini` beside its own DLL, so its link brings the catalog's config there:
/// the archive's own ini with borderless fullscreen, aspect ratio kept (the user's default,
/// 2026-11-10). The seed follows renderer switches like the link.
#[test]
fn cnc_ddraw_seeds_its_borderless_ini_beside_its_link() {
    let c = catalog();
    let root = path(root_of(
        &c.artifact_ref(&ArtifactId::new("renderer/cnc-ddraw-7.1.0.0").unwrap())
            .unwrap(),
    ));
    let mut i = inputs(&[GfxApi::Ddraw], Bitness::X86);
    let p = plan(&i);
    assert_eq!(chain_ids(&p)[usize::from(p.chosen)], "cnc-ddraw-7.1.0.0");
    let link = DllLink {
        name: DllName::new("ddraw").unwrap(),
        arch: Bitness::X86,
        target: root.join(&RelPath::new("ddraw.dll").unwrap()),
        target_sha256: None,
    };
    let seed = SeedFile {
        path: RelPath::new("drive_c/windows/syswow64/ddraw.ini").unwrap(),
        template: root.join(&RelPath::new("ddraw.ini").unwrap()),
        section: "ddraw".into(),
        set: [
            ("windowed", "true"),
            ("fullscreen", "true"),
            ("maintas", "true"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect(),
    };
    assert_eq!(
        p.prefix_ops,
        [PrefixOp::Link(link.clone()), PrefixOp::Seed(seed)],
        "the ini goes beside the linked DLL, right after the link"
    );
    assert_eq!(
        link.link_path().rsplit_once('/').map(|(dir, _)| dir),
        Some("drive_c/windows/syswow64")
    );
    // Applied: still desired.
    i.prefix.as_mut().unwrap().meta.applied.ops = p.prefix_ops.clone();
    assert_eq!(plan(&i).prefix_ops, p.prefix_ops);
    // The next step (wined3d-GL) wants neither: reconcile undoes both (the seed only while the
    // file is still the product's).
    i.cursor.attempts.push(Attempt {
        chosen: p.chosen,
        renderer: rid("cnc-ddraw-7.1.0.0"),
        outcome: Outcome::NoWindow,
    });
    let q = plan(&i);
    assert_eq!(chain_ids(&q)[usize::from(q.chosen)], "wined3d-gl");
    assert!(
        !q.prefix_ops.iter().any(|o| matches!(o, PrefixOp::Seed(_))
            || matches!(o, PrefixOp::Link(l) if l.name.as_str() == "ddraw")),
        "{:?}",
        q.prefix_ops
    );
    // No other renderer declares a config: no other row seeds a file.
    for (api, bits) in [
        (GfxApi::D3d11, Bitness::X64),
        (GfxApi::D3d9, Bitness::X86),
        (GfxApi::OpenGl, Bitness::X64),
        (GfxApi::D3d7, Bitness::X86),
    ] {
        let p = plan(&inputs(&[api], bits));
        assert!(
            !p.prefix_ops.iter().any(|o| matches!(o, PrefixOp::Seed(_))),
            "{api:?}: {:?}",
            p.prefix_ops
        );
    }
}

#[test]
fn native_feel_registry_ops_only_when_changed() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.config.native_feel.retina = eff(true, Layer::User, "runtime.retina");
    let p = plan(&i);
    let regs: Vec<&RegOp> = p
        .prefix_ops
        .iter()
        .filter_map(|o| match o {
            PrefixOp::Registry(r) => Some(r),
            _ => None,
        })
        .collect();
    assert_eq!(regs.len(), 2, "{regs:?}");
    assert_eq!(regs[0].value, "RetinaMode");
    assert_eq!(regs[0].data, Some(RegData::Sz("y".into())));
    assert_eq!(regs[1].value, "LogPixels");
    assert_eq!(
        regs[1].data,
        Some(RegData::Dword(192)),
        "Retina implies 192 dpi"
    );
    // Applied already: still desired (reconcile finds nothing to do, and would undo a dropped op).
    let applied: Vec<PrefixOp> = p.prefix_ops.clone();
    i.prefix.as_mut().unwrap().meta.applied.ops = applied.clone();
    assert_eq!(plan(&i).prefix_ops, applied);
    // Back to the defaults: nothing is desired; reconcile returns the dropped values to the
    // template profile's (the `Global` defaults).
    i.config.native_feel.retina = EffectiveConfig::builtin_defaults().native_feel.retina;
    assert!(plan(&i).prefix_ops.is_empty());
}

#[test]
fn a_scoped_prefix_without_the_install_drive_gets_one() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.prefix.as_mut().unwrap().meta.drives = DrivePolicy::Scoped { map: vec![] };
    let p = plan(&i);
    assert_eq!(
        p.prefix_ops,
        [PrefixOp::Drive {
            letter: DriveLetter::D,
            target: Some(path("/Games/app")),
        }]
    );
    assert_eq!(p.program.exe.as_str(), "D:\\app.exe");
    assert_eq!(p.program.cwd, Some(path("/Games/app")));
}

// --- filters: validation, known-broken macOS builds, sync, exports, tools ------------------------

#[test]
fn template_validation_and_known_broken_builds_drop_renderers() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    let rt = i.prefix.as_ref().unwrap().meta.runtime.clone();
    i.template_report = Some(ValidationReport {
        runtime: rt.clone(),
        template: TemplateId::for_runtime(&rt, 1),
        profile_rev: 1,
        ready: true,
        results: vec![CanaryResult {
            canary: CanaryId::new("d3d11tri-dxmt").unwrap(),
            app: "d3d11tri.exe".into(),
            renderer: Some(rid("dxmt-0.80")),
            bitness: Bitness::X64,
            passed: false,
            elapsed: Millis(3000),
            signature: None,
        }],
    });
    let p = plan(&i);
    assert_eq!(chain_ids(&p), ["dxvk-macos-1.10.3"]);
    assert_eq!(p.rejected[0].reason.key(), "validation_failed");

    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.catalog
        .macos
        .entries
        .push(wtm_model::catalog::MacosEntry {
            artifact: ArtifactId::new("renderer/dxmt-0.80").unwrap(),
            known_good: vec![],
            known_broken: vec![wtm_model::catalog::BrokenBuild {
                build: "25G1009".into(),
                note: "test".into(),
            }],
        });
    let p = plan(&i);
    assert_eq!(rejected(&p)[0], ("dxmt-0.80".into(), "known_broken".into()));
}

#[test]
fn sync_conflicts_are_refused() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.config.sync = eff(SyncMode::Server, Layer::User, "runtime.sync");
    assert!(matches!(
        wtm_plan::plan(&i),
        Err(wtm_plan::Error::Plan(PlanError::SyncConflict {
            wanted: SyncMode::Server,
            ..
        }))
    ));
    // A default (Global) msync preference never conflicts with a Server prefix.
    let p = plan(&inputs_on(&[GfxApi::D3d9], Bitness::X64, GCENX));
    assert_eq!(p.sync, SyncMode::Server);
}

#[test]
fn exports_drop_imported_and_experimental_renderers() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    import_d3dmetal(&mut i.installed);
    i.kind = SessionKind::Export(ExportMode::Standalone);
    let p = plan(&i);
    assert_eq!(rejected(&p), [("d3dmetal".into(), "licence".into())]);
    assert_eq!(p.launch_model, LaunchModel::Plain, "no bundle given");
}

#[test]
fn tools_and_canaries() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.kind = SessionKind::Tool(WineTool::Wineboot(WinebootMode::Update));
    let p = plan(&i);
    assert!(p.chain.is_empty());
    assert_eq!(p.qos, Qos::Utility);
    assert_eq!(p.launch_model, LaunchModel::Plain);
    assert_eq!(
        p.program.exe.as_str(),
        "C:\\windows\\system32\\wineboot.exe"
    );
    assert!(!p.telemetry.probation);

    let mut i = inputs(&[GfxApi::D3d9], Bitness::X86);
    i.kind = SessionKind::Canary(CanaryId::new("d3d9tri32-wined3d-vk").unwrap());
    i.config.graphics.chains.insert(
        GfxApi::D3d9,
        eff(vec![rid("wined3d-vk")], Layer::User, "graphics.d3d9"),
    );
    let p = plan(&i);
    assert_eq!(chain_ids(&p)[0], "wined3d-vk");
    assert_eq!(p.env.get("WINE_D3D_CONFIG"), Some("renderer=vulkan"));
    assert_eq!(
        p.env.get("WINEDEBUG"),
        Some("err+all,fixme-all"),
        "canaries log at err+all"
    );
    assert_eq!(p.launch_model, LaunchModel::Plain);
}

// --- determinism and provenance ------------------------------------------------------------------

#[test]
fn plans_are_deterministic_and_hash_their_inputs() {
    let i = inputs(&[GfxApi::D3d11], Bitness::X64);
    let a = plan(&i);
    let b = plan(&i.clone());
    assert_eq!(a, b);
    assert_eq!(a.provenance.inputs_hash, wtm_plan::inputs_hash(&i));
    let json = serde_json::to_string(&a).unwrap();
    assert_eq!(
        serde_json::from_str::<LaunchPlan>(&json).unwrap(),
        a,
        "plan.json replays"
    );

    let mut j = i.clone();
    j.host.macos_build = "25G2000".into();
    assert_ne!(plan(&j).provenance.inputs_hash, a.provenance.inputs_hash);
    assert_eq!(
        plan(&j).provenance.artifact_set_hash,
        a.provenance.artifact_set_hash,
        "the artifacts did not change"
    );
    let mut k = i.clone();
    k.scan = Some(scan(&[GfxApi::OpenGl], Bitness::X64));
    assert_ne!(
        plan(&k).provenance.artifact_set_hash,
        a.provenance.artifact_set_hash
    );
}

// --- Appendix A: Fallout Shelter (Steamworks, D3D11 x64, Unity) ---------------------------------

fn appendix_a() -> PlanInputs {
    let c = catalog();
    let rt = runtime_ref(&c, SIKARUGIR);
    let steam_prefix = PrefixId::steam("1a2b3c4d", &rt.sha8()).unwrap();
    let library = path(format!("{DATA}/steam/library"));
    let game = GameView {
        id: GameId::steam(588430),
        slug: "fallout-shelter".into(),
        title: "Fallout Shelter".into(),
        install: Some(Installation {
            platform: Platform::Windows,
            root: path(format!(
                "{DATA}/steam/library/SteamLibrary/steamapps/common/Fallout Shelter"
            )),
            entry: EntryPoint {
                exe: RelPath::new("FalloutShelter.exe").unwrap(),
                args: vec![],
                cwd: None,
            },
            fingerprint: BuildFingerprint {
                steam_buildid: Some(14_000_000),
                ..BuildFingerprint::default()
            },
            scan: None,
        }),
        drm: DrmKind::Steamworks,
        steam_appid: Some(588430),
    };
    let mut config = EffectiveConfig::builtin_defaults();
    let recipe = Layer::Recipe {
        id: "fallout-shelter".into(),
        rev: "1".into(),
    };
    config.steam_launch = Effective::new(
        SteamLaunch::Direct,
        recipe,
        Origin::new("recipes/steam/588430.toml", "steam.launch"),
    );
    let prefix = InstalledPrefix::at(
        PrefixMeta {
            schema: PrefixMeta::SCHEMA,
            id: steam_prefix.clone(),
            role: PrefixRole::SteamClient {
                account: Some(SteamAccountRef {
                    steam_id: SteamId::new("76561197960287930").unwrap(),
                }),
            },
            runtime: rt.clone(),
            sync: SyncMode::Msync,
            template: TemplateId::for_runtime(&rt, 1),
            drives: DrivePolicy::Open,
            user_dirs: UserDirPolicy::RealDirs,
            overlay: OverlayManifest::default(),
            applied: AppliedState::default(),
            runtime_path_at_fixup: path(root_of(&rt)),
            profile_rev: 1,
        },
        path(format!("{DATA}/prefixes/{steam_prefix}")),
    );
    let mut scan = scan(&[GfxApi::D3d11], Bitness::X64);
    scan.engine = Some("unity".into());
    scan.drm = Some(DrmKind::Steamworks);
    let mut i = PlanInputs {
        kind: SessionKind::Game,
        game: Some(game),
        scan: Some(scan),
        config,
        catalog: c.view().unwrap(),
        installed: installed(&c),
        prefix: Some(prefix),
        steam: Some(SteamPrefixView {
            prefix: steam_prefix,
            client: SteamClientState::Ready,
            library_drives: vec![DriveMap {
                letter: DriveLetter::S,
                target: library,
            }],
        }),
        template_report: None,
        host: host((15, 6)),
        learned: None,
        cursor: FallbackCursor::default(),
        shim: Some(ShimRef {
            bundle: path(format!("{DATA}/shims/fallout-shelter-{}.app", rt.sha8())),
            executable: path(format!(
                "{DATA}/shims/fallout-shelter-{}.app/Contents/MacOS/fallout-shelter",
                rt.sha8()
            )),
            bundle_id: "io.github.dsgallups.jmac.lib.fallout-shelter".into(),
        }),
        options: LaunchOptions::default(),
        learned_ran: vec![],
    };
    // It has played before: DXMT is the learned winner, so this is not a probation run.
    i.learned = Some(LearnedWinner {
        key: LearnKey {
            game: GameId::steam(588430),
            fingerprint: i
                .game
                .as_ref()
                .unwrap()
                .install
                .as_ref()
                .unwrap()
                .fingerprint
                .clone(),
            runtime: rt.sha256,
            renderer: rid("dxmt-0.80"),
            vulkan_driver: None,
            recipe_rev: Some("fallout-shelter@1".into()),
            renderer_digest: None,
        },
        wins: 5,
    });
    i
}

#[test]
fn appendix_a_fallout_shelter() {
    let i = appendix_a();
    // Routing: a Steamworks title runs on the Steam prefix's runtime.
    let mut unrouted = i.clone();
    unrouted.prefix = None;
    assert_eq!(
        wtm_plan::route(&unrouted).unwrap().runtime.id.as_str(),
        SIKARUGIR
    );
    let p = plan(&i);
    assert_eq!(p.kind, SessionKind::Game);
    assert_eq!(p.prefix.as_str(), "steam-1a2b3c4d-67e29fb3");
    assert_eq!(
        p.launch_model,
        LaunchModel::DirectShim {
            bundle: path(format!("{DATA}/shims/fallout-shelter-67e29fb3.app"))
        }
    );
    assert_eq!(
        p.program.exe.as_str(),
        "S:\\SteamLibrary\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe"
    );
    assert_eq!(
        p.program.cwd,
        Some(path(format!(
            "{DATA}/steam/library/SteamLibrary/steamapps/common/Fallout Shelter"
        )))
    );
    assert_eq!(chain_ids(&p), ["dxmt-0.80", "dxvk-macos-1.10.3"]);
    assert_eq!(p.chain[0].why, Layer::Learned);
    assert_eq!(
        p.chain[0].strategy,
        InstallStrategy::EnvPrepend {
            var: CxVar::Dxmt,
            dir: RelPath::new("v0.80").unwrap()
        }
    );
    assert_eq!(rejected(&p), [("d3dmetal".into(), "not_imported".into())]);
    assert!(p.prefix_ops.is_empty());
    assert_eq!(
        p.steam,
        Some(SteamNeeds {
            appid: 588430,
            gate: true,
            launch: SteamLaunch::Direct,
            cloud: CloudPolicy::ViaApi,
        })
    );
    assert_eq!(p.qos, Qos::UserInteractive);
    assert!(!p.telemetry.probation);
    for (k, v) in [
        ("WINEDEBUG", "-all"),
        ("WINEMSYNC", "1"),
        ("SikarugirAppWine11", "1"),
        // A 32-bit exe would run in the shim's process too (no `start.exe /exec` hop).
        ("WINEARCH", "wow64"),
        (
            "WINEDLLOVERRIDES",
            "d3d10core,d3d11,dxgi=b;winedbg.exe,winemenubuilder.exe=d",
        ),
        ("SteamAppId", "588430"),
        ("SteamGameId", "588430"),
        ("LANG", "en_US.UTF-8"),
    ] {
        assert_eq!(p.env.get(k), Some(v), "{k}");
    }
    assert_eq!(
        p.env.get("WINEPREFIX"),
        Some(format!("{DATA}/prefixes/steam-1a2b3c4d-67e29fb3/pfx").as_str())
    );
    assert_eq!(
        p.env.get("VK_DRIVER_FILES"),
        Some(format!("{DATA}/artifacts/renderers/moltenvk-1.4.2-f95765a6/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json").as_str())
    );
    assert_eq!(
        p.provenance.recipe_rev.as_deref(),
        Some("fallout-shelter@1")
    );
    assert_eq!(
        wtm_plan::learn_key(
            &p,
            &i.game
                .as_ref()
                .unwrap()
                .install
                .as_ref()
                .unwrap()
                .fingerprint
        ),
        Some(i.learned.as_ref().unwrap().key.clone()),
        "the plan's own key is the one it was learned under"
    );
    // The whole plan, with the hashes pinned separately above.
    let mut shown = p.clone();
    shown.provenance.inputs_hash = Digest([0; 32]);
    shown.provenance.artifact_set_hash = Digest([0; 32]);
    shown.provenance.catalog_rev = CatalogRev::new("2026-01-01.1").unwrap();
    insta::assert_json_snapshot!("appendix_a", shown);
}
