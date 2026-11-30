//! Learned results (ARCHITECTURE §10.5): what the self-healing loop remembers per game build.
//!
//! Owner: WP-4.1 (Team Graphics). Core pre-declared the types in M4 Wave 0 (contracts C2) with the
//! parked `wp/4.1-self-healing-backends` shapes; WP-4.1 adds the rules. Pure data and rules: the
//! core persists [`LearnedResults`] (one per game, in `state.sqlite`'s `0060_learned.sql`
//! tables) and feeds the winner back into `PlanInputs.learned` (the planner moves it to the head
//! of the chain, `Layer::Learned`) and the renderers whose latest verdict is a win into
//! `PlanInputs.learned_ran` (probation, M4 contracts A6).
//!
//! - **Key.** A result is keyed by [`LearnKey`] = (game, build fingerprint, runtime digest,
//!   renderer, Vulkan driver, recipe revision, and the import digest of a renderer whose content
//!   can change under one id: D3DMetal, M4 contracts A5). Everything but the renderer, driver and
//!   import digest is the [`LearnContext`]: a new build, runtime or recipe revision starts a new
//!   context, so a winner learned under the old recipe never outranks the new recipe (§10.4). A
//!   new D3DMetal import (3.0 → 4.0b3) starts D3DMetal over inside the context: its old wins are
//!   not the winner and do not end its probation (probation again).
//! - **Success** ([`SuccessRule`], §10.5 as M4 contracts H4 folds it): a first window plus 120 s
//!   alive, or a user stop (wintomac's stop) or the game's own exit 0 after 30 s. A success is
//!   `Verdict::Win`; the latest win of a context is its winner.
//! - **Failure.** A renderer-class outcome on probation (one that `advance()` turns into `Next`
//!   or `Exhausted`) is `Verdict::Fail`. It never changes the chain by itself (only wins do), and
//!   it never ends probation: it is kept for "Why this renderer?" and the local rating (§14).
//! - **Probation** ([`LearnedResults::ran`]). A renderer leaves probation for a build by winning
//!   there, never by failing: it is trusted only while its latest recorded verdict for the build
//!   is a win. So the Play after a fallback whose good run was too short to count (under
//!   [`SuccessRule`]) starts on the failed renderer on probation again and falls back again,
//!   instead of ending as a plain crash (open item `second-failure-no-fallback`, 2026-11-14).
//! - **AVX.** A win with `ROSETTA_ADVERTISE_AVX=1` in the plan records `avx`, and later plans of
//!   the context advertise AVX from the start (the CPU fallback "is recorded", §10.5).
//! - **Needs attention.** An exhausted chain records an [`Attention`] for the context, cleared
//!   by the next win (or a reset).
//! - **Probes** (§10.6, `probe.rs`): the verdict of each canary probe ([`ProbeRecord`]), keyed by
//!   the renderer's own artifact set and the macOS build. They belong to this Mac, not to a game.

use crate::planner::recipe_rev;
use crate::probe::ProbeKey;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use wtm_model::{
    ArtifactKind, Attempt, BuildFingerprint, CanaryId, Digest, GameId, GfxApi, LaunchPlan,
    LearnKey, LearnedWinner, Millis, Outcome, PlanInputs, RendererId, RendererKind,
};

/// A learned result's key without the renderer: one game build on one runtime build under one
/// recipe revision. A new build, runtime or recipe revision starts a new context, so a winner
/// learned under the old recipe never outranks the new recipe (§10.4).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnContext {
    pub game: GameId,
    pub fingerprint: BuildFingerprint,
    /// The runtime's archive digest.
    pub runtime: Digest,
    /// `<recipe id>@<rev>` (`PlanProvenance.recipe_rev`).
    pub recipe_rev: Option<String>,
    /// The import digest of each imported renderer installed at plan time (today only
    /// `d3dmetal`), which [`LearnContext::key`] puts into `LearnKey.renderer_digest` (M4
    /// contracts A5). Not part of the build: two contexts that differ only here are the same
    /// build ([`LearnContext::same_build`]). Left out while empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub renderer_digests: BTreeMap<RendererId, Digest>,
}

impl LearnContext {
    /// The context of `key` (no import digests: a key carries only its own renderer's).
    pub fn of(key: &LearnKey) -> LearnContext {
        LearnContext {
            game: key.game.clone(),
            fingerprint: key.fingerprint.clone(),
            runtime: key.runtime,
            recipe_rev: key.recipe_rev.clone(),
            renderer_digests: BTreeMap::new(),
        }
    }

