//! `select_`: the self-healing loop on real Wine (WP-4.1, ARCHITECTURE §10.5; M4 exit criterion
//! 1). Sikarugir 11.0_1 from `$DEV`, the real planner and catalog, the supervisor's launch path
//! (`select_support`), windowed test apps, one case at a time under `$DEV/wine.lock`, each followed
//! by `wineserver -k` and the leak sweep.
//!
//! - `select_fallback_broken_dxmt`: an injected DXMT failure (its unix half removed) fails the
//!   first attempt on probation; `step()` advances to DXVK-macOS with the toast "DXMT failed to
//!   start; switched to DXVK"; DXVK renders (`feature_level=11_0`). Two Plays, each planned from
//!   the learned store as the core plans it (`from_store`: the winner and `LearnedResults::ran`).
//!   Play 1's DXVK run exits 0 after a few seconds, which is no success, so nothing is learned
//!   but DXMT's failure. Play 2 (open item `second-failure-no-fallback`, 2026-11-14) starts on
//!   DXMT on probation again and falls back again, where it used to end as a plain crash; its
//!   DXVK run goes until a user stop after 30 s, which is a win; the learned store then puts
//!   DXVK first, off probation.
//! - `select_learned_winner_first`: a learned DXVK winner is the plan's head (`why = learned`, no
//!   probation, `WINEDEBUG` quiet) and is what Wine loads (`feature_level=11_0`, DXMT's would be
//!   11_1); a new recipe revision outranks it.
//! - `select_drm_signature_no_advance`: a D3D11 program that prints `[S_API FAIL] SteamAPI_Init()
//!   failed` and exits 1 at once is `SteamNotReady`, which reroutes (never `Next`), though the
//!   same early exit without the signature would have advanced the chain.
//! - `select_probe_skips_broken_dxmt` (§10.6): before the game's first launch the DXMT probe
//!   (`d3d11tri.exe --frames 60 --width 320 --height 180`) fails in a throwaway prefix; the next
//!   plan rejects DXMT (`validation_failed`, naming the probe), DXVK's probe passes, and the game
//!   runs on DXVK: its own prefix never ran the broken renderer.
//!
//! `cargo xtask it -- -E 'test(=select_fallback_broken_dxmt) | test(=select_learned_winner_first) |
//! test(=select_drm_signature_no_advance) | test(=select_probe_skips_broken_dxmt)'` (needs `cargo
//! xtask testapps`, with WP-4.4a's `drmexit.exe`).
#![cfg(feature = "wine-it")]

mod select_support;

use select_support::*;
use std::time::Duration;
use wtm_it::{CaseError, CaseOptions, WineCase, skipped, testapp};
use wtm_model::*;
use wtm_plan::learn::{ProbeRecord, attempt_key};
use wtm_plan::probe::{PROBE_ARGS, probe_case, probe_inputs, probe_record};
use wtm_plan::{LearnContext, LearnedResults, OutcomeFacts, Verdict, learn_context};

macro_rules! start {
    ($name:expr) => {
        match WineCase::start($name, CaseOptions::default()) {
            Ok(c) => c,
            Err(CaseError::Skip(why)) => return skipped(&why),
            Err(e) => panic!("{e}"),
        }
    };
}

macro_rules! app {
    ($e:expr) => {
        match $e {
            Ok(p) => p,
            Err(CaseError::Skip(why)) => return skipped(&why),
            Err(e) => panic!("{e}"),
        }
    };
}

fn rid(s: &str) -> RendererId {
    RendererId::new(s).unwrap()
}

fn chain(p: &LaunchPlan) -> Vec<&str> {
    p.chain.iter().map(|c| c.renderer.as_str()).collect()
}

/// The inputs of a Play of `base` planned from the learned store, as the core's
/// `services/learned.rs` (`apply`) fills them for every plan of a library game: the context's
/// winner, and the renderers whose latest verdict there is a win (`PlanInputs.learned_ran`:
/// probation is "the chosen renderer is not in it").
fn from_store(base: &PlanInputs, learned: &LearnedResults, ctx: &LearnContext) -> PlanInputs {
    let mut i = base.clone();
    i.learned = learned.winner(ctx);
    i.learned_ran = learned.ran(ctx);
    i
}

