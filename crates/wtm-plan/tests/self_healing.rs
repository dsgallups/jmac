//! Self-healing (WP-4.1, ARCHITECTURE §10.5, §10.6): one turn of the loop (`step`), the learned
//! results a game keeps (`LearnedResults`), "Needs attention", the AVX retry being recorded, and
//! the pre-launch canary probe (`probe`).

mod common;

use common::*;
use proptest::prelude::*;
use wtm_model::catalog::SignaturesFile;
use wtm_model::*;
use wtm_plan::learn::{ProbeRecord, Progress, attempt_key};
use wtm_plan::probe::{self, PROBE_ARGS, probe_app, probe_case, probe_inputs, probe_key_for};
use wtm_plan::{
    LearnContext, LearnedResults, OutcomeFacts, Seen, SuccessRule, Verdict, display_name,
    learn_context, step,
};

fn signatures() -> SignaturesFile {
    catalog().signatures
}

fn sig(id: &str) -> Option<SignatureId> {
    Some(SignatureId::new(id).unwrap())
}

fn crash(code: i32, signature: &str) -> Outcome {
    Outcome::Crash {
        code,
        signature: sig(signature),
    }
}

fn facts<'a>(o: &'a Outcome, secs: u64, s: &'a SignaturesFile) -> OutcomeFacts<'a> {
    OutcomeFacts {
        outcome: o,
        elapsed: Millis::from_secs(secs),
        signatures: s,
    }
}

/// What the session saw: a window or not, with no first-window time (M3's outcome records).
fn seen(windowed: bool) -> Seen {
    Seen {
        windowed,
        after_window: None,
    }
}

fn d3d11() -> PlanInputs {
    inputs(&[GfxApi::D3d11], Bitness::X64)
}

fn ctx(i: &PlanInputs) -> LearnContext {
    learn_context(i).unwrap()
}

// --- success ---------------------------------------------------------------------------------

#[test]
fn success_is_a_window_and_120_s_or_a_stop_or_exit_0_after_30_s() {
    let r = SuccessRule::default();
    let running =
        |windowed, secs| r.is_success(Progress::Running { windowed }, Millis::from_secs(secs));
    let ended = |o: Outcome, windowed, secs| {
        r.is_success(
            Progress::Ended {
                outcome: &o,
                windowed,
            },
            Millis::from_secs(secs),
        )
    };
    assert!(running(true, 120));
    assert!(!running(true, 119));
    assert!(!running(false, 600), "no window yet");
    assert!(ended(Outcome::StoppedByUser, false, 30));
    assert!(!ended(Outcome::StoppedByUser, true, 29));
    assert!(
        ended(Outcome::CleanExit { code: 0 }, true, 31),
        "the game's own quit after 30 s"
    );
    // §10.5 as M4 contracts H4 folds it: the game's own exit 0 after 30 s is a success with or
    // without a window (a console game, a window the session did not see); before 30 s it is not
    // (a launcher that hands off and exits 0).
    assert!(ended(Outcome::CleanExit { code: 0 }, false, 31));
    assert!(!ended(Outcome::CleanExit { code: 0 }, true, 29));
    assert!(!ended(Outcome::CleanExit { code: 1 }, true, 31));
    assert!(
        ended(crash(5, "page-fault"), true, 200),
        "120 s with a window happened before the crash"
    );
    assert!(!ended(Outcome::NoWindow, false, 60));
}

// --- one turn of the loop ----------------------------------------------------------------------

#[test]
fn a_renderer_failure_on_probation_switches_with_a_toast() {
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    let s = signatures();
    let o = crash(1, "dxmt-device-error");
    let st = step(
        &p,
        &i.cursor,
        &facts(&o, 2, &s),
        &seen(false),
        &SuccessRule::default(),
    );
    assert_eq!(st.advance, Advance::Next { chosen: 1 });
    assert_eq!(st.verdict, Some(Verdict::Fail));
    let t = st.toast.unwrap();
    assert_eq!(t.message, "DXMT failed to start; switched to DXVK");
    assert_eq!(
        (t.from.as_str(), t.to.as_str()),
        ("dxmt-0.80", "dxvk-macos-1.10.3")
    );
    assert_eq!(st.cursor.attempts.len(), 1);
    assert_eq!(st.cursor.attempts[0].renderer.as_str(), "dxmt-0.80");
    assert_eq!(st.cursor.attempts[0].outcome, o);

    // The next plan starts at DXVK, still on probation; a second failure exhausts the chain.
    let mut i2 = i.clone();
    i2.cursor = st.cursor.clone();
    let p2 = wtm_plan::plan(&i2).unwrap();
    assert_eq!(p2.chosen, 1);
    assert!(p2.telemetry.probation);
    let o2 = Outcome::NoWindow;
    let st2 = step(
        &p2,
        &i2.cursor,
        &facts(&o2, 60, &s),
        &seen(false),
        &SuccessRule::default(),
    );
    assert_eq!(
        st2.advance,
        Advance::Exhausted,
        "D3D11 x64 has two stock steps"
    );
    assert_eq!(st2.verdict, Some(Verdict::Fail));
    assert!(st2.toast.is_none());
    assert_eq!(st2.cursor.attempts.len(), 2);
}

#[test]
fn a_success_wins_and_ends_the_loop_even_with_a_renderer_signature_later() {
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    let s = signatures();
    let o = crash(1, "dxmt-device-error");
    let st = step(
        &p,
        &i.cursor,
        &facts(&o, 300, &s),
        &seen(true),
        &SuccessRule::default(),
    );
    assert_eq!(st.advance, Advance::Keep);
    assert_eq!(st.verdict, Some(Verdict::Win));
    let stop = Outcome::StoppedByUser;
    let st = step(
        &p,
        &i.cursor,
        &facts(&stop, 45, &s),
        &seen(false),
        &SuccessRule::default(),
    );
    assert_eq!(
        (st.advance, st.verdict),
        (Advance::Keep, Some(Verdict::Win))
    );
    // A user stop within 30 s is neither.
    let st = step(
        &p,
        &i.cursor,
        &facts(&stop, 10, &s),
        &seen(true),
        &SuccessRule::default(),
    );
    assert_eq!((st.advance, st.verdict), (Advance::Keep, None));
}

#[test]
fn drm_launcher_and_disk_full_never_fail_the_renderer() {
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    let s = signatures();
    for (o, want) in [
        (Outcome::SteamNotReady, Advance::RerouteToSteam),
        (crash(1, "steam-api-init-failed"), Advance::RerouteToSteam),
        (Outcome::LauncherHandoff, Advance::Keep),
        (crash(1, "ea-app-handoff"), Advance::Keep),
        (crash(1, "disk-full"), Advance::Keep),
    ] {
        let st = step(
            &p,
            &i.cursor,
            &facts(&o, 1, &s),
            &seen(false),
            &SuccessRule::default(),
        );
        assert_eq!(st.advance, want, "{o:?}");
        assert_eq!(
            st.verdict, None,
            "{o:?}: nothing learned against the renderer"
        );
        assert!(st.toast.is_none());
    }
}

