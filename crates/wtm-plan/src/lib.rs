//! wtm-plan: the pure planner (ARCHITECTURE §10, §11.3): renderer selection, lane routing,
//! precedence, environment assembly, prefix ops, the `LaunchPlan`, and the self-healing
//! `advance()`.
//!
//! Owner: Team Graphics B (WP-1.3b) (docs/MILESTONES.md). The surface, its rules and the
//! deviations from the ARCHITECTURE sketches are in `docs/design/interfaces/wtm-plan.md`.
//!
//! Everything here is a pure function of its arguments: no I/O, no clock, no randomness, no
//! tokio. The same [`PlanInputs`](wtm_model::PlanInputs) always give the same
//! [`LaunchPlan`](wtm_model::LaunchPlan), and `PlanProvenance::inputs_hash` is the sha256 of the
//! serialised inputs, so `plan.json` can be replayed.
//!
//! - [`route`]: which installed runtime a new prefix should use (§10.3 lane routing). Callers run
//!   it before a game's prefix exists, then create (or look up) the prefix and call [`plan`].
//! - [`plan`]: the launch for a prefix: the API, the filtered renderer chain with every
//!   rejection (§10.2, §10.4), the program, the environment built from nothing (§11.3), the
//!   prefix ops (§9.2), deadlines, Steam needs and provenance.
//! - [`advance`]: what the self-healing loop does after an outcome (§10.5).
//! - [`learn_key`]: the learned-results key of a finished launch, for the session layer.
//! - Steam-aware planning (WP-3.9, [`steam`]): [`placement`] (Steam prefix or the game's own,
//!   §10.3 rule 1), [`needs_steam_client`], [`cloud_policy`] (§12.3), and [`reroute_to_steam`],
//!   the plan after a `SteamNotReady` outcome (§7.6).
//! - [`frame_cap`]: how a launch's frames are paced (R30: wined3d-GL over the Metal-paced GL
//!   module, `pacing`).
//! - [`launch_args`]: `launch.args` with the placeholders `{display.width}`/`{display.height}`
//!   filled from `host.displays` (`args`), as the program and `game explain` get them.
//! - Self-healing (WP-4.1, §10.5, §10.6): [`fallback::step`] (one turn of the loop: the next
//!   cursor, the learned verdict, the toast), [`learn`] (the learned results a game keeps:
//!   winners, the wins that end probation, "Needs attention", probe verdicts; [`learn_context`])
//!   and [`probe`] (the pre-launch canary probe: which test app, its inputs, and failed probes as
//!   `validation_failed`). Core pre-declared their types in M4 Wave 0 (contracts C2).
//! - The renderer-native frame cap (§11.4, WP-4.1): `graphics.max_fps` as DXMT, DXVK-macOS,
//!   DXVK 3.x or D3DMetal take it, rounded down to a divisor of the main display's refresh rate
//!   ([`frame_cap`] reports it as [`FrameCap::Renderer`]'s `max_fps`).
#![forbid(unsafe_code)]

mod advance;
mod args;
mod chain;
mod env;
mod error;
pub mod fallback;
mod hash;
pub mod learn;
mod ops;
mod pacing;
mod planner;
pub mod probe;
mod program;
mod route;
pub mod steam;

pub use advance::{OutcomeFacts, advance, signature_class};
pub use args::{display_size, launch_args, uses_display};
pub use error::Error;
pub use fallback::{LoopStep, Seen, Toast, display_name, step};
pub use hash::{artifact_set_hash, inputs_hash};
pub use learn::{
    LearnContext, LearnedResults, ProbeRecord, SuccessRule, Verdict, after_window, learn_context,
};
pub use pacing::{FrameCap, frame_cap};
pub use planner::{learn_key, plan};
pub use route::{Route, route};
pub use steam::{
    Placement, Reroute, cloud_policy, needs_steam_client, placement, reroute_to_steam,
};