/// Rendering args of a run the case stops itself (a user stop after 30 s is a success).
const LONG: [&str; 6] = ["--frames", "1000000", "--width", "320", "--height", "180"];
const SHORT: [&str; 6] = ["--frames", "120", "--width", "320", "--height", "180"];
/// Longer than `SuccessRule::stop_after` (30 s).
const USER_STOP: Duration = Duration::from_secs(32);

#[tokio::test]
async fn select_fallback_broken_dxmt() {
    let mut case = start!("select_fallback_broken_dxmt");
    let app = app!(testapp("d3d11tri.exe"));
    let w = world(&case).await;
    let sigs = signatures();
    let mut installed = w.dev.installed_set();
    break_dxmt(&mut installed, &case.dir().join("store"));
    let mut prefix = w.prefix(&mut case, "fallback");
    let sup = w.supervisor(&case);
    let mut attached = false;
    let game = game(
        app.parent().unwrap(),
        "d3d11tri.exe",
        GfxApi::D3d11,
        Bitness::X64,
        DrmKind::None,
    );
    let base = inputs(&w, &game, &prefix, installed.clone(), &LONG);
    let ctx = learn_context(&base).expect("a game launch has a learned context");
    let mut learned = LearnedResults::default();
    // Play 1 runs the game's own short run: the same game and build, so the same context.
    let short = inputs(&w, &game, &prefix, installed, &SHORT);
    assert_eq!(learn_context(&short).as_ref(), Some(&ctx));

    // Play 1, attempt 1: DXMT, on probation (nothing learned yet), with the injected failure.
    let play1 = from_store(&short, &learned, &ctx);
    assert!(play1.learned.is_none() && play1.learned_ran.is_empty());
    let plan1 = wtm_plan::plan(&play1).unwrap();
    assert_eq!(chain(&plan1)[..2], ["dxmt-0.80", "dxvk-macos-1.10.3"]);
    assert_eq!(plan1.chosen, 0);
    assert!(plan1.telemetry.probation);
    assert_eq!(plan1.env.get("WINEDEBUG"), Some("err+all,fixme-all"));
    let a1 = attempt(
        &mut case,
        &w,
        &sup,
        &mut prefix,
        &mut attached,
        plan1,
        "1-dxmt-broken",
        Some(USER_STOP),
    )
    .await;
    let s1 = a1.step(&play1.cursor, &sigs);
    assert_eq!(
        s1.advance,
        Advance::Next { chosen: 1 },
        "the broken DXMT is renderer-class on probation: {:?}\n{}",
        a1.outcome,
        a1.log
    );
    assert_eq!(s1.verdict, Some(Verdict::Fail));
    let toast = s1.toast.clone().expect("a switch shows a toast");
    assert_eq!(toast.message, "DXMT failed to start; switched to DXVK");
    assert_eq!(
        (toast.from.as_str(), toast.to.as_str()),
        ("dxmt-0.80", "dxvk-macos-1.10.3")
    );
    learned.record(
        attempt_key(&a1.plan, &ctx).unwrap(),
        Verdict::Fail,
        &a1.outcome.outcome,
        false,
        1,
    );
    assert!(
        learned.winner(&ctx).is_none(),
        "a failure is never a winner"
    );

    // Play 1, attempt 2: the same chain, starting at the first step not tried: DXVK. The game
    // renders its frames and exits 0 within seconds: a good run, but shorter than a success.
    let mut next = from_store(&short, &learned, &ctx);
    next.cursor = s1.cursor.clone();
    let plan2 = wtm_plan::plan(&next).unwrap();
    assert_eq!(
        chain(&plan2),
        chain(&a1.plan),
        "the chain itself does not change"
    );
    assert_eq!(plan2.chosen, 1);
    assert_eq!(
        plan2.chosen_choice().unwrap().renderer.as_str(),
        "dxvk-macos-1.10.3"
    );
    assert!(plan2.telemetry.probation);
    assert!(plan2.env.get("WINEDLLPATH_DXVK").is_some());
    let a2 = attempt(
        &mut case,
        &w,
        &sup,
        &mut prefix,
        &mut attached,
        plan2,
        "2-dxvk-short",
        None,
    )
    .await;
    assert_eq!(
        a2.kv("feature_level"),
        Some("11_0"),
        "DXVK-macOS rendered (DXMT would report 11_1):\n{}",
        a2.log
    );
    assert_eq!(
        a2.outcome.outcome,
        Outcome::CleanExit { code: 0 },
        "{}",
        a2.log
    );
    assert!(
        a2.outcome.elapsed_ms < Millis::from_secs(30),
        "shorter than a success: {:?}",
        a2.outcome.elapsed_ms
    );
    let s2 = a2.step(&s1.cursor, &sigs);
    assert_eq!(
        (&s2.advance, s2.verdict),
        (&Advance::Keep, None),
        "a short clean run neither wins nor fails"
    );
    assert!(learned.winner(&ctx).is_none(), "nothing won");
    assert!(
        learned.ran(&ctx).is_empty(),
        "a recorded failure does not end DXMT's probation"
    );

    // Play 2 (the finding of 2026-11-14), planned from the store with a fresh cursor: DXMT
    // first and on probation again, at probation's log levels, so the same failure switches
    // again. Before, DXMT's one recorded failure took it off probation, and this Play ended on
    // it as a plain crash: one attempt, no toast.
    let play2 = from_store(&base, &learned, &ctx);
    assert!(play2.learned.is_none() && play2.learned_ran.is_empty());
    let plan3 = wtm_plan::plan(&play2).unwrap();
    assert_eq!(chain(&plan3)[..2], ["dxmt-0.80", "dxvk-macos-1.10.3"]);
    assert_eq!(plan3.chosen, 0);
    assert!(plan3.telemetry.probation, "DXMT has only failed");
    assert_eq!(plan3.env.get("WINEDEBUG"), Some("err+all,fixme-all"));
    let a3 = attempt(
        &mut case,
        &w,
        &sup,
        &mut prefix,
        &mut attached,
        plan3,
        "3-dxmt-broken-again",
        Some(USER_STOP),
    )
    .await;
    let s3 = a3.step(&play2.cursor, &sigs);
    assert_eq!(
        s3.advance,
        Advance::Next { chosen: 1 },
        "the second Play falls back again: {:?}\n{}",
        a3.outcome,
        a3.log
    );
    assert_eq!(s3.verdict, Some(Verdict::Fail));
    assert_eq!(s3.toast, s1.toast, "with the same toast");
    learned.record(
        attempt_key(&a3.plan, &ctx).unwrap(),
        Verdict::Fail,
        &a3.outcome.outcome,
        false,
        2,
    );
    let dxmt = learned
        .result(&attempt_key(&a3.plan, &ctx).unwrap())
        .expect("DXMT's result");
    assert_eq!((dxmt.wins, dxmt.failures), (0, 2));

    // Play 2, attempt 2: DXVK again, this time until a user stop after 30 s.
    let mut next = from_store(&base, &learned, &ctx);
    next.cursor = s3.cursor.clone();
    let plan4 = wtm_plan::plan(&next).unwrap();
    assert_eq!(chain(&plan4), chain(&a3.plan));
    assert_eq!(plan4.chosen, 1);
    assert_eq!(
        plan4.chosen_choice().unwrap().renderer.as_str(),
        "dxvk-macos-1.10.3"
    );
    assert!(plan4.telemetry.probation);
    let a4 = attempt(
        &mut case,
        &w,
        &sup,
        &mut prefix,
        &mut attached,
        plan4,
        "4-dxvk",
        Some(USER_STOP),
    )
    .await;
    assert_eq!(
        a4.kv("feature_level"),
        Some("11_0"),
        "DXVK-macOS rendered (DXMT would report 11_1):\n{}",
        a4.log
    );
    assert_eq!(a4.outcome.outcome, Outcome::StoppedByUser, "{}", a4.log);
    assert!(a4.outcome.elapsed_ms >= Millis::from_secs(30));
    let s4 = a4.step(&s3.cursor, &sigs);
    assert_eq!(s4.advance, Advance::Keep);
    assert_eq!(
        s4.verdict,
        Some(Verdict::Win),
        "a user stop after 30 s is a success"
    );
    learned.record(
        attempt_key(&a4.plan, &ctx).unwrap(),
        Verdict::Win,
        &a4.outcome.outcome,
        false,
        3,
    );

    // Next time: the winner is the head, off probation; DXMT stays behind it.
    let winner = learned.winner(&ctx).expect("DXVK won");
    assert_eq!(winner.key.renderer.as_str(), "dxvk-macos-1.10.3");
    assert_eq!(learned.ran(&ctx), [rid("dxvk-macos-1.10.3")]);
    let again = from_store(&base, &learned, &ctx);
    let plan5 = wtm_plan::plan(&again).unwrap();
    assert_eq!(chain(&plan5)[..2], ["dxvk-macos-1.10.3", "dxmt-0.80"]);
    assert_eq!(plan5.chain[0].why, Layer::Learned);
    assert_eq!(plan5.chosen, 0);
    assert!(!plan5.telemetry.probation);
    assert_eq!(
        plan5.env.get("WINEDEBUG"),
        Some("-all"),
        "quiet off probation"
    );

    finish(case, &sup, &w).await;
}