/// A DRM or launcher outcome is classified before the success rule: a launcher or config window
/// left open for 2 minutes is no win for the renderer, and the DRM reroute still happens.
#[test]
fn drm_and_launcher_outcomes_after_a_long_window_record_no_win() {
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    let s = signatures();
    let long = Seen {
        windowed: true,
        after_window: Some(Millis::from_secs(150)),
    };
    for (o, want) in [
        (Outcome::SteamNotReady, Advance::RerouteToSteam),
        (crash(1, "steam-api-init-failed"), Advance::RerouteToSteam),
        (Outcome::LauncherHandoff, Advance::Keep),
        (
            Outcome::NeedsLauncher {
                launcher: "ea".into(),
            },
            Advance::Keep,
        ),
        (crash(1, "ea-app-handoff"), Advance::Keep),
    ] {
        let st = step(
            &p,
            &i.cursor,
            &facts(&o, 160, &s),
            &long,
            &SuccessRule::default(),
        );
        assert_eq!((&st.advance, st.verdict), (&want, None), "{o:?}");
        assert!(st.toast.is_none());
    }
    // A disk-full crash after a long window is still the renderer's win (it ran).
    let st = step(
        &p,
        &i.cursor,
        &facts(&crash(1, "disk-full"), 160, &s),
        &long,
        &SuccessRule::default(),
    );
    assert_eq!(
        (st.advance, st.verdict),
        (Advance::Keep, Some(Verdict::Win))
    );
}

#[test]
fn the_avx_retry_sets_the_cursor_and_its_win_is_recorded() {
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    let s = signatures();
    let o = crash(-1_073_741_795, "illegal-instruction");
    let st = step(
        &p,
        &i.cursor,
        &facts(&o, 2, &s),
        &seen(false),
        &SuccessRule::default(),
    );
    assert_eq!(st.advance, Advance::RetryWithAvx);
    assert!(st.cursor.avx_retried);
    assert_eq!(st.verdict, None);
    assert!(st.toast.unwrap().message.contains("retrying with AVX"));
    // The retry runs DXMT again with AVX advertised, and wins.
    let mut i2 = i.clone();
    i2.cursor = st.cursor;
    let p2 = wtm_plan::plan(&i2).unwrap();
    assert_eq!(p2.chosen, 0);
    assert_eq!(p2.env.get("ROSETTA_ADVERTISE_AVX"), Some("1"));
    let stop = Outcome::StoppedByUser;
    let st2 = step(
        &p2,
        &i2.cursor,
        &facts(&stop, 40, &s),
        &seen(true),
        &SuccessRule::default(),
    );
    assert_eq!(st2.verdict, Some(Verdict::Win));
    let c = ctx(&i);
    let mut l = LearnedResults::default();
    l.record(
        attempt_key(&p2, &c).unwrap(),
        Verdict::Win,
        &stop,
        p2.env.get("ROSETTA_ADVERTISE_AVX").is_some(),
        10,
    );
    assert!(l.advertise_avx(&c), "the CPU fallback is recorded (§10.5)");
}

#[test]
fn display_names() {
    for (id, name) in [
        ("dxmt-0.80", "DXMT"),
        ("dxvk-macos-1.10.3", "DXVK"),
        ("dxvk-3.1.1", "DXVK"),
        ("d3dmetal", "D3DMetal"),
        ("vkd3d-wine", "vkd3d"),
        ("vkd3d-proton-macos-4.8", "VKD3D-Proton"),
        ("wined3d-gl", "wined3d (OpenGL)"),
        ("wined3d-vk", "wined3d (Vulkan)"),
        ("cnc-ddraw-7.1.0.0", "cnc-ddraw"),
        ("winemetalgl-3.9.0", "WineMetalGL"),
        ("apple-gl", "Apple OpenGL"),
        ("winevulkan", "Vulkan (MoltenVK)"),
        ("something-new", "something-new"),
    ] {
        assert_eq!(display_name(&rid(id)), name);
    }
}

fn outcome() -> impl Strategy<Value = Outcome> {
    let sigs: Vec<String> = catalog()
        .signatures
        .signatures
        .iter()
        .map(|s| s.id.to_string())
        .collect();
    prop_oneof![
        any::<i32>().prop_map(|code| Outcome::CleanExit { code }),
        (
            any::<i32>(),
            proptest::option::of(proptest::sample::select(sigs))
        )
            .prop_map(|(code, s)| Outcome::Crash {
                code,
                signature: s.map(|s| SignatureId::new(s).unwrap()),
            }),
        Just(Outcome::NoWindow),
        Just(Outcome::Hung),
        Just(Outcome::StoppedByUser),
        Just(Outcome::LauncherHandoff),
        Just(Outcome::SteamNotReady),
        Just(Outcome::Orphaned),
    ]
}

proptest! {
    /// A turn of the loop is consistent: a `Fail` verdict comes only with a renderer advance,
    /// a toast only with `Next` or the AVX retry, the cursor always grows by this attempt, and the
    /// next plan (if any) starts at the chosen step `Next` named.
    #[test]
    fn a_turn_of_the_loop_is_consistent(o in outcome(), secs in 0u64..400, windowed: bool) {
        let i = d3d11();
        let p = wtm_plan::plan(&i).unwrap();
        let s = signatures();
        let st = step(&p, &i.cursor, &facts(&o, secs, &s), &seen(windowed), &SuccessRule::default());
        prop_assert_eq!(st.cursor.attempts.len(), 1);
        match &st.advance {
            Advance::Next { chosen } => {
                prop_assert_eq!(st.verdict, Some(Verdict::Fail));
                prop_assert!(st.toast.is_some());
                let mut i2 = i.clone();
                i2.cursor = st.cursor.clone();
                let p2 = wtm_plan::plan(&i2).unwrap();
                prop_assert_eq!(p2.chosen, *chosen);
            }
            Advance::Exhausted => prop_assert_eq!(st.verdict, Some(Verdict::Fail)),
            Advance::RetryWithAvx => {
                prop_assert!(st.cursor.avx_retried);
                prop_assert_eq!(st.verdict, None);
            }
            Advance::RerouteToSteam | Advance::Keep => {
                prop_assert!(st.verdict != Some(Verdict::Fail));
                prop_assert!(st.toast.is_none());
            }
        }
        if matches!(o, Outcome::SteamNotReady | Outcome::LauncherHandoff | Outcome::NeedsLauncher { .. }) {
            prop_assert!(st.verdict != Some(Verdict::Fail));
        }
    }
}

// --- learned results -----------------------------------------------------------------------------

#[test]
fn the_latest_win_of_a_context_is_its_winner() {
    let i = d3d11();
    let c = ctx(&i);
    let mut l = LearnedResults::default();
    assert!(l.winner(&c).is_none());
    let dxmt = c.key(rid("dxmt-0.80"), None);
    let dxvk = c.key(rid("dxvk-macos-1.10.3"), Some(rid("moltenvk-1.4.2")));
    l.record(dxmt.clone(), Verdict::Fail, &Outcome::NoWindow, false, 1);
    assert!(l.winner(&c).is_none(), "a failure is never a winner");
    l.record(
        dxvk.clone(),
        Verdict::Win,
        &Outcome::StoppedByUser,
        false,
        2,
    );
    assert_eq!(l.winner(&c).unwrap().key, dxvk);
    // The user forced DXMT again and it won later: the latest win counts.
    l.record(
        dxmt.clone(),
        Verdict::Win,
        &Outcome::StoppedByUser,
        false,
        3,
    );
    assert_eq!(l.winner(&c).unwrap().key, dxmt);
    let r = l.result(&dxmt).unwrap();
    assert_eq!((r.wins, r.failures, r.last), (1, 1, Verdict::Win));
    // …and failed after that: DXVK is the winner again.
    l.record(dxmt.clone(), Verdict::Fail, &Outcome::NoWindow, false, 4);
    assert_eq!(l.winner(&c).unwrap().key, dxvk);
    assert_eq!(l.winner(&c).unwrap().wins, 1);
}