    /// Whether `other` is the same game build on the same runtime under the same recipe revision
    /// (the import digests aside).
    pub fn same_build(&self, other: &LearnContext) -> bool {
        self.game == other.game
            && self.fingerprint == other.fingerprint
            && self.runtime == other.runtime
            && self.recipe_rev == other.recipe_rev
    }

    /// Whether `key` belongs to this context's build (any import digest).
    pub fn covers(&self, key: &LearnKey) -> bool {
        key.game == self.game
            && key.fingerprint == self.fingerprint
            && key.runtime == self.runtime
            && key.recipe_rev == self.recipe_rev
    }

    /// Whether `key` belongs to this context and, for an imported renderer, to the import
    /// installed now (A5: a 3.0 → 4.0b3 import does not keep the old result).
    pub fn holds(&self, key: &LearnKey) -> bool {
        self.covers(key) && key.renderer_digest == self.renderer_digests.get(&key.renderer).copied()
    }

    /// The key of `renderer` (with `vulkan_driver`) in this context.
    pub fn key(&self, renderer: RendererId, vulkan_driver: Option<RendererId>) -> LearnKey {
        LearnKey {
            game: self.game.clone(),
            fingerprint: self.fingerprint.clone(),
            runtime: self.runtime,
            renderer_digest: self.renderer_digests.get(&renderer).copied(),
            renderer,
            vulkan_driver,
            recipe_rev: self.recipe_rev.clone(),
        }
    }
}

/// The import digest of every imported renderer (`kind = "imported"`) the inputs have an import
/// for (§8.4: `imported/<renderer id>…`, the same import the planner's chain uses).
pub fn import_digests(inputs: &PlanInputs) -> BTreeMap<RendererId, Digest> {
    inputs
        .catalog
        .renderers
        .iter()
        .filter(|r| r.kind == RendererKind::Imported)
        .filter_map(|r| {
            inputs
                .installed
                .artifacts
                .iter()
                .find(|a| {
                    a.kind == ArtifactKind::Imported
                        && a.artifact.id.name().starts_with(r.id.as_str())
                })
                .map(|a| (r.id.clone(), a.artifact.sha256))
        })
        .collect()
}

/// The context a launch from `inputs` learns under: its game's build on the prefix's runtime
/// under the config's recipe revision, with the installed imports' digests. `None` without a
/// game, an install or a prefix (a tool, the Steam client).
pub fn learn_context(inputs: &PlanInputs) -> Option<LearnContext> {
    let game = inputs.game.as_ref()?;
    let install = game.install.as_ref()?;
    let prefix = inputs.prefix.as_ref()?;
    Some(LearnContext {
        game: game.id.clone(),
        fingerprint: install.fingerprint.clone(),
        runtime: prefix.meta.runtime.sha256,
        recipe_rev: recipe_rev(&inputs.config),
        renderer_digests: import_digests(inputs),
    })
}

/// What counts as a success (§10.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuccessRule {
    /// A first window plus this long alive (120 s).
    pub alive_with_window: Millis,
    /// A user stop, or the game's own exit 0, after this long (30 s).
    pub stop_after: Millis,
}

impl Default for SuccessRule {
    fn default() -> SuccessRule {
        SuccessRule {
            alive_with_window: Millis::from_secs(120),
            stop_after: Millis::from_secs(30),
        }
    }
}

/// Where an attempt is when its success is judged.
#[derive(Debug, Clone, Copy)]
pub enum Progress<'a> {
    /// Still running; `windowed`: its first window has appeared.
    Running { windowed: bool },
    /// Ended with `outcome`; `windowed`: a window had appeared.
    Ended {
        outcome: &'a Outcome,
        windowed: bool,
    },
}

