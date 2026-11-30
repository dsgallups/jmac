//! The self-healing loop (ARCHITECTURE §10.5): classification order first (DRM, launcher, disk
//! full never advance the chain), then renderer-class outcomes on probation only, at most three
//! attempts.

mod common;

use common::*;
use proptest::prelude::*;
use wtm_model::catalog::{SignatureClass, SignaturesFile};
use wtm_model::*;
use wtm_plan::{OutcomeFacts, advance};

fn signatures() -> SignaturesFile {
    catalog().signatures
}

fn sig(id: &str) -> Option<SignatureId> {
    Some(SignatureId::new(id).unwrap())
}

/// A probation plan for D3D11 x64: [dxmt, dxvk], chosen 0.
fn d3d11_plan() -> LaunchPlan {
    wtm_plan::plan(&inputs(&[GfxApi::D3d11], Bitness::X64)).unwrap()
}

fn run(plan: &LaunchPlan, cursor: &FallbackCursor, outcome: Outcome, secs: u64) -> Advance {
    let s = signatures();
    advance(
        plan,
        cursor,
        &OutcomeFacts {
            outcome: &outcome,
            elapsed: Millis::from_secs(secs),
            signatures: &s,
        },
    )
}

fn crash(code: i32, signature: &str) -> Outcome {
    Outcome::Crash {
        code,
        signature: sig(signature),
    }
}

#[test]
fn drm_is_never_an_advance() {
    let p = d3d11_plan();
    let c = FallbackCursor::default();
    assert_eq!(
        run(&p, &c, Outcome::SteamNotReady, 2),
        Advance::RerouteToSteam
    );
    assert_eq!(
        run(&p, &c, crash(1, "steam-api-init-failed"), 2),
        Advance::RerouteToSteam,
        "an early non-zero exit with a DRM signature is not renderer-class"
    );
    // Already in the Steam prefix: the client was not ready; keep the renderer.
    let mut steam = p.clone();
    steam.steam = Some(SteamNeeds {
        appid: 588430,
        gate: true,
        launch: SteamLaunch::Direct,
        cloud: CloudPolicy::ViaApi,
    });
    assert_eq!(run(&steam, &c, Outcome::SteamNotReady, 2), Advance::Keep);
    assert_eq!(
        run(&steam, &c, crash(1, "steam-restart-app"), 1),
        Advance::Keep
    );
}

#[test]
fn launcher_and_disk_full_come_before_the_renderer() {
    let p = d3d11_plan();
    let c = FallbackCursor::default();
    assert_eq!(run(&p, &c, Outcome::LauncherHandoff, 1), Advance::Keep);
    assert_eq!(
        run(
            &p,
            &c,
            Outcome::NeedsLauncher {
                launcher: "ea-app".into()
            },
            1
        ),
        Advance::Keep
    );
    assert_eq!(run(&p, &c, crash(1, "ea-app-handoff"), 1), Advance::Keep);
    assert_eq!(run(&p, &c, crash(5, "disk-full"), 1), Advance::Keep);
}

#[test]
fn renderer_class_outcomes_advance_on_probation() {
    let p = d3d11_plan();
    assert!(p.telemetry.probation);
    let c = FallbackCursor::default();
    let next = Advance::Next { chosen: 1 };
    assert_eq!(run(&p, &c, Outcome::NoWindow, 60), next);
    assert_eq!(
        run(&p, &c, Outcome::CleanExit { code: 1 }, 5),
        next,
        "early non-zero exit"
    );
    assert_eq!(
        run(&p, &c, Outcome::CleanExit { code: 3 }, 90),
        next,
        "rc 3"
    );
    assert_eq!(run(&p, &c, crash(1, "dxmt-device-error"), 90), next);
    assert_eq!(run(&p, &c, crash(1, "vk-device-lost"), 90), next);
    // A renderer signature of another renderer, late: not this renderer's failure.
    assert_eq!(run(&p, &c, crash(1, "dxvk-init-failed"), 90), Advance::Keep);
    // A late page fault is a crash, not a renderer failure…
    assert_eq!(run(&p, &c, crash(5, "page-fault"), 90), Advance::Keep);
    // …unless the same signature repeats on the same renderer.
    let mut c2 = FallbackCursor::default();
    c2.attempts.push(Attempt {
        chosen: 0,
        renderer: rid("dxmt-0.80"),
        outcome: crash(5, "page-fault"),
    });
    assert_eq!(
        run(&p, &c2, crash(5, "page-fault"), 90),
        Advance::Next { chosen: 1 }
    );
    // Clean, user-ended and hung runs keep the plan.
    for o in [
        Outcome::CleanExit { code: 0 },
        Outcome::StoppedByUser,
        Outcome::Hung,
        Outcome::Orphaned,
    ] {
        assert_eq!(run(&p, &c, o.clone(), 5), Advance::Keep, "{o:?}");
    }
}

#[test]
fn after_probation_a_crash_never_changes_the_renderer() {
    let mut p = d3d11_plan();
    p.telemetry.probation = false;
    let c = FallbackCursor::default();
    assert_eq!(run(&p, &c, Outcome::NoWindow, 60), Advance::Keep);
    assert_eq!(run(&p, &c, crash(1, "dxmt-device-error"), 1), Advance::Keep);
}