#[test]
fn a_winner_belongs_to_one_build_runtime_and_recipe_revision() {
    let i = d3d11();
    let c = ctx(&i);
    let mut l = LearnedResults::default();
    l.record(
        c.key(rid("dxvk-macos-1.10.3"), Some(rid("moltenvk-1.4.2"))),
        Verdict::Win,
        &Outcome::StoppedByUser,
        false,
        1,
    );
    let mut other = c.clone();
    other.recipe_rev = Some("app@4".into());
    assert!(l.winner(&other).is_none(), "a new recipe revision");
    let mut other = c.clone();
    other.fingerprint.steam_buildid = Some(7);
    assert!(l.winner(&other).is_none(), "a new build");
    let mut other = c.clone();
    other.runtime = Digest([9; 32]);
    assert!(l.winner(&other).is_none(), "a new runtime build");

    // In the planner: the winner leads the chain and is off probation.
    let mut with = i.clone();
    with.learned = l.winner(&c);
    let p = wtm_plan::plan(&with).unwrap();
    assert_eq!(chain_ids(&p)[..2], ["dxvk-macos-1.10.3", "dxmt-0.80"]);
    assert_eq!(p.chain[0].why, Layer::Learned);
    assert!(!p.telemetry.probation);
    // The same winner under a newer recipe revision is ignored by the planner too.
    let mut newer = with.clone();
    newer.config.recipe = Some("app@4".into());
    let p = wtm_plan::plan(&newer).unwrap();
    assert_eq!(chain_ids(&p)[0], "dxmt-0.80");
    assert!(p.telemetry.probation);
}

#[test]
fn an_exhausted_chain_needs_attention_until_a_win() {
    let i = d3d11();
    let c = ctx(&i);
    let mut l = LearnedResults::default();
    let attempts = vec![
        Attempt {
            chosen: 0,
            renderer: rid("dxmt-0.80"),
            outcome: Outcome::NoWindow,
        },
        Attempt {
            chosen: 1,
            renderer: rid("dxvk-macos-1.10.3"),
            outcome: Outcome::NoWindow,
        },
    ];
    l.needs_attention(c.clone(), Some(GfxApi::D3d11), attempts.clone(), 5);
    let a = l.attention_for(&c).unwrap();
    assert_eq!(a.attempts, attempts);
    assert_eq!(a.api, Some(GfxApi::D3d11));
    // Recording it again replaces it; another context is unaffected.
    l.needs_attention(c.clone(), Some(GfxApi::D3d11), attempts[..1].to_vec(), 6);
    assert_eq!(l.attention.len(), 1);
    let mut other = c.clone();
    other.recipe_rev = Some("app@9".into());
    assert!(l.attention_for(&other).is_none());
    // A win (the user forced a renderer that works) clears it.
    l.record(
        c.key(rid("dxvk-macos-1.10.3"), Some(rid("moltenvk-1.4.2"))),
        Verdict::Win,
        &Outcome::StoppedByUser,
        false,
        7,
    );
    assert!(l.attention_for(&c).is_none());
}

#[test]
fn learned_results_round_trip_as_json() {
    let i = d3d11();
    let c = ctx(&i);
    let mut l = LearnedResults::default();
    l.record(
        c.key(rid("dxmt-0.80"), None),
        Verdict::Fail,
        &crash(1, "dxmt-device-error"),
        false,
        1,
    );
    l.needs_attention(c.clone(), Some(GfxApi::D3d11), vec![], 2);
    let text = serde_json::to_string_pretty(&l).unwrap();
    let back: LearnedResults = serde_json::from_str(&text).unwrap();
    assert_eq!(back, l);
    assert!(LearnedResults::default().is_empty());
    // Probe verdicts belong to this Mac, not to a game: kept apart, one per key.
    let p = wtm_plan::plan(&i).unwrap();
    let case = probe_case(&i, &p, &[]).unwrap();
    let rec = |passed, at| ProbeRecord {
        key: case.key.clone(),
        canary: case.canary.clone(),
        app: case.app.clone(),
        passed,
        elapsed: Millis(3200),
        at,
    };
    let mut probes = vec![];
    wtm_plan::learn::record_probe(&mut probes, rec(false, 3));
    wtm_plan::learn::record_probe(&mut probes, rec(true, 4));
    assert_eq!(probes, vec![rec(true, 4)]);
}

// --- the canary probe (§10.6) --------------------------------------------------------------------

#[test]
fn probe_apps_follow_the_api_and_bitness() {
    assert_eq!(probe_app(GfxApi::D3d11, Bitness::X64), "d3d11tri.exe");
    assert_eq!(probe_app(GfxApi::D3d10, Bitness::X86), "d3d11tri32.exe");
    assert_eq!(probe_app(GfxApi::D3d12, Bitness::X64), "d3d12tri.exe");
    assert_eq!(probe_app(GfxApi::D3d9, Bitness::X86), "d3d9tri32.exe");
    assert_eq!(probe_app(GfxApi::D3d7, Bitness::X86), "d3d8tri32.exe");
    assert_eq!(probe_app(GfxApi::Ddraw, Bitness::X86), "ddrawtri32.exe");
    assert_eq!(probe_app(GfxApi::OpenGl, Bitness::X64), "gltri.exe");
    assert_eq!(probe_app(GfxApi::Vulkan, Bitness::X64), "vktri.exe");
}

#[test]
fn an_x64_directdraw_step_owes_no_probe() {
    // testapps builds ddrawtri for i686 only, so an x64 DirectDraw step has nothing to run.
    let i = inputs(&[GfxApi::Ddraw], Bitness::X64);
    let p = wtm_plan::plan(&i).unwrap();
    let choice = p.chosen_choice().expect("a DirectDraw renderer is chosen");
    let key = probe_key_for(
        &i,
        &choice.renderer,
        choice.vulkan_driver.as_ref(),
        GfxApi::Ddraw,
    )
    .expect("the step has a key: only the missing app keeps the probe away");
    assert_eq!((key.api, key.bitness), (GfxApi::Ddraw, Bitness::X64));
    assert!(probe_case(&i, &p, &[]).is_none());
    // The x86 build of the same game still owes ddrawtri32.exe.
    let j = inputs(&[GfxApi::Ddraw], Bitness::X86);
    let pj = wtm_plan::plan(&j).unwrap();
    assert_eq!(probe_case(&j, &pj, &[]).unwrap().app, "ddrawtri32.exe");
}

/// The names `testapps/Makefile` builds, from its `X64 :=` and `X86 :=` lists (continuation lines
/// included). A conditional `$(if $(HAVE_VK),vktri,)` splits into `$(if` (dropped) and
/// `$(HAVE_VK),vktri,)`, whose word after the first comma (`vktri`) is the name.
fn makefile_targets(var: &str) -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testapps/Makefile");
    let text = std::fs::read_to_string(&path).unwrap();
    let head = format!("{var} :=");
    let mut body = String::new();
    for l in text.lines().skip_while(|l| !l.starts_with(&head)) {
        let l = l.trim_end();
        body.push_str(l.trim_end_matches('\\'));
        body.push(' ');
        if !l.ends_with('\\') {
            break;
        }
    }
    body.trim_start_matches(&head)
        .split_whitespace()
        .filter(|w| *w != "$(if")
        .filter_map(|w| match w.contains(',') {
            true => w.split(',').nth(1).filter(|t| !t.is_empty()),
            false => Some(w),
        })
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_probe_app_is_a_testapps_target() {
    use GfxApi::*;
    let (x64, x86) = (makefile_targets("X64"), makefile_targets("X86"));
    let has = |v: &[String], t: &str| v.iter().any(|w| w == t);
    assert!(
        has(&x64, "d3d11tri") && has(&x86, "ddrawtri32"),
        "{x64:?} {x86:?}"
    );
    // The conditional form parses: vktri is behind $(if $(HAVE_VK),…).
    assert!(
        has(&x64, "vktri") && has(&x86, "vktri32"),
        "{x64:?} {x86:?}"
    );
    assert!(
        !x64.iter()
            .chain(&x86)
            .any(|w| w.contains('$') || w.contains(','))
    );
    for api in [D3d12, D3d11, D3d10, D3d9, D3d8, D3d7, Ddraw, OpenGl, Vulkan] {
        for (bits, built) in [(Bitness::X64, &x64), (Bitness::X86, &x86)] {
            if (api, bits) == (Ddraw, Bitness::X64) {
                continue; // no test app: probe_case owes none (an_x64_directdraw_step_owes_no_probe)
            }
            let app = probe_app(api, bits);
            let stem = app.trim_end_matches(".exe");
            assert!(has(built, stem), "{app} is not built by testapps/Makefile");
        }
    }
    assert!(
        !has(&x64, "ddrawtri"),
        "ddrawtri.exe exists now: probe it again"
    );
}