impl SuccessRule {
    /// Whether the attempt is a success after `elapsed` (process start → now, or → its end):
    ///
    /// - a window, then `alive_with_window` alive, whatever came after it;
    /// - wintomac's stop (Cmd-Q, `sessions stop`, `run --timeout`) after `stop_after`;
    /// - the game's own exit with code 0 after `stop_after` (a launcher that exits 0 at once is
    ///   not a success).
    pub fn is_success(&self, progress: Progress<'_>, elapsed: Millis) -> bool {
        match progress {
            Progress::Running { windowed } | Progress::Ended { windowed, .. }
                if windowed && elapsed >= self.alive_with_window =>
            {
                true
            }
            Progress::Running { .. } => false,
            Progress::Ended { outcome, .. } => match outcome {
                Outcome::StoppedByUser | Outcome::CleanExit { code: 0 } => {
                    elapsed >= self.stop_after
                }
                _ => false,
            },
        }
    }

    /// [`is_success`](Self::is_success) on a finished attempt: `after_window` is how long it lived
    /// after its first window ([`after_window`]: `elapsed_ms` minus `metrics.first_window_ms`,
    /// both from Play, M4 contracts A1), so the window rule counts from the window ("a window
    /// plus 120 s alive"); without it, `windowed` with the whole `elapsed`.
    pub fn ended(
        &self,
        outcome: &Outcome,
        elapsed: Millis,
        after_window: Option<Millis>,
        windowed: bool,
    ) -> bool {
        let windowed = windowed || after_window.is_some();
        let alive = after_window.unwrap_or(elapsed);
        if windowed && alive >= self.alive_with_window {
            return true;
        }
        self.is_success(
            Progress::Ended {
                outcome,
                windowed: false,
            },
            elapsed,
        )
    }
}

/// How long a finished session lived after its first window: Play → end (`elapsed_ms`) minus
/// Play → first window (`metrics.first_window_ms`), M4 contracts A1. The supervisor measures
/// `elapsed_ms`, `spawn_ms` and `first_window_ms` from one session start (Play), so `spawn_ms` is
/// already inside both and is not added again. `None` while the session did not measure its first
/// window (before WP-4.2's measurements).
pub fn after_window(record: &wtm_model::OutcomeRecord) -> Option<Millis> {
    let w = record.metrics.first_window_ms?;
    Some(Millis(record.elapsed_ms.0.saturating_sub(w.0)))
}

/// What one attempt says about its renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    Win,
    Fail,
}

/// One learned result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnedResult {
    pub key: LearnKey,
    pub wins: u32,
    pub failures: u32,
    /// The latest verdict.
    pub last: Verdict,
    /// The outcome of the latest attempt.
    pub last_outcome: Outcome,
    /// The latest win ran with `ROSETTA_ADVERTISE_AVX=1`.
    #[serde(default)]
    pub avx: bool,
    /// Unix seconds of the latest record (the caller's clock: this crate has none).
    pub updated_at: u64,
}

/// "Needs attention" (§10.5): every step of the chain failed for this context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attention {
    pub context: LearnContext,
    pub api: Option<GfxApi>,
    /// The attempts of the loop that gave up, in order.
    pub attempts: Vec<Attempt>,
    pub at: u64,
}

/// The verdict of one canary probe (§10.6), kept per Mac (it belongs to no game).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeRecord {
    pub key: ProbeKey,
    pub canary: CanaryId,
    /// The test app (`d3d11tri.exe`).
    pub app: String,
    pub passed: bool,
    pub elapsed: Millis,
    /// Unix seconds of the record (the caller's clock: this crate has none).
    pub at: u64,
}

/// Every learned fact about one game (the core keeps one per game in `state.sqlite`; `game
/// reset-learned` drops it).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnedResults {
    #[serde(default)]
    pub results: Vec<LearnedResult>,
    #[serde(default)]
    pub attention: Vec<Attention>,
}

impl LearnedResults {
    pub fn is_empty(&self) -> bool {
        self.results.is_empty() && self.attention.is_empty()
    }

    /// The winner of `ctx`: its most recent win (more wins break a tie, then the key order, so
    /// the answer is deterministic). A renderer whose latest verdict is a failure (the user
    /// forced it and it failed) is not a winner, nor is a win under another import of an
    /// imported renderer.
    pub fn winner(&self, ctx: &LearnContext) -> Option<LearnedWinner> {
        self.results
            .iter()
            .filter(|r| ctx.holds(&r.key) && r.last == Verdict::Win && r.wins > 0)
            .max_by(|a, b| {
                (a.updated_at, a.wins)
                    .cmp(&(b.updated_at, b.wins))
                    .then_with(|| b.key.cmp(&a.key))
            })
            .map(|r| LearnedWinner {
                key: r.key.clone(),
                wins: r.wins,
            })
    }

