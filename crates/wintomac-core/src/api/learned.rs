//! Learned results (ARCHITECTURE §10.5): the self-healing loop's winners.
//!
//! Owner: WP-4.1 (Team Graphics). Declared empty by WP-0.3; `game_reset_learned` lives in the
//! library API. New DTOs here are additive contract changes. M4 Wave 0 (contracts D3, D10)
//! declares the views WP-4.1 fills: `AttentionView`, `AttemptView`, `LearnedView`, `ProbeView`.

use crate::api::PathRef;
use serde::Serialize;
use wtm_model::{Outcome, RendererId};

/// "Needs attention" (§10.5): every step of the chain failed for this build (`GameDetail.attention`,
/// M4 contracts D3; WP-4.1 fills it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct AttentionView {
    /// The attempts of the loop that gave up, in order.
    pub attempts: Vec<AttemptView>,
    /// Why the other renderers were not tried (one line each).
    pub rejections: Vec<String>,
    /// The last attempt's log, for "Show log".
    pub last_log: Option<PathRef>,
}

/// One attempt of the self-healing loop (`AttentionView.attempts`; `RunReport.attempts`, D9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct AttemptView {
    pub renderer: RendererId,
    pub outcome: Outcome,
    /// UTC RFC 3339.
    pub at: String,
}

/// The learned winner of this build (`GameDetail.learned`, M4 contracts D3; WP-4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LearnedView {
    pub renderer: RendererId,
    pub wins: u32,
}

/// A canary probe's verdict (§10.6, `canary --game`; M4 contracts D10, C2's
/// `learned::probe_game`). CLI only (`CanaryReport.probe`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeView {
    pub renderer: RendererId,
    pub verdict: ProbeVerdict,
}

/// `probe.verdict=`. CLI only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProbeVerdict {
    Pass,
    Fail,
}

impl ProbeVerdict {
    pub fn key(self) -> &'static str {
        match self {
            ProbeVerdict::Pass => "pass",
            ProbeVerdict::Fail => "fail",
        }
    }
}