#[test]
fn a_renderer_this_mac_has_not_validated_is_probed_once() {
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    let case = probe_case(&i, &p, &[]).expect("DXMT has no verdict yet");
    assert_eq!(case.app, "d3d11tri.exe");
    assert_eq!(case.args, PROBE_ARGS);
    assert_eq!(case.canary.as_str(), "probe-d3d11tri-dxmt-0.80");
    assert_eq!(case.key.renderer.as_str(), "dxmt-0.80");
    assert_eq!(case.key.api, GfxApi::D3d11);
    assert_eq!(case.key.macos_build, "25G1009");
    let rec = |passed| ProbeRecord {
        key: case.key.clone(),
        canary: case.canary.clone(),
        app: case.app.clone(),
        passed,
        elapsed: Millis(3000),
        at: 1,
    };
    assert!(probe_case(&i, &p, &[rec(true)]).is_none(), "validated");

    // A macOS update re-probes; so does a new DXMT build. Other renderers' updates do not.
    let mut updated = i.clone();
    updated.host.macos_build = "25H1".into();
    assert!(probe_case(&updated, &p, &[rec(true)]).is_some());
    let mut new_dxvk = i.clone();
    for a in &mut new_dxvk.installed.artifacts {
        if a.artifact.id.as_str().starts_with("renderer/dxvk") {
            a.artifact.sha256 = Digest([7; 32]);
        }
    }
    assert!(probe_case(&new_dxvk, &p, &[rec(true)]).is_none());
    let mut new_dxmt = i.clone();
    for a in &mut new_dxmt.installed.artifacts {
        if a.artifact.id.as_str() == "renderer/dxmt-0.80" {
            a.artifact.sha256 = Digest([7; 32]);
        }
    }
    // (The plan itself would now reject the not-installed build; the key changes either way.)
    assert_ne!(
        probe_key_for(&new_dxmt, &rid("dxmt-0.80"), None, GfxApi::D3d11),
        Some(case.key.clone())
    );

    // Not for tools, the Steam client or a launch without a renderer.
    let mut tool = i.clone();
    tool.kind = SessionKind::Tool(WineTool::Cmd(vec!["exit".into()]));
    assert!(probe_case(&tool, &p, &[]).is_none());
}

#[test]
fn a_failed_probe_skips_to_the_next_candidate_and_names_the_probe() {
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    let case = probe_case(&i, &p, &[]).unwrap();
    let failed = ProbeRecord {
        key: case.key.clone(),
        canary: case.canary.clone(),
        app: case.app.clone(),
        passed: false,
        elapsed: Millis(1500),
        at: 1,
    };
    let mut j = i.clone();
    assert_eq!(
        probe::apply_probes(&mut j, std::slice::from_ref(&failed)),
        1
    );
    assert_eq!(
        probe::apply_probes(&mut j, std::slice::from_ref(&failed)),
        0,
        "added once"
    );
    let p2 = wtm_plan::plan(&j).unwrap();
    assert_eq!(chain_ids(&p2), ["dxvk-macos-1.10.3"]);
    assert!(
        p2.rejected
            .iter()
            .any(|r| r.renderer.as_str() == "dxmt-0.80"
                && r.reason
                    == RejectReason::ValidationFailed {
                        canary: Some(case.canary.clone())
                    }),
        "{:?}",
        p2.rejected
    );
    // The next step is probed in turn (its own key), and a failed probe of an older macOS build
    // no longer rejects anything.
    let next = probe_case(&j, &p2, std::slice::from_ref(&failed)).unwrap();
    assert_eq!(next.key.renderer.as_str(), "dxvk-macos-1.10.3");
    assert_eq!(
        next.key.vulkan_driver.as_ref().map(RendererId::as_str),
        Some("moltenvk-1.4.2")
    );
    assert_eq!(next.canary.as_str(), "probe-d3d11tri-dxvk-macos-1.10.3");
    let mut later = i.clone();
    later.host.macos_build = "25H1".into();
    assert_eq!(
        probe::apply_probes(&mut later, std::slice::from_ref(&failed)),
        0
    );
    assert_eq!(chain_ids(&wtm_plan::plan(&later).unwrap())[0], "dxmt-0.80");

    // Re-validation (`canary --game`): without this Mac's verdicts DXMT is back at the head and
    // owes its probe again, and the probe's own plan runs on DXMT despite the old verdict.
    let mut again = j.clone();
    assert_eq!(
        probe::forget_probes(&mut again, std::slice::from_ref(&failed)),
        1
    );
    let p3 = wtm_plan::plan(&again).unwrap();
    assert_eq!(chain_ids(&p3)[0], "dxmt-0.80");
    assert_eq!(probe_case(&again, &p3, &[]).unwrap(), case);
    let mut clone = i.prefix.clone().unwrap();
    clone.dir = path(format!("{DATA}/prefixes/probe-1"));
    clone.pfx = path(format!("{DATA}/prefixes/probe-1/pfx"));
    let pi = probe_inputs(&j, &case, clone, &path("/Apps/testapps/bin")).unwrap();
    let probe_plan = wtm_plan::plan(&pi).unwrap();
    assert_eq!(chain_ids(&probe_plan)[0], "dxmt-0.80");
    assert!(
        !probe_plan
            .rejected
            .iter()
            .any(|r| r.renderer.as_str() == "dxmt-0.80"),
        "{:?}",
        probe_plan.rejected
    );
}

#[test]
fn probe_inputs_run_the_test_app_in_the_clone_on_that_renderer() {
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    let case = probe_case(&i, &p, &[]).unwrap();
    let mut clone = i.prefix.clone().unwrap();
    clone.dir = path(format!("{DATA}/prefixes/probe-1"));
    clone.pfx = path(format!("{DATA}/prefixes/probe-1/pfx"));
    let apps = path("/Apps/testapps/bin");
    let pi = probe_inputs(&i, &case, clone.clone(), &apps).unwrap();
    assert!(matches!(&pi.kind, SessionKind::Canary(id) if id == &case.canary));
    assert!(pi.learned.is_none());
    let plan = wtm_plan::plan(&pi).unwrap();
    assert_eq!(plan.prefix, clone.meta.id);
    // The probe's session is the test app's, never journaled as the game's.
    assert_eq!(
        plan.game.as_ref().map(GameId::as_str),
        Some("probe:d3d11tri-dxmt-0.80")
    );
    assert_ne!(plan.game, i.game.as_ref().map(|g| g.id.clone()));
    assert_eq!(plan.chosen_choice().unwrap().renderer.as_str(), "dxmt-0.80");
    assert_eq!(plan.chain[0].why, Layer::User);
    assert_eq!(plan.program.args, PROBE_ARGS);
    assert!(
        plan.program.exe.as_str().ends_with("\\d3d11tri.exe"),
        "{}",
        plan.program.exe
    );
    assert!(
        plan.env.get("WINEPREFIX").unwrap().contains("probe-1"),
        "the throwaway clone, never the game's prefix"
    );
    assert_eq!(plan.env.get("WINEDEBUG"), Some("err+all,fixme-all"));
    // The DXVK step keeps its driver.
    let mut j = i.clone();
    j.config.graphics.chains.insert(
        GfxApi::D3d11,
        eff(vec![rid("dxvk-macos-1.10.3")], Layer::User, "graphics"),
    );
    let pj = wtm_plan::plan(&j).unwrap();
    let cj = probe_case(&j, &pj, &[]).unwrap();
    let pij = probe_inputs(&j, &cj, clone, &apps).unwrap();
    let plan = wtm_plan::plan(&pij).unwrap();
    assert_eq!(
        plan.chosen_choice()
            .unwrap()
            .vulkan_driver
            .as_ref()
            .map(RendererId::as_str),
        Some("moltenvk-1.4.2")
    );
    assert!(plan.env.get("VK_DRIVER_FILES").is_some());
}