    /// The renderers whose latest recorded verdict in `ctx` is a win (`PlanInputs.learned_ran`,
    /// M4 contracts A6): probation is "the chosen renderer is not in here". The test is
    /// [`winner`](Self::winner)'s own, so "trusted" and "can be the winner" are the same set: a
    /// recorded failure never ends probation, and a failure after a win starts it again. Sorted,
    /// unique.
    pub fn ran(&self, ctx: &LearnContext) -> Vec<RendererId> {
        let mut out: Vec<RendererId> = self
            .results
            .iter()
            .filter(|r| ctx.holds(&r.key) && r.last == Verdict::Win && r.wins > 0)
            .map(|r| r.key.renderer.clone())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Whether `ctx`'s winner was learned with `ROSETTA_ADVERTISE_AVX=1`.
    pub fn advertise_avx(&self, ctx: &LearnContext) -> bool {
        let Some(w) = self.winner(ctx) else {
            return false;
        };
        self.results.iter().any(|r| r.key == w.key && r.avx)
    }

    /// The result of `key`, if any.
    pub fn result(&self, key: &LearnKey) -> Option<&LearnedResult> {
        self.results.iter().find(|r| &r.key == key)
    }

    /// Records one attempt's verdict. A win clears the build's "Needs attention".
    pub fn record(
        &mut self,
        key: LearnKey,
        verdict: Verdict,
        outcome: &Outcome,
        avx: bool,
        now: u64,
    ) {
        if verdict == Verdict::Win {
            let ctx = LearnContext::of(&key);
            self.attention.retain(|a| !a.context.same_build(&ctx));
        }
        match self.results.iter_mut().find(|r| r.key == key) {
            Some(r) => {
                match verdict {
                    Verdict::Win => {
                        r.wins = r.wins.saturating_add(1);
                        r.avx = avx;
                    }
                    Verdict::Fail => r.failures = r.failures.saturating_add(1),
                }
                r.last = verdict;
                r.last_outcome = outcome.clone();
                r.updated_at = now;
            }
            None => self.results.push(LearnedResult {
                key,
                wins: u32::from(verdict == Verdict::Win),
                failures: u32::from(verdict == Verdict::Fail),
                last: verdict,
                last_outcome: outcome.clone(),
                avx: avx && verdict == Verdict::Win,
                updated_at: now,
            }),
        }
        self.results.sort_by(|a, b| a.key.cmp(&b.key));
    }

    /// Records that every step failed for `ctx` (replacing an older record of its build).
    pub fn needs_attention(
        &mut self,
        ctx: LearnContext,
        api: Option<GfxApi>,
        attempts: Vec<Attempt>,
        now: u64,
    ) {
        self.attention.retain(|a| !a.context.same_build(&ctx));
        self.attention.push(Attention {
            context: ctx,
            api,
            attempts,
            at: now,
        });
        self.attention.sort_by(|a, b| a.context.cmp(&b.context));
    }

    /// The "Needs attention" record of `ctx`'s build, if its chain was exhausted.
    pub fn attention_for(&self, ctx: &LearnContext) -> Option<&Attention> {
        self.attention.iter().find(|a| a.context.same_build(ctx))
    }
}

/// The learned key of a finished attempt of `plan` (the chosen step), with its context.
pub fn attempt_key(plan: &LaunchPlan, ctx: &LearnContext) -> Option<LearnKey> {
    let choice = plan.chosen_choice()?;
    Some(ctx.key(choice.renderer.clone(), choice.vulkan_driver.clone()))
}

/// Keeps `record` in `probes`, replacing an older verdict with the same key (sorted by key).
pub fn record_probe(probes: &mut Vec<ProbeRecord>, record: ProbeRecord) {
    probes.retain(|p| p.key != record.key);
    probes.push(record);
    probes.sort_by(|a, b| a.key.cmp(&b.key));
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{Bitness, GfxApi, RendererId};

    /// The persisted shapes round-trip and keep their spellings (M4 contracts C2).
    #[test]
    fn learned_types_round_trip() {
        let ctx = LearnContext {
            game: GameId::steam(588_430),
            fingerprint: BuildFingerprint {
                steam_buildid: Some(42),
                exe_sha256: None,
                pe_stamp: None,
            },
            runtime: Digest([7; 32]),
            recipe_rev: Some("588430@3".into()),
            renderer_digests: BTreeMap::new(),
        };
        let text = serde_json::to_string(&ctx).unwrap();
        assert!(!text.contains("renderer_digests"), "{text}");
        let back: LearnContext = serde_json::from_str(&text).unwrap();
        assert_eq!(back, ctx);
        assert_eq!(serde_json::to_string(&Verdict::Win).unwrap(), "\"win\"");
        let probe = ProbeRecord {
            key: ProbeKey {
                renderer: RendererId::new("dxmt-0.80").unwrap(),
                vulkan_driver: None,
                api: GfxApi::D3d11,
                bitness: Bitness::X64,
                artifacts: Digest([1; 32]),
                macos_build: "25A354".into(),
            },
            canary: CanaryId::new("probe-d3d11tri-dxmt-0.80").unwrap(),
            app: "d3d11tri.exe".into(),
            passed: true,
            elapsed: Millis(3_100),
            at: 1_793_000_000,
        };
        let back: ProbeRecord =
            serde_json::from_str(&serde_json::to_string(&probe).unwrap()).unwrap();
        assert_eq!(back, probe);
    }

    /// §10.5 success, as M4 contracts H4 folds it: a window plus 120 s alive (from the window
    /// when the record has `first_window_ms`), or a user stop or the game's own exit 0 after 30 s.
    #[test]
    fn success_is_a_window_plus_120_s_or_a_stop_after_30_s() {
        let r = SuccessRule::default();
        let s = Millis::from_secs;
        let clean = Outcome::CleanExit { code: 0 };
        let stop = Outcome::StoppedByUser;
        let crash = Outcome::CleanExit { code: 3 };
        // A window at 10 s and 125 s alive in all: 115 s after the window, not yet.
        assert!(!r.ended(&crash, s(125), Some(s(115)), true));
        assert!(r.ended(&crash, s(131), Some(s(121)), true));
        // No first-window time: the whole elapsed counts once a window appeared.
        assert!(r.ended(&crash, s(120), None, true));
        assert!(!r.ended(&crash, s(119), None, true));
        assert!(!r.ended(&crash, s(600), None, false));
        // A user stop or the game's own exit 0, after 30 s, window or not.
        assert!(r.ended(&stop, s(30), None, false));
        assert!(!r.ended(&stop, s(29), None, true));
        assert!(r.ended(&clean, s(31), None, false));
        assert!(!r.ended(&clean, s(5), None, true));
    }

    /// `elapsed_ms`, `spawn_ms` and `first_window_ms` share one origin (Play), so the time after
    /// the window is `elapsed_ms - first_window_ms`: a crash 118 s after the window is not a win,
    /// however long the spawn took (the margin here is smaller than `spawn_ms`).
    #[test]
    fn the_time_after_the_window_does_not_count_the_spawn_twice() {
        use wtm_model::{
            FocusState, GameModeState, OutcomeMetrics, OutcomeRecord, PrefixId, SessionId,
        };
        let s = Millis::from_secs;
        let crash = Outcome::Crash {
            code: 5,
            signature: None,
        };
        let record = |elapsed: u64| OutcomeRecord {
            schema: OutcomeRecord::SCHEMA,
            session: SessionId::new("01JC0000000000000000000041").unwrap(),
            game: None,
            prefix: PrefixId::scratch("exe", "67e29fb3").unwrap(),
            renderer: None,
            plan_inputs_hash: Digest([0; 32]),
            outcome: crash.clone(),
            focus: FocusState::Cli,
            game_mode: GameModeState::NotEligible,
            elapsed_ms: s(elapsed),
            spawn_ms: s(3),
            attempt: None,
            metrics: OutcomeMetrics {
                first_window_ms: Some(s(10)),
                ..OutcomeMetrics::default()
            },
            leaks: 0,
        };
        let r = SuccessRule::default();
        let early = record(128);
        assert_eq!(after_window(&early), Some(s(118)));
        assert!(!r.ended(&crash, early.elapsed_ms, after_window(&early), true));
        let late = record(130);
        assert_eq!(after_window(&late), Some(s(120)));
        assert!(r.ended(&crash, late.elapsed_ms, after_window(&late), true));
        let unmeasured = OutcomeRecord {
            metrics: OutcomeMetrics::default(),
            ..record(130)
        };
        assert_eq!(after_window(&unmeasured), None);
    }
}