#[tokio::test]
async fn select_learned_winner_first() {
    let mut case = start!("select_learned_winner_first");
    let app = app!(testapp("d3d11tri.exe"));
    let w = world(&case).await;
    let mut prefix = w.prefix(&mut case, "learned");
    let sup = w.supervisor(&case);
    let mut attached = false;
    let game = game(
        app.parent().unwrap(),
        "d3d11tri.exe",
        GfxApi::D3d11,
        Bitness::X64,
        DrmKind::None,
    );
    let base = inputs(&w, &game, &prefix, w.dev.installed_set(), &SHORT);
    let ctx = learn_context(&base).unwrap();
    // What an earlier loop left: DXMT failed, DXVK (on MoltenVK 1.4.2) won.
    let mut learned = LearnedResults::default();
    learned.record(
        ctx.key(rid("dxmt-0.80"), None),
        Verdict::Fail,
        &Outcome::Crash {
            code: 1,
            signature: None,
        },
        false,
        1,
    );
    learned.record(
        ctx.key(rid("dxvk-macos-1.10.3"), Some(rid("moltenvk-1.4.2"))),
        Verdict::Win,
        &Outcome::StoppedByUser,
        false,
        2,
    );
    let mut inputs = base.clone();
    inputs.learned = learned.winner(&ctx);
    let plan = wtm_plan::plan(&inputs).unwrap();
    assert_eq!(chain(&plan)[..2], ["dxvk-macos-1.10.3", "dxmt-0.80"]);
    assert_eq!(plan.chain[0].why, Layer::Learned);
    assert_eq!(
        plan.chain[0].vulkan_driver.as_ref().map(RendererId::as_str),
        Some("moltenvk-1.4.2")
    );
    assert!(
        !plan.telemetry.probation,
        "the learned winner is not on probation"
    );
    assert_eq!(
        plan.env.get("WINEDEBUG"),
        Some("-all"),
        "the prefix's quiet default"
    );
    let a = attempt(
        &mut case,
        &w,
        &sup,
        &mut prefix,
        &mut attached,
        plan,
        "learned-dxvk",
        None,
    )
    .await;
    assert_eq!(
        a.outcome.outcome,
        Outcome::CleanExit { code: 0 },
        "{}",
        a.log
    );
    assert!(a.log.contains("PASS d3d11"), "{}", a.log);
    assert_eq!(
        a.kv("feature_level"),
        Some("11_0"),
        "Wine loaded the learned DXVK, not DXMT (11_1):\n{}",
        a.log
    );
    // Off probation a failure would keep the renderer; a short clean run neither wins nor fails.
    let s = a.step(&FallbackCursor::default(), &signatures());
    assert_eq!((s.advance, s.verdict), (Advance::Keep, None));

    // A new recipe revision outranks the winner learned under the old one (§10.4).
    let mut newer = inputs.clone();
    newer.config.recipe = Some("d3d11tri@2".into());
    let p2 = wtm_plan::plan(&newer).unwrap();
    assert_eq!(chain(&p2)[0], "dxmt-0.80");
    assert_eq!(p2.chain[0].why, Layer::Global);
    assert!(p2.telemetry.probation);
    let ctx2 = learn_context(&newer).unwrap();
    assert!(learned.winner(&ctx2).is_none(), "another context");

    finish(case, &sup, &w).await;
}