#[test]
fn wined3d_gl_probes_cover_the_gl_module() {
    let i = inputs(&[GfxApi::D3d9], Bitness::X86);
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(p.chosen_choice().unwrap().renderer.as_str(), "wined3d-gl");
    let case = probe_case(&i, &p, &[]).unwrap();
    assert_eq!(case.app, "d3d9tri32.exe");
    // A new WineMetalGL build re-probes wined3d-GL (R30: it draws through it).
    let mut j = i.clone();
    for a in &mut j.installed.artifacts {
        if a.artifact.id.as_str() == "renderer/winemetalgl-3.9.0" {
            a.artifact.sha256 = Digest([5; 32]);
        }
    }
    assert_ne!(
        probe_key_for(&j, &rid("wined3d-gl"), None, GfxApi::D3d9),
        Some(case.key)
    );
}

#[test]
fn attempt_keys_carry_the_chosen_step() {
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    let c = ctx(&i);
    let k = attempt_key(&p, &c).unwrap();
    assert_eq!(k.renderer.as_str(), "dxmt-0.80");
    assert_eq!(Some(k.clone()), wtm_plan::learn_key(&p, &c.fingerprint));
    assert_eq!(LearnContext::of(&k), c);
    // No game: no context.
    let mut tool = i.clone();
    tool.game = None;
    assert!(learn_context(&tool).is_none());
}

#[test]
fn a_probe_passes_on_a_clean_exit_with_pass_and_no_mismatch() {
    use wtm_plan::probe::probe_passed;
    let ok = Outcome::CleanExit { code: 0 };
    assert!(probe_passed(
        &ok,
        &["feature_level=11_1", "readback_first=ok", "PASS d3d11"]
    ));
    assert!(!probe_passed(&ok, &["feature_level=11_1"]), "no PASS line");
    assert!(!probe_passed(
        &ok,
        &["readback_last=000000 want=555555 MISMATCH", "PASS d3d9"]
    ));
    assert!(!probe_passed(
        &ok,
        &["FAIL d3d11 D3D11CreateDevice failed hr=0x80004005"]
    ));
    assert!(!probe_passed(
        &Outcome::CleanExit { code: 1 },
        &["PASS d3d11"]
    ));
    assert!(!probe_passed(&Outcome::NoWindow, &["PASS d3d11"]));
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    let case = probe_case(&i, &p, &[]).unwrap();
    let r = wtm_plan::probe::probe_record(&case, &ok, &["PASS d3d11"], Millis(3100), 9);
    assert!(r.passed);
    assert_eq!((r.key, r.canary, r.at), (case.key, case.canary, 9));
}

// --- M4 contracts A5 and A6 ---------------------------------------------------------------------

/// A5: D3DMetal's results are keyed by its import digest. A winner learned on one import heads the
/// chain only while that import is installed; after a new import it is neither the winner nor
/// "ran", so D3DMetal is on probation again.
#[test]
fn a_d3dmetal_winner_belongs_to_its_import() {
    let mut i = inputs(&[GfxApi::D3d12], Bitness::X64);
    import_d3dmetal(&mut i.installed);
    let c30 = ctx(&i);
    assert_eq!(
        c30.renderer_digests.get(&rid("d3dmetal")),
        Some(&Digest([0xd3; 32]))
    );
    let key = c30.key(rid("d3dmetal"), None);
    assert_eq!(key.renderer_digest, Some(Digest([0xd3; 32])));
    let mut l = LearnedResults::default();
    l.record(key.clone(), Verdict::Win, &Outcome::StoppedByUser, false, 1);
    assert_eq!(l.ran(&c30), [rid("d3dmetal")]);
    i.learned = l.winner(&c30);
    i.learned_ran = l.ran(&c30);
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(p.chain[0].renderer.as_str(), "d3dmetal");
    assert_eq!(p.chain[0].why, Layer::Learned);
    assert!(!p.telemetry.probation);

    // The user imports 4.0b3: same id, another digest.
    let mut j = i.clone();
    let imp = j
        .installed
        .artifacts
        .iter_mut()
        .find(|a| a.kind == ArtifactKind::Imported)
        .unwrap();
    imp.artifact.sha256 = Digest([0x40; 32]);
    let c40 = ctx(&j);
    assert!(c40.same_build(&c30));
    assert!(l.winner(&c40).is_none());
    assert!(l.ran(&c40).is_empty());
    // An old winner in the inputs (a stale `plan.json`) no longer matches the chain either.
    j.learned_ran = vec![];
    let q = wtm_plan::plan(&j).unwrap();
    assert_ne!(q.chain[0].why, Layer::Learned);
    assert!(q.telemetry.probation);
}

/// A6, the planner's side: probation is "the chosen renderer is not in `learned_ran`" (and not the
/// learned winner). `learned_ran` lists the renderers whose latest verdict for this build is a win
/// (`LearnedResults::ran`; a renderer that ran and failed is not in it:
/// `a_failed_run_does_not_end_probation`), so one of them is off probation when it is chosen again
/// (forced by the user, or after the winner's step was dropped), and without `learned_ran` the
/// plan hashes as before.
#[test]
fn probation_follows_the_renderers_that_ran() {
    let i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    assert!(p.telemetry.probation);
    let mut j = i.clone();
    j.learned_ran = vec![rid("dxmt-0.80")];
    let q = wtm_plan::plan(&j).unwrap();
    assert_eq!(q.chain[0].renderer.as_str(), "dxmt-0.80");
    assert!(!q.telemetry.probation);
    assert_eq!(q.telemetry.wine_debug, WineDebug::Quiet);
    assert_ne!(q.provenance.inputs_hash, p.provenance.inputs_hash);
    // Another renderer's run says nothing about the chosen one.
    j.learned_ran = vec![rid("dxvk-macos-1.10.3")];
    assert!(wtm_plan::plan(&j).unwrap().telemetry.probation);
    // Empty: the inputs serialise without the key (M4 contracts field rule 1).
    let text = serde_json::to_string(&i).unwrap();
    assert!(!text.contains("learned_ran"), "{text}");
}

// --- a failure never ends probation (open item `second-failure-no-fallback`, 2026-11-14) --------

/// How DXMT dies when it cannot load (the rehearsal of ATTENDED_QUEUE row 48: exit 66, matched as
/// `renderer-dll-init-failed` at `err+all`).
fn dxmt_broken() -> Outcome {
    crash(66, "renderer-dll-init-failed")
}

/// The inputs of a Play of `base` with what `l` holds for its context: the winner and the
/// renderers whose latest verdict is a win, as `services/learned.rs`'s `apply` fills them.
fn learned_inputs(base: &PlanInputs, l: &LearnedResults) -> PlanInputs {
    let c = ctx(base);
    let mut i = base.clone();
    i.learned = l.winner(&c);
    i.learned_ran = l.ran(&c);
    i
}

