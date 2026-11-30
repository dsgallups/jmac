//! The self-healing loop (ARCHITECTURE §10.5): what to do after a launch ended.
//!
//! **Classification order.** Non-renderer causes are ruled out first, and none of them ever
//! advances the renderer chain:
//! 1. DRM (`Outcome::SteamNotReady`, or a crash whose signature class is `drm`) → reroute to the
//!    Steam prefix (`RerouteToSteam`; `steam::reroute_to_steam` makes the next plan), or `Keep`
//!    when the launch already ran there (the client was not ready; the session asks for it);
//! 2. launcher hand-off markers (`LauncherHandoff`, `NeedsLauncher`, class `launcher`) → `Keep`;
//! 3. disk full (class `disk-full`) → `Keep`.
//!
//! Then a clean or user-ended run keeps the plan, and an `EXCEPTION_ILLEGAL_INSTRUCTION`
//! signature (class `cpu`) retries once with `ROSETTA_ADVERTISE_AVX=1`. Only on probation (the
//! chosen renderer has not won for this build: no recorded verdict, or a latest verdict that is a
//! failure) may a **renderer-class** outcome advance the chain: no window;
//! an exit within `early_exit` (20 s) with a non-zero Windows exit code, or rc 3; a renderer
//! signature (for the renderer that ran, when the signature names renderers); or the same crash
//! signature twice in a row on the same renderer. At most 3 attempts per launch, and an
//! exhausted chain is `Exhausted` ("Needs attention"): the planner never loops.

use wtm_model::catalog::{SignatureClass, SignaturesFile};
use wtm_model::{Advance, FallbackCursor, LaunchPlan, Millis, Outcome, SignatureId};

/// One finished attempt, as the supervisor classified it.
#[derive(Debug, Clone, Copy)]
pub struct OutcomeFacts<'a> {
    pub outcome: &'a Outcome,
    /// Process start → exit (or → the classification).
    pub elapsed: Millis,
    /// `catalog/signatures.toml`, which gives a crash signature its class.
    pub signatures: &'a SignaturesFile,
}

/// The class of a `catalog/signatures.toml` id.
pub fn signature_class(signatures: &SignaturesFile, id: &SignatureId) -> Option<SignatureClass> {
    signatures
        .signatures
        .iter()
        .find(|s| &s.id == id)
        .map(|s| s.class)
}

fn crash_signature(o: &Outcome) -> Option<&SignatureId> {
    match o {
        Outcome::Crash {
            signature: Some(s), ..
        } => Some(s),
        _ => None,
    }
}

/// Whether the outcome is renderer-class for the renderer that ran (§10.5 "Advance").
fn renderer_class(
    plan: &LaunchPlan,
    cursor: &FallbackCursor,
    facts: &OutcomeFacts<'_>,
    class: Option<SignatureClass>,
) -> bool {
    let chosen = plan.chosen_choice().map(|c| &c.renderer);
    match facts.outcome {
        Outcome::NoWindow => return true,
        Outcome::CleanExit { code } | Outcome::Crash { code, .. }
            if *code != 0 && (*code == 3 || facts.elapsed <= plan.deadlines.early_exit) =>
        {
            return true;
        }
        _ => {}
    }
    let Some(sig) = crash_signature(facts.outcome) else {
        return false;
    };
    if class == Some(SignatureClass::Renderer) {
        let entry = facts.signatures.signatures.iter().find(|s| &s.id == sig);
        let for_this = entry.is_none_or(|e| {
            e.renderers.is_empty() || chosen.is_some_and(|c| e.renderers.contains(c))
        });
        if for_this {
            return true;
        }
    }
    // The same crash signature twice in a row on the same renderer.
    cursor.attempts.last().is_some_and(|prev| {
        Some(&prev.renderer) == chosen && crash_signature(&prev.outcome) == Some(sig)
    })
}

/// What the self-healing loop does after `facts` for `plan`. `cursor` holds the attempts made
/// before this one (the `PlanInputs.cursor` the plan was made with).
pub fn advance(plan: &LaunchPlan, cursor: &FallbackCursor, facts: &OutcomeFacts<'_>) -> Advance {
    let class = crash_signature(facts.outcome).and_then(|s| signature_class(facts.signatures, s));
    // Already in the Steam prefix (with or without the gate): the client was not ready, which
    // the session asks for; only a launch in a game's own prefix moves.
    let drm = || {
        if plan.steam.is_some() || crate::steam::is_steam_prefix_id(&plan.prefix) {
            Advance::Keep
        } else {
            Advance::RerouteToSteam
        }
    };
    // 1–3: DRM, launcher, disk full: never a renderer advance.
    match facts.outcome {
        Outcome::SteamNotReady => return drm(),
        Outcome::LauncherHandoff | Outcome::NeedsLauncher { .. } => return Advance::Keep,
        _ => {}
    }
    match class {
        Some(SignatureClass::Drm) => return drm(),
        Some(SignatureClass::Launcher | SignatureClass::DiskFull) => return Advance::Keep,
        _ => {}
    }
    // A clean exit or a user stop is not a failure; a hang is the user's call.
    if matches!(
        facts.outcome,
        Outcome::CleanExit { code: 0 } | Outcome::StoppedByUser | Outcome::Hung | Outcome::Orphaned
    ) {
        return Advance::Keep;
    }
    let attempts = cursor.attempts.len() + 1;
    if class == Some(SignatureClass::Cpu)
        && !cursor.avx_retried
        && plan.env.get("ROSETTA_ADVERTISE_AVX").is_none()
    {
        return if attempts >= FallbackCursor::MAX_ATTEMPTS {
            Advance::Exhausted
        } else {
            Advance::RetryWithAvx
        };
    }
    // After probation a crash never changes the renderer silently.
    if !plan.telemetry.probation || plan.chain.is_empty() {
        return Advance::Keep;
    }
    if !renderer_class(plan, cursor, facts, class) {
        return Advance::Keep;
    }
    let next = usize::from(plan.chosen) + 1;
    if attempts >= FallbackCursor::MAX_ATTEMPTS || next >= plan.chain.len() {
        return Advance::Exhausted;
    }
    Advance::Next {
        chosen: u8::try_from(next).unwrap_or(u8::MAX),
    }
}