#[tokio::test]
async fn select_drm_signature_no_advance() {
    let mut case = start!("select_drm_signature_no_advance");
    let apps = case.dir().join("apps");
    let _exe = app!(testapp_into("drmexit.exe", &apps));
    let w = world(&case).await;
    let sigs = signatures();
    let mut prefix = w.prefix(&mut case, "drm");
    let sup = w.supervisor(&case);
    let mut attached = false;
    let game = game(
        &apps,
        "drmexit.exe",
        GfxApi::D3d11,
        Bitness::X64,
        DrmKind::None,
    );
    let base = inputs(&w, &game, &prefix, w.dev.installed_set(), &[]);
    let plan = wtm_plan::plan(&base).unwrap();
    assert_eq!(plan.chosen_choice().unwrap().renderer.as_str(), "dxmt-0.80");
    assert!(plan.telemetry.probation);
    let a = attempt(
        &mut case,
        &w,
        &sup,
        &mut prefix,
        &mut attached,
        plan,
        "drm",
        None,
    )
    .await;
    assert!(
        a.log.contains("[S_API FAIL] SteamAPI_Init() failed"),
        "{}",
        a.log
    );
    assert_eq!(
        a.kv("feature_level"),
        Some("11_1"),
        "DXMT itself was fine:\n{}",
        a.log
    );
    assert_eq!(a.outcome.outcome, Outcome::SteamNotReady, "{}", a.log);
    assert!(
        a.outcome.elapsed_ms < Millis::from_secs(20),
        "an early exit"
    );
    let s = a.step(&base.cursor, &sigs);
    assert_eq!(
        s.advance,
        Advance::RerouteToSteam,
        "a DRM signature reroutes, it never advances the chain"
    );
    assert_eq!(s.verdict, None, "nothing is learned against the renderer");
    assert!(s.toast.is_none());
    // The planner, asked again with the cursor, would still start at DXMT: the chain did not move
    // (a local game cannot be rerouted: it is not a Steam title).
    assert!(matches!(
        wtm_plan::reroute_to_steam(&base, &a.plan, &prefix),
        Err(wtm_plan::Error::NotASteamTitle(_))
    ));
    // The same early exit without the signature is renderer-class on probation: it would advance.
    let bare = Outcome::Crash {
        code: 1,
        signature: None,
    };
    let would = wtm_plan::advance(
        &a.plan,
        &base.cursor,
        &OutcomeFacts {
            outcome: &bare,
            elapsed: a.outcome.elapsed_ms,
            signatures: &sigs,
        },
    );
    assert_eq!(would, Advance::Next { chosen: 1 });
    // Already in the Steam prefix, the same signature keeps the renderer (the client was not
    // ready; the session asks for it).
    let mut in_steam = a.plan.clone();
    in_steam.steam = Some(SteamNeeds {
        appid: 480,
        gate: true,
        launch: SteamLaunch::Direct,
        cloud: CloudPolicy::ViaApi,
    });
    assert_eq!(
        wtm_plan::advance(
            &in_steam,
            &base.cursor,
            &OutcomeFacts {
                outcome: &a.outcome.outcome,
                elapsed: a.outcome.elapsed_ms,
                signatures: &sigs,
            },
        ),
        Advance::Keep
    );

    finish(case, &sup, &w).await;
}