/// The rule: a renderer leaves probation for a build by winning there, never by failing. It is
/// trusted only while its latest recorded verdict for the build is a win, which is `winner()`'s own
/// test. Before, one recorded failure took the renderer off probation (`wins + failures > 0`), so
/// the next Play started on it trusted, with a quiet `WINEDEBUG`, and its crash kept the renderer:
/// a plain crash with no fallback.
#[test]
fn a_failed_run_does_not_end_probation() {
    let i = d3d11();
    let c = ctx(&i);
    let s = signatures();
    let dxmt = c.key(rid("dxmt-0.80"), None);
    let dxvk = c.key(rid("dxvk-macos-1.10.3"), Some(rid("moltenvk-1.4.2")));
    let died = dxmt_broken();
    let mut l = LearnedResults::default();
    l.record(dxmt.clone(), Verdict::Fail, &died, false, 1);
    assert!(l.ran(&c).is_empty(), "a failure is not a win");
    assert!(l.winner(&c).is_none());

    // The next Play plans DXMT first, on probation, with probation's log levels…
    let j = learned_inputs(&i, &l);
    assert!(j.learned.is_none() && j.learned_ran.is_empty());
    let p = wtm_plan::plan(&j).unwrap();
    assert_eq!((chain_ids(&p)[0], p.chosen), ("dxmt-0.80", 0));
    assert!(p.telemetry.probation);
    assert_eq!(p.telemetry.wine_debug, WineDebug::Probation);
    // …so the same failure switches again, with the toast.
    let st = step(
        &p,
        &j.cursor,
        &facts(&died, 1, &s),
        &seen(false),
        &SuccessRule::default(),
    );
    assert_eq!(st.advance, Advance::Next { chosen: 1 });
    assert_eq!(st.verdict, Some(Verdict::Fail));
    assert_eq!(
        st.toast.map(|t| t.message).as_deref(),
        Some("DXMT failed to start; switched to DXVK")
    );
    // A second failure changes nothing.
    l.record(dxmt.clone(), Verdict::Fail, &died, false, 2);
    assert!(l.ran(&c).is_empty());
    let r = l.result(&dxmt).unwrap();
    assert_eq!((r.wins, r.failures, r.last), (0, 2, Verdict::Fail));

    // A win is what ends probation: DXVK is the learned head, trusted and quiet. DXMT, whose
    // latest verdict is still a failure, stays on probation behind it.
    l.record(
        dxvk.clone(),
        Verdict::Win,
        &Outcome::CleanExit { code: 0 },
        false,
        3,
    );
    assert_eq!(l.ran(&c), [rid("dxvk-macos-1.10.3")]);
    let k = learned_inputs(&i, &l);
    let q = wtm_plan::plan(&k).unwrap();
    assert_eq!(chain_ids(&q)[..2], ["dxvk-macos-1.10.3", "dxmt-0.80"]);
    assert_eq!(q.chain[0].why, Layer::Learned);
    assert!(!q.telemetry.probation);
    assert_eq!(q.telemetry.wine_debug, WineDebug::Quiet);
    let mut forced = k.clone();
    forced.cursor.attempts.push(Attempt {
        chosen: 0,
        renderer: rid("dxvk-macos-1.10.3"),
        outcome: Outcome::NoWindow,
    });
    let f = wtm_plan::plan(&forced).unwrap();
    assert_eq!(f.chosen_choice().unwrap().renderer.as_str(), "dxmt-0.80");
    assert!(f.telemetry.probation, "DXMT has only failed");

    // A win and then a failure (today only a third attempt that exhausts on a CPU signature
    // writes one): on probation again, and no winner, by the same test.
    l.record(dxvk.clone(), Verdict::Fail, &died, false, 4);
    assert!(l.ran(&c).is_empty());
    assert!(l.winner(&c).is_none());
    assert!(
        wtm_plan::plan(&learned_inputs(&i, &l))
            .unwrap()
            .telemetry
            .probation
    );
    // …until it wins again.
    l.record(
        dxvk.clone(),
        Verdict::Win,
        &Outcome::StoppedByUser,
        false,
        5,
    );
    assert_eq!(l.ran(&c), [rid("dxvk-macos-1.10.3")]);
    assert_eq!(l.winner(&c).unwrap().key, dxvk);
}

/// One attempt of [`play`]: what was planned and what its end led to.
struct Turn {
    renderer: String,
    layer: Layer,
    probation: bool,
    wine_debug: WineDebug,
    step: wtm_plan::LoopStep,
}

/// One Play as the pure loop runs it (`fallback.rs`'s module docs) over the learned store `l`:
/// each attempt is planned from the store's winner and `ran()` at the loop's cursor, ends as `run`
/// says for its renderer (the outcome, the time from Play in ms, the time after its first window
/// in ms), and has its verdict recorded at `at`.
fn play(
    base: &PlanInputs,
    l: &mut LearnedResults,
    at: u64,
    run: impl Fn(&str) -> (Outcome, u64, Option<u64>),
) -> Vec<Turn> {
    let s = signatures();
    let c = ctx(base);
    let mut cursor = FallbackCursor::default();
    let mut turns = Vec::new();
    loop {
        let mut i = learned_inputs(base, l);
        i.cursor = cursor.clone();
        let p = wtm_plan::plan(&i).unwrap();
        let choice = p.chosen_choice().unwrap().clone();
        let (o, elapsed, after_window) = run(choice.renderer.as_str());
        let st = step(
            &p,
            &cursor,
            &OutcomeFacts {
                outcome: &o,
                elapsed: Millis(elapsed),
                signatures: &s,
            },
            &Seen {
                windowed: after_window.is_some(),
                after_window: after_window.map(Millis),
            },
            &SuccessRule::default(),
        );
        if let Some(v) = st.verdict {
            l.record(attempt_key(&p, &c).unwrap(), v, &o, false, at);
        }
        let more = matches!(st.advance, Advance::Next { .. } | Advance::RetryWithAvx);
        cursor = st.cursor.clone();
        turns.push(Turn {
            renderer: choice.renderer.to_string(),
            layer: choice.why,
            probation: p.telemetry.probation,
            wine_debug: p.telemetry.wine_debug,
            step: st,
        });
        if !more {
            return turns;
        }
        assert!(
            turns.len() < FallbackCursor::MAX_ATTEMPTS,
            "the loop is bounded"
        );
    }
}

