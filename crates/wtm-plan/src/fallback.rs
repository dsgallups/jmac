//! One turn of the self-healing loop (ARCHITECTURE §10.5), for the launch path: after an attempt
//! ends, [`step`] says what happens next, how the next plan's [`FallbackCursor`] looks, what the
//! learned store records and what the user is told.
//!
//! Owner: WP-4.1 (Team Graphics). Core pre-declared [`LoopStep`] and [`Toast`] in M4 Wave 0
//! (contracts C2); the sessions composer (WP-4.2) runs the loop through the core's
//! `learned::after_attempt`, and the `select_*` integration tests run it directly:
//!
//! ```text
//! cursor = default
//! loop {
//!     plan = plan(inputs with cursor)            // starts at the first untried step
//!     outcome = run(plan)
//!     s = step(&plan, &cursor, &facts, &seen, &SuccessRule::default())
//!     record s.verdict for attempt_key(&plan, ctx) in the learned store
//!     match s.advance {
//!         Next { .. } | RetryWithAvx => { toast(s.toast); cursor = s.cursor; continue }
//!         Exhausted => { "Needs attention" with s.cursor.attempts; break }
//!         RerouteToSteam => { reroute_to_steam(..); break }   // the chain never advances
//!         Keep => break,
//!     }
//! }
//! ```
//!
//! A DRM outcome (`SteamNotReady`, a `drm`-class signature: `advance()`'s `RerouteToSteam`) and a
//! launcher outcome (`LauncherHandoff`, `NeedsLauncher`, a `launcher`-class signature) are
//! classified first: they never advance the chain and record no verdict, however long a window
//! lived (a pre-launcher or config window left open says nothing about the game's renderer).
//! Otherwise a success (`SuccessRule`: a window plus 120 s alive, or a user stop or the game's own
//! exit 0 after 30 s) is a `Win` and ends the loop: a renderer that worked for that long is not
//! advanced away from, even if the game crashes afterwards (after probation a crash never changes
//! the renderer silently).

use crate::advance::{OutcomeFacts, advance, signature_class};
use crate::learn::{SuccessRule, Verdict};
use wtm_model::catalog::SignatureClass;
use wtm_model::{Advance, Attempt, FallbackCursor, LaunchPlan, Millis, Outcome, RendererId};

/// What one finished attempt leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopStep {
    pub advance: Advance,
    /// The cursor the next plan is made with: this attempt appended (and `avx_retried` after
    /// `RetryWithAvx`).
    pub cursor: FallbackCursor,
    /// What the learned store records for the attempt's renderer (`None`: nothing, e.g. a DRM or
    /// launcher outcome, or a crash after probation).
    pub verdict: Option<Verdict>,
    /// The switch the user sees ("DXMT failed to start; switched to DXVK"), for `Next` and
    /// `RetryWithAvx`.
    pub toast: Option<Toast>,
}

/// The toast of a renderer switch (`SessionEvent::FallbackAdvanced`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub from: RendererId,
    pub to: RendererId,
    pub message: String,
}

/// What the session saw of an attempt besides its outcome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    /// A window appeared (the supervisor's journal: `first_window_at_us`).
    pub windowed: bool,
    /// How long it lived after its first window (`learn::after_window`), when measured.
    pub after_window: Option<Millis>,
}

/// A renderer's name for people (`dxmt-0.80` → `DXMT`).
pub fn display_name(id: &RendererId) -> String {
    let s = id.as_str();
    let known: [(&str, &str); 14] = [
        ("dxmt", "DXMT"),
        ("dxvk-macos", "DXVK"),
        ("dxvk", "DXVK"),
        ("d3dmetal", "D3DMetal"),
        ("vkd3d-proton", "VKD3D-Proton"),
        ("vkd3d-wine", "vkd3d"),
        ("wined3d-gl", "wined3d (OpenGL)"),
        ("wined3d-vk", "wined3d (Vulkan)"),
        ("winemetalgl", "WineMetalGL"),
        ("apple-gl", "Apple OpenGL"),
        ("winevulkan", "Vulkan (MoltenVK)"),
        ("cnc-ddraw", "cnc-ddraw"),
        ("moltenvk-fork", "MoltenVK (fork)"),
        ("moltenvk", "MoltenVK"),
    ];
    known
        .iter()
        .find(|(p, _)| s.starts_with(p))
        .map_or_else(|| s.to_owned(), |(_, n)| (*n).to_owned())
}

/// The cursor after `plan`'s attempt ended with `facts.outcome`.
pub fn next_cursor(
    plan: &LaunchPlan,
    cursor: &FallbackCursor,
    facts: &OutcomeFacts<'_>,
) -> FallbackCursor {
    let mut c = cursor.clone();
    if let Some(choice) = plan.chosen_choice() {
        c.attempts.push(Attempt {
            chosen: plan.chosen,
            renderer: choice.renderer.clone(),
            outcome: facts.outcome.clone(),
        });
    }
    c
}

/// Whether `facts` is a DRM or launcher outcome (`advance()`'s classes 1 and 2): it says nothing
/// about the renderer that ran.
fn drm_or_launcher(facts: &OutcomeFacts<'_>) -> bool {
    match facts.outcome {
        Outcome::SteamNotReady | Outcome::LauncherHandoff | Outcome::NeedsLauncher { .. } => true,
        Outcome::Crash {
            signature: Some(sig),
            ..
        } => matches!(
            signature_class(facts.signatures, sig),
            Some(SignatureClass::Drm | SignatureClass::Launcher)
        ),
        _ => false,
    }
}

/// What happens after `plan`'s attempt (see the module docs).
pub fn step(
    plan: &LaunchPlan,
    cursor: &FallbackCursor,
    facts: &OutcomeFacts<'_>,
    seen: &Seen,
    rule: &SuccessRule,
) -> LoopStep {
    let mut next = next_cursor(plan, cursor, facts);
    if drm_or_launcher(facts) {
        return LoopStep {
            advance: advance(plan, cursor, facts),
            cursor: next,
            verdict: None,
            toast: None,
        };
    }
    let ran = plan.chosen_choice().map(|c| c.renderer.clone());
    if rule.ended(
        facts.outcome,
        facts.elapsed,
        seen.after_window,
        seen.windowed,
    ) {
        return LoopStep {
            advance: Advance::Keep,
            cursor: next,
            verdict: ran.map(|_| Verdict::Win),
            toast: None,
        };
    }
    let advance = advance(plan, cursor, facts);
    let (verdict, toast) = match (&advance, &ran) {
        (Advance::Next { chosen }, Some(from)) => {
            let to = plan
                .chain
                .get(usize::from(*chosen))
                .map(|c| c.renderer.clone());
            let toast = to.map(|to| Toast {
                message: format!(
                    "{} failed to start; switched to {}",
                    display_name(from),
                    display_name(&to)
                ),
                from: from.clone(),
                to,
            });
            (Some(Verdict::Fail), toast)
        }
        (Advance::Exhausted, Some(_)) => (Some(Verdict::Fail), None),
        (Advance::RetryWithAvx, Some(from)) => {
            next.avx_retried = true;
            (
                None,
                Some(Toast {
                    from: from.clone(),
                    to: from.clone(),
                    message: format!(
                        "{} hit an unsupported CPU instruction; retrying with AVX",
                        display_name(from)
                    ),
                }),
            )
        }
        (Advance::RetryWithAvx, None) => {
            next.avx_retried = true;
            (None, None)
        }
        _ => (None, None),
    };
    LoopStep {
        advance,
        cursor: next,
        verdict,
        toast,
    }
}