#[tokio::test]
async fn select_probe_skips_broken_dxmt() {
    let mut case = start!("select_probe_skips_broken_dxmt");
    let app = app!(testapp("d3d11tri.exe"));
    let apps = fixtures_path(app.parent().unwrap());
    let w = world(&case).await;
    let mut installed = w.dev.installed_set();
    break_dxmt(&mut installed, &case.dir().join("store"));
    let mut game_prefix = w.prefix(&mut case, "game");
    let sup = w.supervisor(&case);
    let game = game(
        app.parent().unwrap(),
        "d3d11tri.exe",
        GfxApi::D3d11,
        Bitness::X64,
        DrmKind::None,
    );
    let mut inputs = inputs(&w, &game, &game_prefix, installed, &SHORT);
    let mut probes: Vec<ProbeRecord> = Vec::new();
    let mut ran: Vec<String> = Vec::new();

    // Probe until the chosen step is validated (at most one probe per chain step).
    let plan = loop {
        let plan = wtm_plan::plan(&inputs).unwrap();
        let Some(pc) = probe_case(&inputs, &plan, &probes) else {
            break plan;
        };
        assert_eq!(pc.app, "d3d11tri.exe");
        assert_eq!(pc.args, PROBE_ARGS);
        assert!(
            probes.len() < plan.chain.len() + 1,
            "the probe loop is bounded"
        );
        // A throwaway prefix (a fresh clone of the template the game prefix came from), never
        // the game's own.
        let mut clone = w.prefix(&mut case, &format!("probe-{}", probes.len()));
        let mut clone_attached = false;
        let pi = probe_inputs(&inputs, &pc, clone.clone(), &apps).unwrap();
        let pp = wtm_plan::plan(&pi).unwrap();
        assert_eq!(pp.prefix, clone.meta.id);
        assert_ne!(pp.prefix, game_prefix.meta.id);
        assert!(matches!(pp.kind, SessionKind::Canary(_)));
        let name = format!("probe-{}", pc.key.renderer);
        let r = attempt(
            &mut case,
            &w,
            &sup,
            &mut clone,
            &mut clone_attached,
            pp,
            &name,
            None,
        )
        .await;
        ran.push(name);
        let lines: Vec<&str> = r.log.lines().collect();
        let rec = probe_record(&pc, &r.outcome.outcome, &lines, r.outcome.elapsed_ms, 1);
        eprintln!("probe {}: passed={}", pc.key.renderer, rec.passed);
        probes.push(rec);
        let mut again = inputs.clone();
        again.template_report = None;
        wtm_plan::probe::apply_probes(&mut again, &probes);
        inputs = again;
    };
    assert_eq!(ran, ["probe-dxmt-0.80", "probe-dxvk-macos-1.10.3"]);
    assert!(!probes[0].passed, "the broken DXMT fails its probe");
    assert!(probes[1].passed, "DXVK passes");
    assert_eq!(
        plan.chosen_choice().unwrap().renderer.as_str(),
        "dxvk-macos-1.10.3"
    );
    assert!(
        plan.rejected
            .iter()
            .any(|r| r.renderer.as_str() == "dxmt-0.80"
                && r.reason
                    == RejectReason::ValidationFailed {
                        canary: Some(CanaryId::new("probe-d3d11tri-dxmt-0.80").unwrap())
                    }),
        "{:?}",
        plan.rejected
    );

    // The game's own first launch: DXVK, in its prefix, which never ran DXMT.
    let mut attached = false;
    let a = attempt(
        &mut case,
        &w,
        &sup,
        &mut game_prefix,
        &mut attached,
        plan,
        "game",
        None,
    )
    .await;
    assert_eq!(
        a.outcome.outcome,
        Outcome::CleanExit { code: 0 },
        "{}",
        a.log
    );
    assert_eq!(a.kv("feature_level"), Some("11_0"), "{}", a.log);
    use wtm_supervisor::journal::SessionJournal as _;
    let in_game: Vec<Option<String>> = sup
        .journal()
        .list()
        .unwrap()
        .into_iter()
        .filter(|r| r.prefix == game_prefix.meta.id)
        .map(|r| r.renderer.map(|x| x.to_string()))
        .collect();
    assert_eq!(in_game, [Some("dxvk-macos-1.10.3".to_owned())]);

    finish(case, &sup, &w).await;
}

fn fixtures_path(p: &std::path::Path) -> UnixPath {
    UnixPath::new(p).unwrap()
}