#[test]
fn the_loop_is_bounded() {
    let mut p = d3d11_plan();
    // The last step of the chain: nothing left.
    p.chosen = 1;
    assert_eq!(
        run(&p, &FallbackCursor::default(), Outcome::NoWindow, 60),
        Advance::Exhausted
    );
    // Three attempts at most.
    p.chosen = 0;
    let mut c = FallbackCursor::default();
    for _ in 0..2 {
        c.attempts.push(Attempt {
            chosen: 0,
            renderer: rid("dxmt-0.80"),
            outcome: Outcome::NoWindow,
        });
    }
    assert_eq!(run(&p, &c, Outcome::NoWindow, 60), Advance::Exhausted);
}

#[test]
fn illegal_instruction_retries_once_with_avx() {
    let p = d3d11_plan();
    let c = FallbackCursor::default();
    assert_eq!(
        run(&p, &c, crash(-1073741795, "illegal-instruction"), 3),
        Advance::RetryWithAvx
    );
    // The retry ran (AVX advertised): another illegal instruction is an early crash now.
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.cursor.attempts.push(Attempt {
        chosen: 0,
        renderer: rid("dxmt-0.80"),
        outcome: crash(-1073741795, "illegal-instruction"),
    });
    i.cursor.avx_retried = true;
    let retry = wtm_plan::plan(&i).unwrap();
    assert_eq!(retry.env.get("ROSETTA_ADVERTISE_AVX"), Some("1"));
    assert_eq!(
        run(
            &retry,
            &i.cursor,
            crash(-1073741795, "illegal-instruction"),
            3
        ),
        Advance::Next { chosen: 1 }
    );
}

#[test]
fn every_signature_class_is_known_to_the_loop() {
    let s = signatures();
    for e in &s.signatures {
        assert_eq!(wtm_plan::signature_class(&s, &e.id), Some(e.class));
    }
    assert!(wtm_plan::signature_class(&s, &SignatureId::new("no-such").unwrap()).is_none());
}

fn outcome_strategy() -> impl Strategy<Value = Outcome> {
    let s = signatures();
    let ids: Vec<Option<SignatureId>> = std::iter::once(None)
        .chain(s.signatures.iter().map(|e| Some(e.id.clone())))
        .collect();
    prop_oneof![
        (any::<i32>(), proptest::sample::select(ids))
            .prop_map(|(code, signature)| Outcome::Crash { code, signature }),
        any::<i32>().prop_map(|code| Outcome::CleanExit { code }),
        Just(Outcome::NoWindow),
        Just(Outcome::Hung),
        Just(Outcome::StoppedByUser),
        Just(Outcome::LauncherHandoff),
        Just(Outcome::NeedsLauncher {
            launcher: "ea-app".into()
        }),
        Just(Outcome::SteamNotReady),
        Just(Outcome::Orphaned),
    ]
}

fn is_class(s: &SignaturesFile, o: &Outcome, classes: &[SignatureClass]) -> bool {
    match o {
        Outcome::Crash {
            signature: Some(id),
            ..
        } => wtm_plan::signature_class(s, id).is_some_and(|c| classes.contains(&c)),
        _ => false,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Whatever the attempt history, a DRM, launcher or disk-full outcome never advances the
    /// renderer chain, and nothing ever moves backwards or past the chain.
    #[test]
    fn non_renderer_causes_never_advance(
        outcome in outcome_strategy(),
        secs in 0u64..200,
        chosen in 0u8..2,
        probation in any::<bool>(),
        in_steam in any::<bool>(),
        tried in 0usize..3,
        avx_retried in any::<bool>(),
    ) {
        let s = signatures();
        let mut p = d3d11_plan();
        p.chosen = chosen;
        p.telemetry.probation = probation;
        if in_steam {
            p.steam = Some(SteamNeeds {
                appid: 1,
                gate: true,
                launch: SteamLaunch::Direct,
                cloud: CloudPolicy::ViaApi,
            });
        }
        let mut c = FallbackCursor { avx_retried, ..FallbackCursor::default() };
        for _ in 0..tried {
            c.attempts.push(Attempt { chosen, renderer: rid("dxmt-0.80"), outcome: Outcome::NoWindow });
        }
        let a = advance(&p, &c, &OutcomeFacts { outcome: &outcome, elapsed: Millis::from_secs(secs), signatures: &s });
        let drm = matches!(outcome, Outcome::SteamNotReady) || is_class(&s, &outcome, &[SignatureClass::Drm]);
        let other = matches!(outcome, Outcome::LauncherHandoff | Outcome::NeedsLauncher { .. })
            || is_class(&s, &outcome, &[SignatureClass::Launcher, SignatureClass::DiskFull]);
        if drm {
            prop_assert_eq!(a.clone(), if in_steam { Advance::Keep } else { Advance::RerouteToSteam });
        }
        if other {
            prop_assert_eq!(a.clone(), Advance::Keep);
        }
        if let Advance::Next { chosen: n } = a {
            prop_assert!(probation, "advanced after probation");
            prop_assert_eq!(n, chosen + 1);
            prop_assert!(usize::from(n) < p.chain.len());
            prop_assert!(c.attempts.len() + 1 < FallbackCursor::MAX_ATTEMPTS);
        }
        if a == Advance::RerouteToSteam {
            prop_assert!(drm);
        }
    }
}