/// The finding of 2026-11-14 as the pure loop: DXMT is broken on this Mac and DXVK works.
///
/// - Play 1 falls back, and its good run is shorter than a success (exit 0 after 4.3 s): no
///   verdict for DXVK, no winner.
/// - Play 2 used to start on DXMT off probation and end there as a plain crash, one attempt and
///   no toast. It now starts on DXMT on probation and falls back again, like Play 1; a short
///   run still teaches no winner.
/// - Play 3's good run counts (exit 0 after 36.6 s): DXVK is the winner.
/// - Play 4 starts on DXVK, learned and off probation, where a crash does not change the renderer.
#[test]
fn a_second_play_after_a_short_fallback_falls_back_again() {
    let i = d3d11();
    let c = ctx(&i);
    let mut l = LearnedResults::default();
    let dxmt = c.key(rid("dxmt-0.80"), None);
    // DXMT dies in 189 ms; DXVK shows a window after 2131 ms and exits 0 at `ms`.
    let broken = |ms: u64| {
        move |renderer: &str| match renderer {
            "dxmt-0.80" => (dxmt_broken(), 189, None),
            _ => (Outcome::CleanExit { code: 0 }, ms, Some(ms - 2131)),
        }
    };
    let fell_back = |turns: &[Turn]| {
        assert_eq!(turns.len(), 2, "DXMT, then DXVK");
        let (a, b) = (&turns[0], &turns[1]);
        assert_eq!((a.renderer.as_str(), a.probation), ("dxmt-0.80", true));
        assert_eq!(a.wine_debug, WineDebug::Probation);
        assert_eq!(a.step.advance, Advance::Next { chosen: 1 });
        assert_eq!(a.step.verdict, Some(Verdict::Fail));
        assert_eq!(
            a.step.toast.as_ref().map(|t| t.message.as_str()),
            Some("DXMT failed to start; switched to DXVK")
        );
        assert_eq!(
            (b.renderer.as_str(), b.probation),
            ("dxvk-macos-1.10.3", true)
        );
        assert_eq!(b.step.advance, Advance::Keep);
        assert!(b.step.toast.is_none());
    };

    let one = play(&i, &mut l, 1, broken(4290));
    fell_back(&one);
    assert_eq!(one[1].step.verdict, None, "4.3 s is not a success");
    assert_eq!(l.results.len(), 1, "only DXMT's failure is recorded");
    assert_eq!(l.result(&dxmt).map(|r| (r.wins, r.failures)), Some((0, 1)));
    assert!(l.winner(&c).is_none() && l.ran(&c).is_empty());

    let two = play(&i, &mut l, 2, broken(4290));
    fell_back(&two);
    assert_eq!(two[1].step.verdict, None);
    assert_eq!(l.result(&dxmt).map(|r| (r.wins, r.failures)), Some((0, 2)));
    assert!(l.winner(&c).is_none(), "a short run teaches no winner");

    let three = play(&i, &mut l, 3, broken(36_600));
    fell_back(&three);
    assert_eq!(three[1].step.verdict, Some(Verdict::Win));
    assert_eq!(
        l.winner(&c).map(|w| w.key.renderer.to_string()).as_deref(),
        Some("dxvk-macos-1.10.3")
    );
    assert_eq!(l.ran(&c), [rid("dxvk-macos-1.10.3")]);
    assert_eq!(l.result(&dxmt).map(|r| (r.wins, r.failures)), Some((0, 3)));

    // The winner is used first next time, off probation: a crash there keeps the renderer.
    let before = l.clone();
    let four = play(&i, &mut l, 4, |_| {
        (
            Outcome::Crash {
                code: 5,
                signature: None,
            },
            1_200,
            None,
        )
    });
    assert_eq!(four.len(), 1);
    let t = &four[0];
    assert_eq!(t.renderer, "dxvk-macos-1.10.3");
    assert_eq!(t.layer, Layer::Learned);
    assert!(!t.probation);
    assert_eq!(t.wine_debug, WineDebug::Quiet);
    assert_eq!((&t.step.advance, t.step.verdict), (&Advance::Keep, None));
    assert!(t.step.toast.is_none());
    assert_eq!(l, before, "nothing recorded");
}

/// What the rule costs a game that works (accepted with it; review of the fix, 2026-11-14).
/// `advance()` takes any non-zero exit within `early_exit` (20 s) on probation as renderer-class,
/// whether or not a window appeared. So a game whose own exit is non-zero (the player's quick
/// quit from its menu, which returns 1) is relaunched on the next renderer, and the Play ends as
/// an exhausted chain ("Needs attention"). That was so on the first Play only, because the
/// recorded failure then ended probation; it is now so on every Play until one run counts as a
/// success. From then on the same quit is the game's own exit: one attempt, the renderer kept,
/// nothing recorded.
#[test]
fn a_games_own_early_nonzero_exit_repeats_the_chain_until_a_run_counts() {
    let i = d3d11();
    let c = ctx(&i);
    let mut l = LearnedResults::default();
    let dxmt = c.key(rid("dxmt-0.80"), None);
    let dxvk = c.key(rid("dxvk-macos-1.10.3"), Some(rid("moltenvk-1.4.2")));
    // Both renderers work: a window after 3 s, and the player quits at 15 s with exit code 1.
    let quit = |_: &str| (Outcome::CleanExit { code: 1 }, 15_000, Some(12_000));
    for n in 1..=3_u32 {
        let turns = play(&i, &mut l, u64::from(n), quit);
        assert_eq!(turns.len(), 2, "Play {n}: DXMT, then DXVK");
        let (a, b) = (&turns[0], &turns[1]);
        assert_eq!(
            (a.renderer.as_str(), a.probation),
            ("dxmt-0.80", true),
            "Play {n}"
        );
        assert_eq!(a.step.advance, Advance::Next { chosen: 1 }, "Play {n}");
        assert_eq!(a.step.verdict, Some(Verdict::Fail), "Play {n}");
        assert_eq!(
            a.step.toast.as_ref().map(|t| t.message.as_str()),
            Some("DXMT failed to start; switched to DXVK"),
            "Play {n}"
        );
        assert_eq!(
            (b.renderer.as_str(), b.probation),
            ("dxvk-macos-1.10.3", true),
            "Play {n}"
        );
        assert_eq!(b.step.advance, Advance::Exhausted, "Play {n}");
        assert_eq!(b.step.verdict, Some(Verdict::Fail), "Play {n}");
        assert!(b.step.toast.is_none(), "Play {n}");
        assert_eq!(
            l.result(&dxmt).map(|r| (r.wins, r.failures)),
            Some((0, n)),
            "Play {n}"
        );
        assert_eq!(
            l.result(&dxvk).map(|r| (r.wins, r.failures)),
            Some((0, n)),
            "Play {n}"
        );
        assert!(l.winner(&c).is_none() && l.ran(&c).is_empty(), "Play {n}");
    }

    // One run that counts (a stop after 30 s) ends it: DXMT, the first step, wins.
    let won = play(&i, &mut l, 4, |_| {
        (Outcome::StoppedByUser, 45_000, Some(42_000))
    });
    assert_eq!(won.len(), 1);
    assert_eq!(
        (won[0].renderer.as_str(), won[0].probation),
        ("dxmt-0.80", true)
    );
    assert_eq!(
        (&won[0].step.advance, won[0].step.verdict),
        (&Advance::Keep, Some(Verdict::Win))
    );
    assert_eq!(l.ran(&c), [rid("dxmt-0.80")]);

    // The same quick quit afterwards: the renderer is kept and nothing is recorded.
    let before = l.clone();
    let after = play(&i, &mut l, 5, quit);
    assert_eq!(after.len(), 1);
    let t = &after[0];
    assert_eq!((t.renderer.as_str(), t.probation), ("dxmt-0.80", false));
    assert_eq!(t.layer, Layer::Learned);
    assert_eq!((&t.step.advance, t.step.verdict), (&Advance::Keep, None));
    assert!(t.step.toast.is_none());
    assert_eq!(l, before, "nothing recorded");
}

/// M4 exit 1's last clause on the state the rule changes: with only a failure recorded for DXMT
/// (so DXMT is planned on probation again), a DRM outcome still never advances the chain, and a
/// launcher or disk-full outcome keeps the renderer. None records a verdict or shows a toast.
#[test]
fn a_drm_outcome_never_advances_after_a_recorded_failure_either() {
    let i = d3d11();
    let c = ctx(&i);
    let s = signatures();
    let mut l = LearnedResults::default();
    l.record(
        c.key(rid("dxmt-0.80"), None),
        Verdict::Fail,
        &dxmt_broken(),
        false,
        1,
    );
    let j = learned_inputs(&i, &l);
    let p = wtm_plan::plan(&j).unwrap();
    assert_eq!(p.chosen_choice().unwrap().renderer.as_str(), "dxmt-0.80");
    assert!(p.telemetry.probation);
    // The same plan in the Steam prefix: the client was not ready, the renderer is kept.
    let mut in_steam = p.clone();
    in_steam.steam = Some(SteamNeeds {
        appid: 588_430,
        gate: true,
        launch: SteamLaunch::Direct,
        cloud: CloudPolicy::ViaApi,
    });
    for (plan, o, want) in [
        (&p, Outcome::SteamNotReady, Advance::RerouteToSteam),
        (
            &p,
            crash(1, "steam-api-init-failed"),
            Advance::RerouteToSteam,
        ),
        (&in_steam, Outcome::SteamNotReady, Advance::Keep),
        (&in_steam, crash(1, "steam-api-init-failed"), Advance::Keep),
        (&p, Outcome::LauncherHandoff, Advance::Keep),
        (&p, crash(1, "ea-app-handoff"), Advance::Keep),
        (&p, crash(1, "disk-full"), Advance::Keep),
    ] {
        let st = step(
            plan,
            &j.cursor,
            &facts(&o, 1, &s),
            &seen(false),
            &SuccessRule::default(),
        );
        assert_eq!((&st.advance, st.verdict), (&want, None), "{o:?}");
        assert!(st.toast.is_none(), "{o:?}");
    }
}

/// The cap and the config's own entry for its key meet per option: a `graphics.dxmt_conf` (one
/// `DXMT_CONFIG` entry) never drops `graphics.max_fps`, a higher layer's own cap option wins, and
/// `frame_cap` reports what the env carries.
#[test]
fn the_frame_cap_merges_with_the_configs_own_option_list() {
    let mut i = d3d11();
    i.host.displays = vec![DisplayInfo {
        id: 1,
        width: 1728,
        height: 1117,
        refresh_milli_hz: 120_000,
        builtin: true,
        pixel_width: 3456,
        pixel_height: 2234,
    }];
    let env = |key: &str, value: Option<&str>, layer: Layer| {
        eff(
            EnvSetting {
                key: key.into(),
                value: value.map(str::to_owned),
            },
            layer,
            "graphics.dxmt_conf",
        )
    };
    let run = |i: &PlanInputs| {
        let p = wtm_plan::plan(i).unwrap();
        (
            p.env.get("DXMT_CONFIG").map(str::to_owned),
            wtm_plan::frame_cap(i, &p),
        )
    };
    let capped = |n| wtm_plan::FrameCap::Renderer { max_fps: Some(n) };

    // A recipe's dxmt_conf with another option, the user's max_fps: both reach DXMT.
    i.config.graphics.max_fps = eff(Some(60), Layer::User, "graphics.max_fps");
    i.config.env = vec![env(
        "DXMT_CONFIG",
        Some("d3d11.metalSpatialUpscaleFactor=2;"),
        recipe_layer(),
    )];
    assert_eq!(
        run(&i),
        (
            Some("d3d11.metalSpatialUpscaleFactor=2;d3d11.preferredMaxFrameRate=60;".into()),
            capped(60)
        )
    );
    // The recipe's own cap option is below the user's max_fps: the user's wins.
    i.config.env = vec![env(
        "DXMT_CONFIG",
        Some("d3d11.preferredMaxFrameRate=30;d3d11.metalSpatialUpscaleFactor=2;"),
        recipe_layer(),
    )];
    assert_eq!(
        run(&i),
        (
            Some("d3d11.preferredMaxFrameRate=60;d3d11.metalSpatialUpscaleFactor=2;".into()),
            capped(60)
        )
    );
    // The user's own option over a recipe's max_fps: the user's 30, reported as such.
    i.config.graphics.max_fps = eff(Some(60), recipe_layer(), "graphics.max_fps");
    i.config.env = vec![env(
        "DXMT_CONFIG",
        Some("d3d11.preferredMaxFrameRate=30"),
        Layer::User,
    )];
    assert_eq!(
        run(&i),
        (Some("d3d11.preferredMaxFrameRate=30".into()), capped(30))
    );
    // A user unset of the key above the recipe's max_fps: no cap, and none reported.
    i.config.env = vec![env("DXMT_CONFIG", None, Layer::User)];
    assert_eq!(
        run(&i),
        (None, wtm_plan::FrameCap::Renderer { max_fps: None })
    );
    // Without max_fps, a config's own cap option is still the cap the launch gets.
    i.config.graphics.max_fps = eff(None, Layer::Global, "graphics.max_fps");
    i.config.env = vec![env(
        "DXMT_CONFIG",
        Some("d3d11.preferredMaxFrameRate=40;"),
        recipe_layer(),
    )];
    assert_eq!(
        run(&i),
        (Some("d3d11.preferredMaxFrameRate=40;".into()), capped(40))
    );

    // DXVK-macOS takes the whole value of DXVK_FRAME_RATE: the higher layer's wins.
    let mut j = i.clone();
    j.config.graphics.chains.insert(
        GfxApi::D3d11,
        eff(vec![rid("dxvk-macos-1.10.3")], Layer::User, "graphics"),
    );
    j.config.graphics.max_fps = eff(Some(60), Layer::User, "graphics.max_fps");
    j.config.env = vec![env("DXVK_FRAME_RATE", Some("45"), recipe_layer())];
    let p = wtm_plan::plan(&j).unwrap();
    assert_eq!(p.env.get("DXVK_FRAME_RATE"), Some("60"));
    assert_eq!(wtm_plan::frame_cap(&j, &p), capped(60));
    j.config.graphics.max_fps = eff(Some(60), recipe_layer(), "graphics.max_fps");
    j.config.env = vec![env("DXVK_FRAME_RATE", Some("45"), Layer::User)];
    let p = wtm_plan::plan(&j).unwrap();
    assert_eq!(p.env.get("DXVK_FRAME_RATE"), Some("45"));
    assert_eq!(wtm_plan::frame_cap(&j, &p), capped(45));
}

/// §11.4: the frame cap is reported where the plan sets it: DXMT takes 60 on a 120 Hz panel as
/// is, and 50 as 40 (the largest divisor of 120 not above it); vkd3d has no cap of its own.
#[test]
fn the_frame_cap_is_reported_with_the_value_in_the_env() {
    let mut i = d3d11();
    i.host.displays = vec![DisplayInfo {
        id: 1,
        width: 1728,
        height: 1117,
        refresh_milli_hz: 120_000,
        builtin: true,
        pixel_width: 3456,
        pixel_height: 2234,
    }];
    for (wanted, cap) in [(60, 60), (50, 40), (500, 120)] {
        i.config.graphics.max_fps = eff(Some(wanted), Layer::User, "graphics.max_fps");
        let p = wtm_plan::plan(&i).unwrap();
        assert_eq!(
            wtm_plan::frame_cap(&i, &p),
            wtm_plan::FrameCap::Renderer { max_fps: Some(cap) },
            "{wanted}"
        );
        assert_eq!(
            p.env.get("DXMT_CONFIG"),
            Some(format!("d3d11.preferredMaxFrameRate={cap}").as_str())
        );
        assert_eq!(wtm_plan::frame_cap(&i, &p).key(), "renderer");
    }
    // vkd3d (D3D12 without an import) has no cap of its own: nothing in the env, none reported.
    let mut k = inputs(&[GfxApi::D3d12], Bitness::X64);
    k.host.displays = i.host.displays.clone();
    k.config.graphics.max_fps = eff(Some(60), Layer::User, "graphics.max_fps");
    let p = wtm_plan::plan(&k).unwrap();
    assert_eq!(p.chain[0].renderer.as_str(), "vkd3d-wine");
    assert_eq!(
        wtm_plan::frame_cap(&k, &p),
        wtm_plan::FrameCap::Renderer { max_fps: None }
    );
    assert!(
        !p.env
            .iter()
            .any(|e| e.key.contains("FRAME") || e.key == "D3DM_MAX_FPS")
    );
}
