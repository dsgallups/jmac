//! Learned results (ARCHITECTURE §10.5, §10.6): the self-healing loop's memory and its core side.
//!
//! Owner: WP-4.1 (Team Graphics). Declared empty by WP-0.3; Core pre-declared the M4 seams in
//! Wave 0 (contracts C2, C4) and WP-4.1 fills them.
//!
//! - **Model.** `wtm_plan::learn`: per game the learned results by `LearnKey` (wins, failures,
//!   the latest outcome, AVX) and "Needs attention" per build; per Mac the canary probe verdicts
//!   (§10.6), which belong to no game. The rules (what a win is, which result is the winner,
//!   which probe still holds) are the pure planner's; this file keeps the facts and applies them.
//! - **Store.** `state.sqlite`'s `0060_learned.sql` tables through `wtm_store::learned`
//!   (`learned_results`, `learned_attention`, `learned_probes`, `learned_routes`).
//!   - *Reads* ([`read_state`]: `plan`, `game explain`, `game list`) open an existing database
//!     without creating it or applying a migration (`StateDb::open_read`), so they write nothing:
//!     a root without `state.sqlite`, or one no M4 build has migrated yet, has learned nothing. A
//!     database this build cannot read (a newer schema, busy past the timeout, damage) plans as
//!     if nothing were learned, with a warning, and an unreadable row is left out with a warning
//!     while the rows beside it count: learned results may be lost without harm (§5 rule 1), so
//!     either costs at most one probation run.
//!   - *Writes* ([`update`]) open it with its migrations and change one game's rows in one
//!     `BEGIN IMMEDIATE` transaction: read, change, write back only the rows that changed. A
//!     read error there is returned, never written over, and a concurrent write (the app and the
//!     CLI share the file) is never lost.
//! - **Learned routes** (WP-3.9): a game that needed the Windows Steam client after a
//!   `SteamNotReady` outcome. `learned_routes` replaces the interim `library/.index/<id>.route`
//!   files: a route still in such a file (an M3 root) is read until `doctor --reindex` imports it
//!   ([`reindex_routes`]), and a new route or the game's removal deletes it. `game reset-learned`
//!   keeps the route ([`forget_renderers`]): it forgets renderers and "Needs attention" only
//!   (`interfaces/cli.md` E1), so a rerouted DRM title does not fail `SteamNotReady` and migrate
//!   its saves again.
//! - **Planning** ([`overlay`] before the config is resolved, [`apply`] once the prefix is
//!   known; the library service calls both for every plan of a library game): a winner learned
//!   with `ROSETTA_ADVERTISE_AVX=1` and a learned route are the `Learned` layer's overlay
//!   (`compat::launch_config`'s `learned`, M4 contracts C1); the build's winner becomes
//!   `PlanInputs.learned` (the planner moves it to the head of the chain, `Layer::Learned`), the
//!   renderers whose latest verdict is a win `PlanInputs.learned_ran` (probation, A6: a recorded
//!   failure never ends it, so the Play after a fallback that did not win falls back again), and
//!   failed probes that still hold reject their renderers (`validation_failed`). `--exe` runs
//!   (the scratch prefix: test apps, canaries) neither read nor write learned results.
//! - **After an attempt** ([`after_attempt`], for the sessions composer's loop, WP-4.2):
//!   `wtm_plan::step` decides; the verdict is recorded against the attempt's `LearnKey` (a win
//!   [`record_running_win`] already recorded while the session ran is not counted again); a switch
//!   emits `SessionEvent::FallbackAdvanced` (the toast "DXMT failed to start; switched to DXVK");
//!   an exhausted chain records "Needs attention" and raises `NoticeCode::NeedsAttention`; the
//!   library then lists the game as `needs_attention` until a win or a reset. A DRM signature
//!   (`RerouteToSteam`) or a launcher outcome records nothing and never advances the chain.
//! - **Probes** ([`record_probe`], [`probe_game`]): `canary --game` runs the §10.6 probe in a
//!   throwaway clone of the game's prefix (`prefix::throwaway_clone`, WP-4.7; a game that has
//!   never run gets its prefix first, [`ensure_probe_source`], as does the loop's probe) and
//!   keeps its verdict, replacing an older one of the same key: it plans without this Mac's
//!   verdicts (`wtm_plan::probe::forget_probes`), so a renderer whose probe once failed (a flaky
//!   run, a stalled window server) can be validated again.

use super::Services;
use crate::api::{PlanTarget, ProbeVerdict, ProbeView};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use wtm_model::{
    CoreError, CoreEvent, FallbackCursor, GameId, GfxApi, JobCx, LaunchPlan, LibraryEvent, Notice,
    NoticeCode, NoticeLevel, OutcomeRecord, PlanInputs, RendererId, SessionEvent,
};
use wtm_plan::learn::{Attention, LearnedResult, attempt_key};
use wtm_plan::probe::ProbeKey;
use wtm_plan::{
    LearnContext, LearnedResults, LoopStep, OutcomeFacts, ProbeRecord, Seen, SuccessRule, Verdict,
};
use wtm_store::StateDb;
use wtm_store::learned::{AttentionRow, LearnedRow, ProbeRow, ProbeRowKey, RouteRow};

// --- the store ----------------------------------------------------------------------------------

fn db_path(data: &Path) -> PathBuf {
    wtm_store::Paths::custom(data).state_db()
}

/// Runs `f` on the root's `state.sqlite`, opened for reading only (see the module docs);
/// `T::default()` when there is none. A database this build cannot open or read plans as if
/// nothing were learned (or the setting were off), with a warning naming `what`, instead of
/// failing every plan. Also the experimental-renderers toggle's reader (`library.rs`).
pub(crate) fn read_state<T: Default>(
    data: &Path,
    what: &str,
    f: impl FnOnce(&StateDb) -> wtm_store::Result<T>,
) -> T {
    match StateDb::open_read(&db_path(data)) {
        Ok(None) => T::default(),
        Ok(Some(db)) => f(&db).unwrap_or_else(|e| {
            tracing::warn!(error = %e, what, "state.sqlite unreadable; planning without it");
            T::default()
        }),
        Err(e) => {
            tracing::warn!(error = %e, what, "state.sqlite unreadable; planning without it");
            T::default()
        }
    }
}

/// [`read_state`] of the learned tables: nothing learned before `0060_learned.sql` is applied.
fn read<T: Default>(
    data: &Path,
    f: impl FnOnce(&StateDb) -> wtm_store::Result<T>,
) -> Result<T, CoreError> {
    Ok(read_state(data, "learned results", |db| {
        if db.learned_tables()? {
            f(db)
        } else {
            Ok(T::default())
        }
    }))
}

/// Runs `f` on `state.sqlite`, creating it (and applying the migrations) when needed.
fn write<T>(data: &Path, f: impl FnOnce(&StateDb) -> wtm_store::Result<T>) -> Result<T, CoreError> {
    let db = StateDb::open(&db_path(data))?;
    Ok(f(&db)?)
}

/// Unix seconds now (the learned records' clock).
pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn secs(at: u64) -> i64 {
    i64::try_from(at).unwrap_or(i64::MAX)
}

fn unsecs(at: i64) -> u64 {
    u64::try_from(at).unwrap_or(0)
}

fn result_of(r: LearnedRow) -> LearnedResult {
    LearnedResult {
        key: wtm_model::LearnKey {
            game: r.game,
            fingerprint: r.fingerprint,
            runtime: r.runtime_sha256,
            renderer: r.renderer,
            vulkan_driver: r.vulkan_driver,
            recipe_rev: r.recipe_rev,
            renderer_digest: r.renderer_digest,
        },
        wins: r.wins,
        failures: r.failures,
        last: if r.last_won {
            Verdict::Win
        } else {
            Verdict::Fail
        },
        last_outcome: r.last_outcome,
        avx: r.avx,
        updated_at: unsecs(r.updated_at),
    }
}

fn row_of(r: &LearnedResult) -> LearnedRow {
    LearnedRow {
        game: r.key.game.clone(),
        fingerprint: r.key.fingerprint.clone(),
        runtime_sha256: r.key.runtime,
        recipe_rev: r.key.recipe_rev.clone(),
        renderer: r.key.renderer.clone(),
        vulkan_driver: r.key.vulkan_driver.clone(),
        renderer_digest: r.key.renderer_digest,
        wins: r.wins,
        failures: r.failures,
        last_won: r.last == Verdict::Win,
        last_outcome: r.last_outcome.clone(),
        avx: r.avx,
        updated_at: secs(r.updated_at),
    }
}

fn attention_of(r: AttentionRow) -> Attention {
    Attention {
        context: LearnContext {
            game: r.game,
            fingerprint: r.fingerprint,
            runtime: r.runtime_sha256,
            recipe_rev: r.recipe_rev,
            renderer_digests: BTreeMap::new(),
        },
        api: r.api,
        attempts: r.attempts,
        at: unsecs(r.at),
    }
}

fn attention_row(a: &Attention) -> AttentionRow {
    AttentionRow {
        game: a.context.game.clone(),
        fingerprint: a.context.fingerprint.clone(),
        runtime_sha256: a.context.runtime,
        recipe_rev: a.context.recipe_rev.clone(),
        api: a.api,
        attempts: a.attempts.clone(),
        at: secs(a.at),
    }
}

fn probe_row_key(k: &ProbeKey) -> ProbeRowKey {
    ProbeRowKey {
        renderer: k.renderer.clone(),
        vulkan_driver: k.vulkan_driver.clone(),
        api: k.api,
        bitness: k.bitness,
        artifacts_sha256: k.artifacts,
        macos_build: k.macos_build.clone(),
    }
}

fn probe_of(r: ProbeRow) -> ProbeRecord {
    ProbeRecord {
        key: ProbeKey {
            renderer: r.key.renderer,
            vulkan_driver: r.key.vulkan_driver,
            api: r.key.api,
            bitness: r.key.bitness,
            artifacts: r.key.artifacts_sha256,
            macos_build: r.key.macos_build,
        },
        canary: r.canary,
        app: r.app,
        passed: r.passed,
        elapsed: r.elapsed,
        at: unsecs(r.at),
    }
}

/// The learned rows of `id` in `db`; an unreadable row is left out with a warning.
fn results_of(db: &StateDb, id: &GameId) -> wtm_store::Result<LearnedResults> {
    let results = db.learned_get(id)?;
    let attention = db.attention_get(id)?;
    for why in results.unreadable.iter().chain(&attention.unreadable) {
        tracing::warn!(game = %id, why = %why, "a learned row is unreadable; left out");
    }
    Ok(LearnedResults {
        results: results.rows.into_iter().map(result_of).collect(),
        attention: attention.rows.into_iter().map(attention_of).collect(),
    })
}

/// What was learned about `id` (nothing on a root without `state.sqlite`).
pub(crate) fn load(data: &Path, id: &GameId) -> Result<LearnedResults, CoreError> {
    read(data, |db| results_of(db, id))
}

/// Writes the rows that differ between `before` (as read) and `after`: changed or new rows are
/// put, dropped ones deleted; the rest (and any row that could not be read) is left alone.
fn write_diff(
    db: &StateDb,
    before: &LearnedResults,
    after: &LearnedResults,
) -> wtm_store::Result<()> {
    for b in &before.results {
        if !after.results.iter().any(|a| a.key == b.key) {
            db.learned_delete(&row_of(b))?;
        }
    }
    for a in &after.results {
        if !before.results.contains(a) {
            db.learned_put(&row_of(a))?;
        }
    }
    for b in &before.attention {
        if !after.attention.contains(b) {
            db.attention_delete(&attention_row(b))?;
        }
    }
    for a in &after.attention {
        if !before.attention.contains(a) {
            db.attention_put(&attention_row(a))?;
        }
    }
    Ok(())
}

/// Changes what was learned about `id` in one transaction (see the module docs): `f` gets the
/// rows as stored and changes them; only the rows it changed are written back. Creates
/// `state.sqlite` when needed. A read error is returned and nothing is written.
pub(crate) fn update<T>(
    data: &Path,
    id: &GameId,
    f: impl FnOnce(&mut LearnedResults) -> T,
) -> Result<T, CoreError> {
    write(data, |db| {
        db.learned_transaction(|db| {
            let before = results_of(db, id)?;
            let mut after = before.clone();
            let out = f(&mut after);
            write_diff(db, &before, &after)?;
            Ok(out)
        })
    })
}

/// `game reset-learned`: drops the learned renderers of every build of `id` and its "Needs
/// attention" records, and keeps its learned route (see the module docs); `false` if there was
/// nothing. A write: an unreadable database is an error here, not "nothing learned".
pub(crate) fn forget_renderers(data: &Path, id: &GameId) -> Result<bool, CoreError> {
    if !db_path(data).is_file() {
        return Ok(false);
    }
    let rows = write(data, |db| {
        db.learned_transaction(|db| Ok(db.learned_forget(id)? + db.attention_forget(id)?))
    })?;
    Ok(rows > 0)
}

/// `game remove`: drops everything learned about `id` (results, attention and its route, the
/// legacy route file included); `false` if there was nothing.
pub(crate) fn forget(data: &Path, id: &GameId) -> Result<bool, CoreError> {
    let rows = if db_path(data).is_file() {
        write(data, |db| {
            db.learned_transaction(|db| {
                Ok(db.learned_forget(id)? + db.attention_forget(id)? + db.route_forget(id)?)
            })
        })?
    } else {
        0
    };
    let legacy = super::library::legacy_route_remove(data, id)?;
    Ok(rows > 0 || legacy)
}

/// This Mac's probe verdicts (§10.6); an unreadable row is left out with a warning.
pub(crate) fn load_probes(data: &Path) -> Result<Vec<ProbeRecord>, CoreError> {
    read(data, |db| {
        let probes = db.probes_all()?;
        for why in &probes.unreadable {
            tracing::warn!(why = %why, "a probe verdict is unreadable; left out");
        }
        Ok(probes.rows.into_iter().map(probe_of).collect())
    })
}

/// Keeps one probe verdict of this Mac (replacing an older one with the same key).
pub(crate) fn record_probe(data: &Path, record: ProbeRecord) -> Result<(), CoreError> {
    write(data, |db| {
        db.probe_put(&ProbeRow {
            key: probe_row_key(&record.key),
            canary: record.canary,
            app: record.app,
            passed: record.passed,
            elapsed: record.elapsed,
            at: secs(record.at),
        })
    })
}

/// The learned route of `id`: `needs_steam_client` after a reroute to the Steam prefix (WP-3.9),
/// from `learned_routes`, else from an M3 root's `.route` file.
pub(crate) fn route(data: &Path, id: &GameId) -> Result<Option<bool>, CoreError> {
    if let Some(r) = read(data, |db| db.route_get(id))? {
        return Ok(Some(r.needs_steam_client));
    }
    super::library::legacy_route(data, id)
}

/// Records the learned route of `id` (and drops an M3 `.route` file for it).
pub(crate) fn put_route(
    data: &Path,
    id: &GameId,
    needs_steam_client: bool,
) -> Result<(), CoreError> {
    write(data, |db| {
        db.route_put(&RouteRow {
            game: id.clone(),
            needs_steam_client,
            at: secs(now()),
        })
    })?;
    super::library::legacy_route_remove(data, id)?;
    Ok(())
}

/// `doctor --reindex` (M4 contracts C4): imports the `.route` files of an M3 root into
/// `learned_routes` and removes them; the number imported. (The parked interim `.learned` files
/// never shipped, so there are none to import.)
pub(crate) fn reindex_routes(data: &Path) -> Result<u32, CoreError> {
    let mut n = 0;
    for (id, needs) in super::library::legacy_routes(data)? {
        put_route(data, &id, needs)?;
        n += 1;
    }
    Ok(n)
}

// --- planning -----------------------------------------------------------------------------------

/// The `Learned` layer's overlay for a library game's config (M4 contracts C1): AVX advertised
/// from the start when the winner of this build was learned with `ROSETTA_ADVERTISE_AVX=1`
/// (`runtime.advertise_avx`), and `needs_steam_client` after a reroute
/// (`runtime.needs_steam_client`). `None` when nothing applies. The config is resolved before the
/// route, so the runtime and recipe revision of the context are not known yet: AVX holds when a
/// winner of this build fingerprint on any runtime was learned with it.
pub(crate) fn overlay(
    data: &Path,
    game: &wtm_model::GameView,
) -> Result<Option<wtm_compat::Overlay>, CoreError> {
    let mut o = wtm_compat::Overlay::default();
    if let Some(needs) = route(data, &game.id)? {
        o.needs_steam_client = Some(needs);
    }
    let learned = load(data, &game.id)?;
    let fingerprint = game.install.as_ref().map(|i| &i.fingerprint);
    let avx = learned
        .results
        .iter()
        .filter(|r| Some(&r.key.fingerprint) == fingerprint)
        .any(|r| {
            let mut c = LearnContext::of(&r.key);
            if let Some(d) = r.key.renderer_digest {
                c.renderer_digests.insert(r.key.renderer.clone(), d);
            }
            learned.advertise_avx(&c)
        });
    if avx {
        o.advertise_avx = Some(true);
    }
    Ok((!o.is_empty()).then_some(o))
}

/// Applies what was learned to the inputs of a library game's launch (see the module docs).
/// Returns the launch's learned context (`None` for a launch without one: no game install or no
/// prefix yet).
pub(crate) fn apply(
    data: &Path,
    inputs: &mut PlanInputs,
) -> Result<Option<LearnContext>, CoreError> {
    let probes = load_probes(data)?;
    wtm_plan::probe::apply_probes(inputs, &probes);
    let Some(ctx) = wtm_plan::learn_context(inputs) else {
        return Ok(None);
    };
    let learned = load(data, &ctx.game)?;
    inputs.learned = learned.winner(&ctx);
    inputs.learned_ran = learned.ran(&ctx);
    Ok(Some(ctx))
}

/// What stands recorded for a launch's context beside its winner ([`standing`]).
#[derive(Debug, Clone, Default)]
pub(crate) struct Standing {
    /// The "Needs attention" record of `ctx`'s build, if its chain was exhausted (and nothing won
    /// since).
    pub(crate) attention: Option<Attention>,
    /// The store holds a result of the launch's context (`LearnContext::holds`), win or fail.
    /// `PlanInputs.learned_ran` lists only the renderers whose latest verdict is a win, so after
    /// a fallback that did not win it is empty; `learned.state` prints once anything is
    /// recorded (`interfaces/cli.md`), and this is what says so then.
    pub(crate) recorded: bool,
}

/// [`Standing`] of `ctx`, in one read of the store.
pub(crate) fn standing(data: &Path, ctx: &LearnContext) -> Result<Standing, CoreError> {
    let learned = load(data, &ctx.game)?;
    Ok(Standing {
        attention: learned.attention_for(ctx).cloned(),
        recorded: learned.results.iter().any(|r| ctx.holds(&r.key)),
    })
}

// --- the loop -----------------------------------------------------------------------------------

/// One finished attempt of the self-healing loop.
#[derive(Debug, Clone)]
#[allow(dead_code)] // the sessions composer (WP-4.2) builds it
pub(crate) struct Finished<'a> {
    pub(crate) plan: &'a LaunchPlan,
    /// The cursor `plan` was made with.
    pub(crate) cursor: &'a FallbackCursor,
    pub(crate) record: &'a OutcomeRecord,
    /// A window appeared (the supervisor's journal: `first_window_at_us`).
    pub(crate) windowed: bool,
    /// The launch's learned context (`library::launch_attempt`); `None`: nothing is recorded.
    pub(crate) learn: Option<&'a LearnContext>,
    /// The API the plan rendered (for "Needs attention").
    pub(crate) api: Option<GfxApi>,
    /// [`record_running_win`] already recorded this session's win while it ran: its end does not
    /// count the win again (nor rewrite the result's latest outcome).
    pub(crate) win_recorded: bool,
}

/// The core side of one turn of the loop (see the module docs): what happens next, with the
/// verdict recorded and the events emitted. The caller relaunches on `Next`/`RetryWithAvx` with
/// `step.cursor`, reroutes on `RerouteToSteam` (`library::reroute_to_steam`) and stops otherwise.
#[allow(dead_code)] // the sessions composer (WP-4.2) runs the loop
pub(crate) fn after_attempt(s: &Services, f: &Finished<'_>) -> Result<LoopStep, CoreError> {
    let sigs = &wtm_catalog::compiled()?.catalog().signatures;
    let step = wtm_plan::step(
        f.plan,
        f.cursor,
        &OutcomeFacts {
            outcome: &f.record.outcome,
            elapsed: f.record.elapsed_ms,
            signatures: sigs,
        },
        &Seen {
            windowed: f.windowed,
            after_window: wtm_plan::after_window(f.record),
        },
        &SuccessRule::default(),
    );
    let exhausted = step.advance == wtm_model::Advance::Exhausted;
    if let Some(ctx) = f.learn {
        let verdict = step
            .verdict
            .filter(|v| !(f.win_recorded && *v == Verdict::Win))
            .zip(attempt_key(f.plan, ctx));
        if verdict.is_some() || exhausted {
            let avx = f.plan.env.get("ROSETTA_ADVERTISE_AVX").is_some();
            update(&s.root.data, &ctx.game, |learned| {
                if let Some((v, key)) = verdict {
                    learned.record(key, v, &f.record.outcome, avx, now());
                }
                if exhausted {
                    learned.needs_attention(
                        ctx.clone(),
                        f.api,
                        step.cursor.attempts.clone(),
                        now(),
                    );
                }
            })?;
            s.bus.emit(CoreEvent::Library(LibraryEvent::Changed {
                ids: vec![ctx.game.clone()],
            }));
        }
    }
    if let Some(t) = &step.toast
        && t.from != t.to
    {
        s.bus
            .emit(CoreEvent::Session(SessionEvent::FallbackAdvanced {
                session: f.record.session.clone(),
                from: t.from.clone(),
                to: t.to.clone(),
                reason: t.message.clone(),
                // The attempt that starts with `to`: the attempts made so far (A2).
                attempt: u8::try_from(step.cursor.attempts.len()).ok(),
            }));
    }
    if exhausted {
        let title = f
            .plan
            .game
            .as_ref()
            .map_or_else(|| "this program".to_owned(), ToString::to_string);
        s.bus.emit(CoreEvent::Notice(Notice {
            level: NoticeLevel::Warning,
            code: NoticeCode::NeedsAttention,
            message: format!(
                "No renderer worked for {title} after {} attempts: it needs attention",
                step.cursor.attempts.len()
            ),
        }));
    }
    Ok(step)
}

/// A win while the session still runs (a window plus 120 s alive, §10.5): the composer records it
/// at that moment, so a crash afterwards does not undo it, and passes `win_recorded` in the
/// session's [`Finished`] so its end does not count it twice. `false` for a plan without a
/// renderer.
#[allow(dead_code)] // the sessions composer (WP-4.2) calls it at the 120 s mark
pub(crate) fn record_running_win(
    s: &Services,
    plan: &LaunchPlan,
    learn: &LearnContext,
) -> Result<bool, CoreError> {
    let Some(key) = attempt_key(plan, learn) else {
        return Ok(false);
    };
    let avx = plan.env.get("ROSETTA_ADVERTISE_AVX").is_some();
    // A running session has no outcome yet; the win is recorded as a user stop now would be.
    update(&s.root.data, &learn.game, |learned| {
        learned.record(
            key,
            Verdict::Win,
            &wtm_model::Outcome::StoppedByUser,
            avx,
            now(),
        );
    })?;
    s.bus.emit(CoreEvent::Library(LibraryEvent::Changed {
        ids: vec![learn.game.clone()],
    }));
    Ok(true)
}

// --- the probe ----------------------------------------------------------------------------------

/// The §10.6 probe of `game` on `renderer` (`None`: the renderer its plan starts with when this
/// Mac's verdicts are left out), in a throwaway clone of its prefix (made first for a game that
/// has never run, [`ensure_probe_source`]); for `canary --game`
/// (contracts C4, D10). It runs whether or not a verdict exists, so a failed renderer can be
/// validated again. The verdict is kept ([`record_probe`], replacing the old one of its key), so
/// the next plan of any game rejects a failed renderer (`validation_failed`) while its key holds.
/// The clone is discarded afterwards, pass or fail.
pub(crate) async fn probe_game(
    s: &Services,
    game: &GameId,
    renderer: Option<RendererId>,
    cx: &JobCx,
) -> Result<ProbeView, CoreError> {
    let target = PlanTarget::Game(game.clone());
    let case = super::library::probe_case_for(s, target.clone(), renderer).await?;
    if cx.cancel.is_cancelled() {
        return Err(CoreError::cancelled());
    }
    let prefix = super::library::launch_prefix(s, target.clone()).await?;
    ensure_probe_source(s, &target, &prefix).await?;
    let clone = super::prefix::throwaway_clone(s, &prefix).await?;
    let apps = wtm_diag::canary::testapps_dir();
    let run = async {
        let apps_u = wtm_model::UnixPath::new(&apps)
            .map_err(|e| CoreError::internal(format!("{}: {e}", apps.display())))?;
        let plan =
            super::library::probe_plan(s, target.clone(), case.clone(), clone.clone(), apps_u)
                .await?;
        // As every launch prefix (the sessions composer's step 4): the probe plan's ops applied
        // and the clone attached to the host, then the supervisor gets the plan with none left
        // (`prefix::ensure_for_launch`; a scratch clone takes no last-good snapshot and is never
        // a second game prefix).
        super::prefix::ensure_for_launch(s, &plan, None).await?;
        let plan = wtm_model::LaunchPlan {
            prefix_ops: Vec::new(),
            ..plan
        };
        let exe = apps.join(&case.app);
        let started = std::time::Instant::now();
        let id = super::sessions::start_spawn(
            s,
            &super::sessions::LaunchRequest {
                target: PlanTarget::Exe(exe.to_string_lossy().into_owned()),
                prefix: Some(clone.meta.id.clone()),
                renderer: Some(case.key.renderer.clone()),
                diagnostics: false,
                args: case.args.clone(),
                timeout_s: Some(PROBE_TIMEOUT_S),
            },
            &plan,
        )
        .await?;
        let report = super::sessions::session_wait(s, id).await?;
        let elapsed =
            wtm_model::Millis(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
        Ok::<_, CoreError>(wtm_plan::probe::probe_record(
            &case,
            &report.outcome,
            &report.program_output,
            elapsed,
            now(),
        ))
    }
    .await;
    // The clone goes whatever happened; a failure to discard it is the prefix service's to report.
    let discarded = super::prefix::discard_clone(s, &clone).await;
    let record = run?;
    discarded?;
    let view = ProbeView {
        renderer: record.key.renderer.clone(),
        verdict: if record.passed {
            ProbeVerdict::Pass
        } else {
            ProbeVerdict::Fail
        },
    };
    let data = s.root.data.clone();
    tokio::task::spawn_blocking(move || record_probe(&data, record))
        .await
        .map_err(|e| CoreError::internal(format!("probe record task: {e}")))??;
    Ok(view)
}

/// A probe is a 60-frame test app (3–5 s, §10.6); `run --timeout` stops one that hangs.
const PROBE_TIMEOUT_S: u32 = 30;

/// The prefix `of` that a probe of `target` clones (§10.6: `library::launch_prefix` here, the
/// attempt's plan in the sessions composer's `run_probe`) is made first when the game has never
/// run: as its first launch makes it (the composer's step 4, `prefix::ensure_for_launch` with the
/// game's plan and `d:` on its install root, `library::launch_drive_root`), which starts no
/// server, as `prefix::throwaway_clone` needs. Without it `canary --game` failed `not_found` on
/// such a game, and a game's first Play never ran the probe it owed. Only a game's own prefix is
/// made here: the Steam prefix is the client host's (§7.4 step 4), so a missing one is left to
/// `throwaway_clone`'s `not_found`, as is a prefix the game no longer plans into.
///
/// The loop's probe still runs only on a cold prefix: a prefix whose server is up is refused
/// `busy` by `throwaway_clone`, and the launch goes on without the probe. The UI's speculative
/// warm (`sessions::warm`, `speculative_warm`, on by default) makes the prefix but leaves its
/// server down while the plan owes a probe (open item `warm-skips-probe`, option (c)); only once
/// the verdict is recorded does it leave a server lingering 30 s (`Linger::WARM`), and a Play
/// whose plan has come to owe a probe since (the chain reordered, `run --renderer`) ends that
/// idle warm server first (`sessions::end_warm_server`). So in a game's own prefix a Play from
/// the UI inside the warm's window, a CLI `run` with no warm, and a fallback attempt (the
/// previous attempt's drain ended its server) probe. A Steam-prefix title probes only while no
/// Steam client runs (the client's server serves that prefix, and a probe never ends it); with the
/// warm on, the page view has started the client, so its first Play from the UI does not probe.
pub(crate) async fn ensure_probe_source(
    s: &Services,
    target: &PlanTarget,
    of: &wtm_model::PrefixId,
) -> Result<(), CoreError> {
    if of.kind() != wtm_model::PrefixIdKind::Game {
        return Ok(());
    }
    let dir = wtm_prefix::layout::prefix_dir(&s.root.data, of);
    let exists = tokio::task::spawn_blocking(move || wtm_prefix::layout::read_meta(&dir))
        .await
        .map_err(|e| CoreError::internal(format!("prefix read task: {e}")))??
        .is_some();
    if exists {
        return Ok(());
    }
    let plan = super::library::launch_plan(
        s,
        target.clone(),
        None,
        Vec::new(),
        None,
        wtm_model::LaunchOptions::default(),
    )
    .await?;
    if plan.prefix != *of {
        return Ok(());
    }
    let d = super::library::launch_drive_root(s, target).await?;
    super::prefix::ensure_for_launch(s, &plan, Some(&d)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    //! The learned store and the loop's core side, alone and through the library service, over
    //! synthetic PE files in a scratch data root (the product core's own inputs otherwise).

    use super::*;
    use crate::api::{AddLocalGame, GameQuery, GameState, PlanTarget};
    use crate::events::EventBus;
    use crate::jobs::JobManager;
    use crate::services::library;
    use crate::wiring::{DataRoot, Seams};
    use std::sync::{Arc, Mutex};
    use wtm_model::{
        Advance, Digest, FocusState, GameModeState, LaunchOptions, Layer, Millis, Origin, Outcome,
        OutcomeMetrics, RejectReason, RendererId, SessionId, SignatureId,
    };

    fn services(data: &Path) -> Services {
        let bus = EventBus::new();
        Services {
            jobs: JobManager::new(bus.clone()),
            bus,
            root: DataRoot::custom(data.to_path_buf()),
            seams: Seams::new(),
        }
    }

    /// Every event the bus carries, for assertions.
    fn capture(s: &Services) -> Arc<Mutex<Vec<CoreEvent>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        s.bus.add(Arc::new(move |e: CoreEvent| {
            sink.lock().unwrap().push(e);
        }));
        seen
    }

    /// A minimal x64 PE whose `.rdata` names `dlls`.
    fn pe(dlls: &[&str]) -> Vec<u8> {
        let mut b = vec![0u8; 0x80];
        b[0..2].copy_from_slice(b"MZ");
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b.extend_from_slice(b"PE\0\0");
        b.extend_from_slice(&0x8664u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0x6000_0000u32.to_le_bytes());
        b.extend_from_slice(&[0u8; 8]);
        b.extend_from_slice(&240u16.to_le_bytes());
        b.extend_from_slice(&[0u8; 2]);
        b.extend_from_slice(&[0u8; 240]);
        for d in dlls {
            b.push(0);
            b.extend_from_slice(d.as_bytes());
        }
        b.push(0);
        b
    }

    fn exe(dir: &Path, name: &str, dlls: &[&str]) -> String {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, pe(dlls)).unwrap();
        p.to_str().unwrap().to_owned()
    }

    /// The store roots of the D3D11 x64 chain, as an install leaves them.
    fn put_d3d11_artifacts(data: &Path) {
        let loaded = wtm_catalog::compiled().unwrap();
        let c = loaded.catalog();
        for id in [
            "renderer/dxmt-0.80",
            "renderer/dxvk-macos-1.10.3-repack-builtin",
            "renderer/moltenvk-1.4.2",
        ] {
            let r = c
                .artifact_ref(&wtm_model::ArtifactId::new(id).unwrap())
                .unwrap();
            let root = data.join("artifacts").join(r.id.kind().dir()).join(format!(
                "{}-{}",
                r.id.name(),
                r.sha8()
            ));
            std::fs::create_dir_all(root).unwrap();
        }
    }

    fn rid(s: &str) -> RendererId {
        RendererId::new(s).unwrap()
    }

    fn record(plan: &LaunchPlan, outcome: Outcome, secs: u64) -> OutcomeRecord {
        OutcomeRecord {
            schema: OutcomeRecord::SCHEMA,
            session: SessionId::new("01JC0000000000000000000041").unwrap(),
            game: plan.game.clone(),
            prefix: plan.prefix.clone(),
            renderer: plan.chosen_choice().map(|c| c.renderer.clone()),
            plan_inputs_hash: plan.provenance.inputs_hash,
            outcome,
            focus: FocusState::Cli,
            game_mode: GameModeState::NotEligible,
            elapsed_ms: Millis::from_secs(secs),
            spawn_ms: Millis(300),
            attempt: None,
            metrics: OutcomeMetrics::default(),
            leaks: 0,
        }
    }

    async fn add_game(s: &Services, dir: &Path) -> GameId {
        let path = exe(dir, "game.exe", &["d3d11.dll"]);
        library::game_add_local(
            s,
            AddLocalGame {
                exe: path,
                title: Some("Learned Game".into()),
            },
        )
        .await
        .unwrap()
        .id
    }

    async fn attempt(s: &Services, id: &GameId, cursor: FallbackCursor) -> library::LaunchAttempt {
        library::launch_attempt(
            s,
            PlanTarget::Game(id.clone()),
            None,
            vec![],
            None,
            LaunchOptions::default(),
            cursor,
        )
        .await
        .unwrap()
    }

    fn finished<'a>(
        a: &'a library::LaunchAttempt,
        cursor: &'a FallbackCursor,
        r: &'a OutcomeRecord,
        windowed: bool,
    ) -> Finished<'a> {
        Finished {
            plan: &a.plan,
            cursor,
            record: r,
            windowed,
            learn: a.learn.as_ref(),
            api: a.api,
            win_recorded: false,
        }
    }

    fn ctx(game: &GameId) -> LearnContext {
        LearnContext {
            game: game.clone(),
            fingerprint: Default::default(),
            runtime: Digest([1; 32]),
            recipe_rev: None,
            renderer_digests: BTreeMap::new(),
        }
    }

    /// The store is `state.sqlite`'s 0060 tables: a read never creates it, a write does; a reset
    /// forgets the renderers and the attention and keeps the route, a removal forgets everything.
    #[test]
    fn the_store_reads_without_creating_and_forgets_everything_of_a_game() {
        let d = tempfile::tempdir().unwrap();
        let id = GameId::steam(588430);
        assert!(load(d.path(), &id).unwrap().is_empty());
        assert!(load_probes(d.path()).unwrap().is_empty());
        assert_eq!(route(d.path(), &id).unwrap(), None);
        assert_eq!(
            std::fs::read_dir(d.path()).unwrap().count(),
            0,
            "reads never create state.sqlite"
        );
        let c = ctx(&id);
        let mut r = LearnedResults::default();
        r.record(
            c.key(rid("dxmt-0.80"), None),
            Verdict::Win,
            &Outcome::StoppedByUser,
            false,
            5,
        );
        r.needs_attention(c.clone(), Some(GfxApi::D3d11), vec![], 4);
        update(d.path(), &id, |l| *l = r.clone()).unwrap();
        assert!(d.path().join("state.sqlite").is_file());
        assert_eq!(load(d.path(), &id).unwrap(), r);
        put_route(d.path(), &id, true).unwrap();
        assert_eq!(route(d.path(), &id).unwrap(), Some(true));
        assert!(load(d.path(), &GameId::steam(630)).unwrap().is_empty());
        // `game reset-learned` (cli.md E1): renderers and attention go, the route stays.
        assert!(forget_renderers(d.path(), &id).unwrap());
        assert!(!forget_renderers(d.path(), &id).unwrap());
        assert!(load(d.path(), &id).unwrap().is_empty());
        assert_eq!(route(d.path(), &id).unwrap(), Some(true));
        update(d.path(), &id, |l| *l = r.clone()).unwrap();
        // `game remove`: everything goes.
        assert!(forget(d.path(), &id).unwrap());
        assert!(!forget(d.path(), &id).unwrap());
        assert!(load(d.path(), &id).unwrap().is_empty());
        assert_eq!(route(d.path(), &id).unwrap(), None);
    }

    /// An M3 root's `.route` file is read until `doctor --reindex` imports it; a removal drops it too.
    #[test]
    fn m3_route_files_are_read_then_imported_by_reindex() {
        let d = tempfile::tempdir().unwrap();
        let a = GameId::steam(588430);
        let b = GameId::local("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap();
        for id in [&a, &b] {
            super::super::library::index_put_route_for_tests(d.path(), id, true);
        }
        assert_eq!(route(d.path(), &a).unwrap(), Some(true));
        assert_eq!(library::reindex(d.path()).unwrap(), 2);
        assert_eq!(library::reindex(d.path()).unwrap(), 0, "the files are gone");
        assert_eq!(route(d.path(), &a).unwrap(), Some(true));
        assert_eq!(route(d.path(), &b).unwrap(), Some(true));
        super::super::library::index_put_route_for_tests(d.path(), &a, true);
        assert!(forget(d.path(), &a).unwrap());
        assert_eq!(route(d.path(), &a).unwrap(), None);
    }

    #[tokio::test]
    async fn the_loop_learns_through_the_library() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        put_d3d11_artifacts(data.path());
        let s = services(data.path());
        let events = capture(&s);
        let id = add_game(&s, apps.path()).await;

        // First launch: DXMT on probation; a learned context; a probe owed for DXMT.
        let a1 = attempt(&s, &id, FallbackCursor::default()).await;
        assert_eq!(
            a1.plan.chosen_choice().unwrap().renderer.as_str(),
            "dxmt-0.80"
        );
        assert!(a1.plan.telemetry.probation);
        let ctx = a1.learn.clone().expect("a library game learns");
        assert_eq!(ctx.game, id);
        assert_eq!(
            a1.probe.as_ref().map(|p| p.canary.as_str()),
            Some("probe-d3d11tri-dxmt-0.80")
        );

        // DXMT fails early on probation: the loop switches, with the toast.
        let r1 = record(
            &a1.plan,
            Outcome::Crash {
                code: 66,
                signature: None,
            },
            2,
        );
        let start = FallbackCursor::default();
        let st = after_attempt(&s, &finished(&a1, &start, &r1, false)).unwrap();
        assert_eq!(st.advance, Advance::Next { chosen: 1 });
        let toast = events.lock().unwrap().iter().find_map(|e| match e {
            CoreEvent::Session(SessionEvent::FallbackAdvanced {
                from,
                to,
                reason,
                attempt,
                ..
            }) => Some((from.to_string(), to.to_string(), reason.clone(), *attempt)),
            _ => None,
        });
        assert_eq!(
            toast,
            Some((
                "dxmt-0.80".into(),
                "dxvk-macos-1.10.3".into(),
                "DXMT failed to start; switched to DXVK".into(),
                Some(1)
            ))
        );
        let learned = load(data.path(), &id).unwrap();
        assert_eq!(learned.results.len(), 1);
        assert_eq!(learned.results[0].last, Verdict::Fail);
        assert!(learned.winner(&ctx).is_none());

        // The second attempt (DXVK, its first run: probation) runs past 30 s and the user stops it.
        let a2 = attempt(&s, &id, st.cursor.clone()).await;
        assert_eq!(
            a2.plan.chosen_choice().unwrap().renderer.as_str(),
            "dxvk-macos-1.10.3"
        );
        assert!(a2.plan.telemetry.probation);
        let r2 = record(&a2.plan, Outcome::StoppedByUser, 45);
        let st2 = after_attempt(&s, &finished(&a2, &st.cursor, &r2, true)).unwrap();
        assert_eq!(
            (st2.advance, st2.verdict),
            (Advance::Keep, Some(Verdict::Win))
        );

        // Next launch: DXVK first, learned, off probation; `game explain` says so.
        let a3 = attempt(&s, &id, FallbackCursor::default()).await;
        assert_eq!(a3.plan.chain[0].renderer.as_str(), "dxvk-macos-1.10.3");
        assert_eq!(a3.plan.chain[0].why, Layer::Learned);
        assert!(!a3.plan.telemetry.probation);
        let e = library::game_explain(&s, id.clone()).await.unwrap();
        assert_eq!(e.chain[0].renderer.as_str(), "dxvk-macos-1.10.3");
        assert_eq!(e.chain[0].layer, Layer::Learned);
        let value = |k: &str| e.values.iter().find(|v| v.key == k).cloned();
        let chain = value("graphics.chain").unwrap();
        assert_eq!(chain.layer, Layer::Learned);
        assert_eq!(chain.origin, Origin::new("learned", "d3d11"));
        assert_eq!(
            value("learned.renderer").map(|v| v.value),
            Some("dxvk-macos-1.10.3".into())
        );
        assert_eq!(
            value("learned.state").map(|v| v.value),
            Some("trusted".into())
        );
        let page = library::games_list(&s, GameQuery::default()).await.unwrap();
        assert_eq!(page.games[0].state, GameState::Installed);
        assert_eq!(
            page.games[0].renderer.as_ref().map(RendererId::as_str),
            Some("dxvk-macos-1.10.3")
        );
        let detail = library::game_get(&s, id.clone()).await.unwrap();
        assert_eq!(
            detail.learned.map(|l| (l.renderer.to_string(), l.wins)),
            Some(("dxvk-macos-1.10.3".into(), 1))
        );
        assert!(detail.attention.is_none());

        // M4 contracts A6: probation ends with a win, never with a failure. DXMT has only failed
        // here, so the user forcing it again is on probation again, and the same failure switches
        // to DXVK with the toast, as a first forced run does.
        let forced = library::launch_attempt(
            &s,
            PlanTarget::Game(id.clone()),
            Some(rid("dxmt-0.80")),
            vec![],
            None,
            LaunchOptions::default(),
            FallbackCursor::default(),
        )
        .await
        .unwrap();
        assert_eq!(forced.plan.chain[0].renderer.as_str(), "dxmt-0.80");
        assert!(forced.plan.telemetry.probation);
        let rf = record(
            &forced.plan,
            Outcome::Crash {
                code: 66,
                signature: None,
            },
            1,
        );
        let stf = after_attempt(&s, &finished(&forced, &start, &rf, false)).unwrap();
        assert_eq!(stf.advance, Advance::Next { chosen: 1 });
        assert_eq!(
            stf.toast.map(|t| t.message).as_deref(),
            Some("DXMT failed to start; switched to DXVK")
        );

        // Reset: back to the table's head, on probation.
        library::game_reset_learned(&s, id.clone()).await.unwrap();
        let a4 = attempt(&s, &id, FallbackCursor::default()).await;
        assert_eq!(a4.plan.chain[0].renderer.as_str(), "dxmt-0.80");
        assert!(a4.plan.telemetry.probation);
        assert!(load(data.path(), &id).unwrap().is_empty());
        assert!(events.lock().unwrap().iter().any(
            |e| matches!(e, CoreEvent::Library(LibraryEvent::Changed { ids }) if ids == std::slice::from_ref(&id))
        ));
        let missing = GameId::local("00000000-0000-4000-8000-000000000000").unwrap();
        assert_eq!(
            library::game_reset_learned(&s, missing)
                .await
                .unwrap_err()
                .kind,
            wtm_model::ErrorKind::NotFound
        );
    }

    #[tokio::test]
    async fn an_exhausted_chain_needs_attention_until_a_win() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        put_d3d11_artifacts(data.path());
        let s = services(data.path());
        let events = capture(&s);
        let id = add_game(&s, apps.path()).await;
        let mut cursor = FallbackCursor::default();
        let mut last = None;
        for _ in 0..2 {
            let a = attempt(&s, &id, cursor.clone()).await;
            let r = record(&a.plan, Outcome::NoWindow, 60);
            let st = after_attempt(&s, &finished(&a, &cursor, &r, false)).unwrap();
            cursor = st.cursor.clone();
            last = Some((st, a));
        }
        let (st, a) = last.unwrap();
        assert_eq!(st.advance, Advance::Exhausted);
        let ctx = a.learn.unwrap();
        let attention = || standing(data.path(), &ctx).unwrap().attention;
        let att = attention().expect("recorded");
        assert_eq!(att.attempts.len(), 2);
        assert_eq!(att.api, Some(GfxApi::D3d11));
        assert!(events.lock().unwrap().iter().any(|e| matches!(
            e,
            CoreEvent::Notice(Notice {
                code: NoticeCode::NeedsAttention,
                ..
            })
        )));
        let page = library::games_list(&s, GameQuery::default()).await.unwrap();
        assert_eq!(page.games[0].state, GameState::NeedsAttention);
        let page = library::games_list(
            &s,
            GameQuery {
                filters: vec![crate::api::LibraryFilter::NeedsAttention],
                ..GameQuery::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(page.total, 1);
        let detail = library::game_get(&s, id.clone()).await.unwrap();
        let view = detail.attention.expect("the page shows it");
        assert_eq!(
            view.attempts
                .iter()
                .map(|a| a.renderer.as_str())
                .collect::<Vec<_>>(),
            ["dxmt-0.80", "dxvk-macos-1.10.3"]
        );
        assert!(view.attempts.iter().all(|a| a.at.ends_with('Z')));
        let state = || async {
            let e = library::game_explain(&s, id.clone()).await.unwrap();
            e.values
                .iter()
                .find(|v| v.key == "learned.state")
                .map(|v| v.value.clone())
        };
        assert_eq!(state().await.as_deref(), Some("needs_attention"));

        // "Play tries again" (the Needs attention copy): a failure never ends probation, so the
        // next Play runs the chain again from DXMT on probation and exhausts it again, and the
        // record holds that Play's own two attempts. (Before, both renderers counted as "ran":
        // the Play ended on DXMT's first failure with no fallback.)
        let mut cursor = FallbackCursor::default();
        let mut turns = Vec::new();
        for _ in 0..2 {
            let a = attempt(&s, &id, cursor.clone()).await;
            assert!(a.plan.telemetry.probation);
            let r = record(&a.plan, Outcome::NoWindow, 60);
            let st = after_attempt(&s, &finished(&a, &cursor, &r, false)).unwrap();
            cursor = st.cursor.clone();
            let renderer = a.plan.chosen_choice().unwrap().renderer.to_string();
            turns.push((renderer, st.advance));
        }
        assert_eq!(
            turns,
            [
                ("dxmt-0.80".to_owned(), Advance::Next { chosen: 1 }),
                ("dxvk-macos-1.10.3".to_owned(), Advance::Exhausted)
            ]
        );
        assert_eq!(attention().expect("recorded again").attempts.len(), 2);
        assert_eq!(state().await.as_deref(), Some("needs_attention"));
        let learned = load(data.path(), &id).unwrap();
        assert!(
            learned
                .results
                .iter()
                .all(|r| r.wins == 0 && r.failures == 2)
        );
        assert!(learned.ran(&ctx).is_empty() && learned.winner(&ctx).is_none());

        // The user forces DXVK and it works: the attention is cleared.
        let forced = library::launch_attempt(
            &s,
            PlanTarget::Game(id.clone()),
            Some(rid("dxvk-macos-1.10.3")),
            vec![],
            None,
            LaunchOptions::default(),
            FallbackCursor::default(),
        )
        .await
        .unwrap();
        let r = record(&forced.plan, Outcome::StoppedByUser, 90);
        let start = FallbackCursor::default();
        after_attempt(&s, &finished(&forced, &start, &r, true)).unwrap();
        let page = library::games_list(&s, GameQuery::default()).await.unwrap();
        assert_eq!(page.games[0].state, GameState::Installed);
    }

    #[tokio::test]
    async fn learned_avx_and_failed_probes_reach_the_plan() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        put_d3d11_artifacts(data.path());
        let s = services(data.path());
        let id = add_game(&s, apps.path()).await;
        let a = attempt(&s, &id, FallbackCursor::default()).await;
        let ctx = a.learn.clone().unwrap();

        // A failed DXMT probe on this Mac: the next plan skips DXMT and owes DXVK a probe.
        let case = a.probe.clone().unwrap();
        record_probe(
            data.path(),
            wtm_plan::probe::probe_record(
                &case,
                &Outcome::Crash {
                    code: 66,
                    signature: None,
                },
                &["err:module:loader_init \"winemetal.dll\" failed to initialize, aborting"],
                Millis(1400),
                now(),
            ),
        )
        .unwrap();
        assert_eq!(load_probes(data.path()).unwrap().len(), 1);
        let b = attempt(&s, &id, FallbackCursor::default()).await;
        assert_eq!(b.plan.chain[0].renderer.as_str(), "dxvk-macos-1.10.3");
        assert!(
            b.plan
                .rejected
                .iter()
                .any(|r| r.renderer.as_str() == "dxmt-0.80"
                    && r.reason
                        == RejectReason::ValidationFailed {
                            canary: Some(case.canary.clone())
                        })
        );
        let next = b.probe.clone().unwrap();
        assert_eq!(next.key.renderer.as_str(), "dxvk-macos-1.10.3");
        record_probe(
            data.path(),
            wtm_plan::probe::probe_record(
                &next,
                &Outcome::CleanExit { code: 0 },
                &["feature_level=11_0", "PASS d3d11"],
                Millis(3100),
                now(),
            ),
        )
        .unwrap();
        assert!(
            attempt(&s, &id, FallbackCursor::default())
                .await
                .probe
                .is_none(),
            "validated"
        );
        // `--exe` runs (test apps, canaries) ignore probes and learned results.
        let path = exe(&apps.path().join("other"), "d3d11tri.exe", &["d3d11.dll"]);
        let x = library::launch_attempt(
            &s,
            PlanTarget::Exe(path),
            None,
            vec![],
            None,
            LaunchOptions::default(),
            FallbackCursor::default(),
        )
        .await
        .unwrap();
        assert_eq!(x.plan.chain[0].renderer.as_str(), "dxmt-0.80");
        assert!(x.learn.is_none() && x.probe.is_none());

        // A win learned with the AVX retry advertises AVX from the start (the `learned` layer's
        // overlay, M4 contracts C1).
        let mut learned = load(data.path(), &id).unwrap();
        learned.record(
            ctx.key(rid("dxvk-macos-1.10.3"), Some(rid("moltenvk-1.4.2"))),
            Verdict::Win,
            &Outcome::StoppedByUser,
            true,
            now(),
        );
        update(data.path(), &id, |l| *l = learned.clone()).unwrap();
        let c = attempt(&s, &id, FallbackCursor::default()).await;
        assert_eq!(c.plan.env.get("ROSETTA_ADVERTISE_AVX"), Some("1"));
        let e = library::game_explain(&s, id.clone()).await.unwrap();
        let avx = e
            .values
            .iter()
            .find(|v| v.key == "runtime.advertise_avx")
            .unwrap();
        assert_eq!((avx.value.as_str(), &avx.layer), ("true", &Layer::Learned));
        assert_eq!(avx.origin, Origin::new("learned", "runtime.advertise_avx"));

        // Removing the game drops what was learned about it (probe verdicts stay: they are the
        // Mac's).
        let job = library::game_remove(&s, id.clone(), false).await.unwrap();
        s.jobs.wait(job.job).await.unwrap();
        assert!(load(data.path(), &id).unwrap().is_empty());
        assert_eq!(load_probes(data.path()).unwrap().len(), 2);
    }

    /// Exit criterion 1's last clause: a DRM signature never advances the chain and records nothing,
    /// and a `SteamNotReady` outcome reroutes without a verdict either.
    #[tokio::test]
    async fn a_drm_signature_never_advances_the_chain_nor_records_a_verdict() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        put_d3d11_artifacts(data.path());
        let s = services(data.path());
        let events = capture(&s);
        let id = add_game(&s, apps.path()).await;
        let a = attempt(&s, &id, FallbackCursor::default()).await;
        let start = FallbackCursor::default();
        for outcome in [
            Outcome::Crash {
                code: 1,
                signature: Some(SignatureId::new("steam-api-init-failed").unwrap()),
            },
            Outcome::SteamNotReady,
        ] {
            let r = record(&a.plan, outcome.clone(), 2);
            let st = after_attempt(&s, &finished(&a, &start, &r, false)).unwrap();
            // A local game's own prefix (not the Steam prefix): the DRM reroute, never `Keep`.
            assert_eq!(st.advance, Advance::RerouteToSteam, "{outcome:?}");
            assert!(st.verdict.is_none() && st.toast.is_none(), "{outcome:?}");
        }
        assert!(load(data.path(), &id).unwrap().is_empty());
        assert!(
            !events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, CoreEvent::Session(SessionEvent::FallbackAdvanced { .. })))
        );
        // The next launch still starts at the head, on probation.
        let again = attempt(&s, &id, FallbackCursor::default()).await;
        assert_eq!(again.plan.chain[0].renderer.as_str(), "dxmt-0.80");
        assert!(again.plan.telemetry.probation);

        // The same on the state the probation rule changes: with only a failure recorded for
        // DXMT it is planned on probation again, and a DRM outcome there still reroutes without
        // a verdict, a toast or a switch.
        let died = record(
            &again.plan,
            Outcome::Crash {
                code: 66,
                signature: None,
            },
            1,
        );
        let st = after_attempt(&s, &finished(&again, &start, &died, false)).unwrap();
        assert_eq!(st.advance, Advance::Next { chosen: 1 });
        assert_eq!(switches(&events), [dxmt_to_dxvk()]);
        let stored = load(data.path(), &id).unwrap();
        assert_eq!(stored.results.len(), 1);
        assert_eq!(stored.results[0].last, Verdict::Fail);
        let b = attempt(&s, &id, FallbackCursor::default()).await;
        assert_eq!(
            b.plan.chosen_choice().unwrap().renderer.as_str(),
            "dxmt-0.80"
        );
        assert!(b.plan.telemetry.probation);
        for outcome in [
            Outcome::Crash {
                code: 1,
                signature: Some(SignatureId::new("steam-api-init-failed").unwrap()),
            },
            Outcome::SteamNotReady,
        ] {
            let r = record(&b.plan, outcome.clone(), 2);
            let st = after_attempt(&s, &finished(&b, &start, &r, false)).unwrap();
            assert_eq!(st.advance, Advance::RerouteToSteam, "{outcome:?}");
            assert!(st.verdict.is_none() && st.toast.is_none(), "{outcome:?}");
        }
        assert_eq!(load(data.path(), &id).unwrap(), stored, "nothing recorded");
        assert_eq!(switches(&events), [dxmt_to_dxvk()], "no switch");
    }

    /// One Play of a game whose DXMT is broken on this Mac, as the loop makes it through the
    /// library's planning and the turn after each attempt: DXMT is planned first and on
    /// probation, dies at once (the rehearsal's exit 66, `renderer-dll-init-failed`) and the loop
    /// switches; DXVK then shows a window and exits 0 after `secs`. The turn after DXVK's end.
    async fn play_with_broken_dxmt(s: &Services, id: &GameId, secs: u64) -> LoopStep {
        let start = FallbackCursor::default();
        let a = attempt(s, id, start.clone()).await;
        assert_eq!(
            (a.plan.chain[0].renderer.as_str(), a.plan.chosen),
            ("dxmt-0.80", 0)
        );
        assert!(a.plan.telemetry.probation, "DXMT has not won here");
        assert_eq!(a.plan.telemetry.wine_debug, wtm_model::WineDebug::Probation);
        let died = record(
            &a.plan,
            Outcome::Crash {
                code: 66,
                signature: Some(SignatureId::new("renderer-dll-init-failed").unwrap()),
            },
            1,
        );
        let st = after_attempt(s, &finished(&a, &start, &died, false)).unwrap();
        assert_eq!(st.advance, Advance::Next { chosen: 1 });
        assert_eq!(st.verdict, Some(Verdict::Fail));
        let b = attempt(s, id, st.cursor.clone()).await;
        assert_eq!(
            b.plan.chosen_choice().unwrap().renderer.as_str(),
            "dxvk-macos-1.10.3"
        );
        let ended = record(&b.plan, Outcome::CleanExit { code: 0 }, secs);
        after_attempt(s, &finished(&b, &st.cursor, &ended, true)).unwrap()
    }

    /// Open item `second-failure-no-fallback` (the rehearsal of ATTENDED_QUEUE row 48,
    /// 2026-11-14), through the library's planning and the loop's turn. DXMT is broken, DXVK
    /// works.
    ///
    /// - Play 1 falls back; its good run is shorter than a success (exit 0 after 4 s), so only
    ///   DXMT's failure is recorded and there is no winner. `game explain` says
    ///   `learned.state=probation` and no `learned.renderer`.
    /// - Play 2 used to start on DXMT off probation (one recorded run ended it) and end there as
    ///   a plain crash: one attempt, no toast. It starts on probation and falls back again; this
    ///   time the good run counts (exit 0 after 36 s) and DXVK wins.
    /// - Play 3 starts on DXVK, learned and trusted; a crash there keeps the renderer.
    #[tokio::test]
    async fn a_second_play_after_a_fallback_that_did_not_win_falls_back_again() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        put_d3d11_artifacts(data.path());
        let s = services(data.path());
        let events = capture(&s);
        let id = add_game(&s, apps.path()).await;
        let ctx = attempt(&s, &id, FallbackCursor::default())
            .await
            .learn
            .expect("a library game learns");
        assert_eq!(
            learned_keys(&s, &id).await,
            (None, None),
            "nothing learned yet: no learned key"
        );

        // Play 1.
        let st = play_with_broken_dxmt(&s, &id, 4).await;
        assert_eq!(
            (st.advance, st.verdict),
            (Advance::Keep, None),
            "4 s is not a success"
        );
        let learned = load(data.path(), &id).unwrap();
        assert_eq!(learned.results.len(), 1, "{learned:?}");
        assert_eq!(dxmt_result(&learned), (0, 1, Verdict::Fail));
        assert!(learned.winner(&ctx).is_none() && learned.ran(&ctx).is_empty());
        assert_eq!(
            learned_keys(&s, &id).await,
            (None, Some("probation".into()))
        );
        let e = library::game_explain(&s, id.clone()).await.unwrap();
        assert_eq!(e.chain[0].renderer.as_str(), "dxmt-0.80");
        let detail = library::game_get(&s, id.clone()).await.unwrap();
        assert!(detail.learned.is_none() && detail.attention.is_none());

        // Play 2, from a fresh cursor.
        let st = play_with_broken_dxmt(&s, &id, 36).await;
        assert_eq!(
            (st.advance, st.verdict),
            (Advance::Keep, Some(Verdict::Win))
        );
        let learned = load(data.path(), &id).unwrap();
        assert_eq!(dxmt_result(&learned), (0, 2, Verdict::Fail));
        assert_eq!(
            learned
                .winner(&ctx)
                .map(|w| (w.key.renderer.to_string(), w.wins)),
            Some(("dxvk-macos-1.10.3".into(), 1))
        );

        // Play 3: the winner first, off probation; a crash there changes nothing.
        let a3 = attempt(&s, &id, FallbackCursor::default()).await;
        assert_eq!(a3.plan.chain[0].renderer.as_str(), "dxvk-macos-1.10.3");
        assert_eq!(a3.plan.chain[0].why, Layer::Learned);
        assert!(!a3.plan.telemetry.probation);
        assert_eq!(
            learned_keys(&s, &id).await,
            (Some("dxvk-macos-1.10.3".into()), Some("trusted".into()))
        );
        let start = FallbackCursor::default();
        let crashed = record(
            &a3.plan,
            Outcome::Crash {
                code: 5,
                signature: None,
            },
            3,
        );
        let st = after_attempt(&s, &finished(&a3, &start, &crashed, false)).unwrap();
        assert_eq!((&st.advance, st.verdict), (&Advance::Keep, None));
        assert!(st.toast.is_none());
        assert_eq!(load(data.path(), &id).unwrap(), learned, "nothing recorded");

        // One switch per falling-back Play, each DXMT → DXVK as the Play's second attempt.
        assert_eq!(switches(&events), [dxmt_to_dxvk(), dxmt_to_dxvk()]);
    }

    /// §10.5 success, as M4 contracts H4 folds it, through the core: a record that measured its first
    /// window counts the 120 s from the window.
    #[tokio::test]
    async fn a_window_plus_120_s_counts_from_the_first_window() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        put_d3d11_artifacts(data.path());
        let s = services(data.path());
        let id = add_game(&s, apps.path()).await;
        let a = attempt(&s, &id, FallbackCursor::default()).await;
        let start = FallbackCursor::default();
        let crashed = Outcome::Crash {
            code: 5,
            signature: None,
        };
        // A window at 20 s, a crash at 125 s: 105 s after the window, not a success.
        let mut r = record(&a.plan, crashed.clone(), 125);
        r.metrics.first_window_ms = Some(Millis::from_secs(20));
        let st = after_attempt(&s, &finished(&a, &start, &r, true)).unwrap();
        assert_ne!(st.verdict, Some(Verdict::Win));
        // A window at 2 s, a crash at 125 s: a win, kept, and no switch.
        let mut r = record(&a.plan, crashed, 125);
        r.metrics.first_window_ms = Some(Millis::from_secs(2));
        let st = after_attempt(&s, &finished(&a, &start, &r, true)).unwrap();
        assert_eq!(
            (st.advance, st.verdict),
            (Advance::Keep, Some(Verdict::Win))
        );
        // `elapsed_ms` and `first_window_ms` both count from Play, so a slow spawn is not added
        // again: a window at 10 s and a crash at 128 s is 118 s after it, whatever `spawn_ms` was.
        let mut r = record(
            &a.plan,
            Outcome::Crash {
                code: 5,
                signature: None,
            },
            128,
        );
        r.spawn_ms = Millis::from_secs(3);
        r.metrics.first_window_ms = Some(Millis::from_secs(10));
        let st = after_attempt(&s, &finished(&a, &start, &r, true)).unwrap();
        assert_ne!(st.verdict, Some(Verdict::Win));
    }

    #[tokio::test]
    async fn a_running_win_is_recorded_and_ignores_plans_without_a_renderer() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        put_d3d11_artifacts(data.path());
        let s = services(data.path());
        let id = add_game(&s, apps.path()).await;
        let a = attempt(&s, &id, FallbackCursor::default()).await;
        let ctx = a.learn.clone().unwrap();
        assert!(record_running_win(&s, &a.plan, &ctx).unwrap());
        let w = load(data.path(), &id).unwrap().winner(&ctx).unwrap();
        assert_eq!((w.key.renderer.as_str(), w.wins), ("dxmt-0.80", 1));
        // The same session ends past the 120 s mark: its win was recorded while it ran, so it is
        // not counted again.
        let start = FallbackCursor::default();
        let r = record(&a.plan, Outcome::StoppedByUser, 200);
        let mut f = finished(&a, &start, &r, true);
        f.win_recorded = true;
        let st = after_attempt(&s, &f).unwrap();
        assert_eq!(st.verdict, Some(Verdict::Win));
        let learned = load(data.path(), &id).unwrap();
        assert_eq!(learned.winner(&ctx).unwrap().wins, 1);
        assert_eq!(learned.results[0].last_outcome, Outcome::StoppedByUser);
        // Another session without a running record counts its own win.
        after_attempt(&s, &finished(&a, &start, &r, true)).unwrap();
        assert_eq!(
            load(data.path(), &id).unwrap().winner(&ctx).unwrap().wins,
            2
        );
        let mut bare = a.plan.clone();
        bare.chain.clear();
        assert!(!record_running_win(&s, &bare, &ctx).unwrap());
    }

    /// Kills every process whose argv names the test's root (fake Wine and its children), even
    /// when the test panics before the supervisor's drain.
    struct KillUnder(std::path::PathBuf);

    impl Drop for KillUnder {
        fn drop(&mut self) {
            use wtm_supervisor::os::{Os as _, Sig, SystemOs};
            let root = self.0.display().to_string();
            for p in SystemOs.processes().unwrap_or_default() {
                if !p.zombie && p.args.contains(&root) {
                    SystemOs.signal(p.pid, Sig::Kill);
                }
            }
        }
    }

    /// T1 services over fake Wine: the supervisor (this user's session, a private Wine lock,
    /// short quiet timings) as `launch_driver` and `prefix_processes`, the testkit's fake runtime
    /// provider over the fake binaries, and Sikarugir's template built and marked ready (as the
    /// prefix service's own T1 worlds have it). The artifact store is opened once here, so its
    /// startup cleanup (once per root and process) has removed nothing of the D3D11 renderer
    /// directories put down after it; the probe's clone opens the store again for its space
    /// preflight.
    async fn fake_wine(data: &Path) -> (Services, wtm_supervisor::Supervisor) {
        use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig, Timings};
        let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
        let mut s = services(data);
        let cfg = SupervisorConfig::new(
            wtm_supervisor::config::current_session().unwrap(),
            &s.root.data,
            &s.root.logs,
            catalog.signatures.clone(),
        )
        .with_lock(DevLockPolicy::At(data.join("wine.lock")))
        .with_timings(Timings {
            quiet_after_exit: std::time::Duration::from_millis(300),
            quiet_poll: std::time::Duration::from_millis(100),
            drain_grace: std::time::Duration::from_millis(500),
            quiet_wait: std::time::Duration::from_secs(2),
            ..Timings::default()
        });
        let sup = Supervisor::with_displays(
            cfg,
            std::sync::Arc::new(wtm_supervisor::os::SystemOs),
            wtm_supervisor::displays::SetDisplays::fixed(),
        );
        let provider = wtm_testkit::fakes::FakeRuntimeProvider::with_catalog(
            catalog,
            data,
            wtm_model::MacVersion::new(26, 6, 0),
        )
        .with_fake_binaries(wtm_testkit::fixtures::FakeWineBins::locate().unwrap());
        s.seams = Seams::new()
            .with_launch_driver(Arc::new(sup.clone()))
            .with_prefix_processes(Arc::new(sup.clone()))
            .with_runtime_provider(Arc::new(provider));
        let sik = wtm_model::ArtifactId::new("runtime/sikarugir-11.0_1").unwrap();
        let job = crate::services::prefix::template_build(&s, sik, false)
            .await
            .unwrap();
        let crate::api::JobResult::Template(t) = s.jobs.wait(job.job).await.unwrap().result else {
            panic!("the template build returns its template");
        };
        let tdir = wtm_runtime::template::template_dir(data, &t.template);
        let mut report = wtm_prefix::template::read_report(&tdir).unwrap().unwrap();
        report.ready = true;
        wtm_prefix::template::write_report(&tdir, &report).unwrap();
        crate::services::artifacts::open_store(&s).await.unwrap();
        put_d3d11_artifacts(data);
        (s, sup)
    }

    fn prefix_dirs(data: &Path, starting: &str) -> Vec<String> {
        std::fs::read_dir(data.join("prefixes"))
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.starts_with(starting))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A probe on a game that has never run (T1, fake Wine; contract-changes "M4: WP-4.1"'s
    /// found item): its own prefix is made first as its first launch makes it (`g-…`, `d:` on its
    /// install folder, no server left), then the probe runs in a throwaway clone of it, passes
    /// (fake Wine's `d3d11tri.exe` prints `PASS d3d11`), is recorded, and the clone goes. Both
    /// paths: the self-healing loop's pre-launch probe (`sessions::run_probe`, which also attaches
    /// the clone and starts the plan with no ops left) on one game, and `canary --game`
    /// (`probe_game`) on another. Before, both failed `not_found` ("there is no prefix g-…"),
    /// and the loop's probe of an existing prefix failed "no prefix s-probe-… is attached". A
    /// renderer the planner rejects and a game that is not in the library are still refused
    /// before anything is made.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_probe_on_a_game_that_never_ran_makes_its_prefix_first() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let _kill = KillUnder(data.path().to_path_buf());
        let (s, sup) = fake_wine(data.path()).await;
        let cx = JobCx::new(
            wtm_model::CancellationToken::new(),
            wtm_model::ProgressSink::null(),
            Arc::new(wtm_model::NullSink),
        );
        // The loop's probe, before a first Play: the attempt owes one.
        let one = add_game(&s, apps.path()).await;
        let a = attempt(&s, &one, FallbackCursor::default()).await;
        let case = a.probe.clone().expect("a first Play owes a probe");
        assert!(prefix_dirs(data.path(), "g-").is_empty(), "never ran");
        let req = crate::services::sessions::LaunchRequest {
            target: PlanTarget::Game(one.clone()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            args: Vec::new(),
            timeout_s: None,
        };
        let r = crate::services::sessions::run_probe(&s, &req, case, &a.plan.prefix)
            .await
            .unwrap();
        assert!(r.passed, "{r:?}");
        let made = layout_meta(data.path(), &a.plan.prefix);
        assert_eq!(made.role, wtm_model::PrefixRole::Game { game: one.clone() });
        assert!(prefix_dirs(data.path(), "s-probe-").is_empty());
        assert_eq!(load_probes(data.path()).unwrap().len(), 1);
        assert!(
            attempt(&s, &one, FallbackCursor::default())
                .await
                .probe
                .is_none(),
            "the verdict holds"
        );

        // `canary --game` on another game that never ran.
        let two_dir = apps.path().join("two");
        let path = exe(&two_dir, "game.exe", &["d3d11.dll"]);
        let two = library::game_add_local(
            &s,
            AddLocalGame {
                exe: path,
                title: Some("Probed Game".into()),
            },
        )
        .await
        .unwrap()
        .id;
        let prefix = library::launch_prefix(&s, PlanTarget::Game(two.clone()))
            .await
            .unwrap();
        assert_ne!(prefix, a.plan.prefix);
        let view = probe_game(&s, &two, None, &cx).await.unwrap();
        assert_eq!(view.renderer.as_str(), "dxmt-0.80");
        assert_eq!(view.verdict, ProbeVerdict::Pass);
        let made = layout_meta(data.path(), &prefix);
        assert_eq!(made.role, wtm_model::PrefixRole::Game { game: two.clone() });
        let wtm_model::DrivePolicy::Scoped { map } = &made.drives else {
            panic!("a game's own prefix is Scoped: {:?}", made.drives);
        };
        assert!(
            map.iter()
                .any(|m| m.letter == wtm_model::DriveLetter::D
                    && m.target.as_path().ends_with("two")),
            "d: is the install folder: {map:?}"
        );
        assert!(prefix_dirs(data.path(), "s-probe-").is_empty());
        assert_eq!(prefix_dirs(data.path(), "g-").len(), 2);
        // The same probe key: the new verdict replaced the loop's.
        assert_eq!(load_probes(data.path()).unwrap().len(), 1);
        // A second probe clones the prefix that is there now.
        let again = probe_game(&s, &two, Some(rid("dxmt-0.80")), &cx)
            .await
            .unwrap();
        assert_eq!(again.verdict, ProbeVerdict::Pass);

        let e = probe_game(&s, &two, Some(rid("cnc-ddraw-7.1.0.0")), &cx)
            .await
            .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput, "{e:?}");
        let missing = GameId::local("00000000-0000-4000-8000-000000000000").unwrap();
        let e = probe_game(&s, &missing, None, &cx).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
        let drained = sup.drain().await.unwrap();
        assert!(drained.is_clean(), "{drained:?}");
    }

    /// A game's first Play through the loop's own first step (T1, fake Wine; review of
    /// `fix/m4-canary-game-needs-prefix`): `ProductLoop::start` (`sessions::start_attempt` with a
    /// shim and the request's renderer and options, not a plan the test built) on a game that
    /// never ran. `start_attempt` turns any probe error into a warn ("canary probe not run"), so
    /// only the probe's record and its clone's absence show that the probe ran.
    ///
    /// 1. `--prefix` naming another prefix is refused `unsupported` before the probe: no prefix
    ///    is made, no verdict recorded, no clone left.
    /// 2. The Play itself: the probe it owes runs before the launch in a clone that goes, makes
    ///    the game's prefix (`g-…`, role Game) and records one passing verdict. The attempt is then
    ///    planned again (DXMT, now validated) and launched in that prefix; fake Wine's `game.exe`
    ///    exits and the supervisor drains clean.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_first_play_through_the_loop_runs_the_probe_it_owes() {
        use crate::services::sessions::{LaunchRequest, LoopSteps as _, ProductLoop};
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let _kill = KillUnder(data.path().to_path_buf());
        let (s, sup) = fake_wine(data.path()).await;
        let id = add_game(&s, apps.path()).await;
        let a = attempt(&s, &id, FallbackCursor::default()).await;
        assert!(a.probe.is_some(), "a first Play owes a probe");
        let steps = ProductLoop {
            s: s.clone(),
            shims: wtm_shim::ShimWriter::new(data.path().join("shims"))
                .with_namespace("io.github.dsgallups.wintomac.test")
                .without_registration(),
            gate: wtm_supervisor::steam::GatePolicy::default(),
        };
        let req = |prefix: Option<wtm_model::PrefixId>| LaunchRequest {
            target: PlanTarget::Game(id.clone()),
            prefix,
            renderer: None,
            diagnostics: false,
            args: Vec::new(),
            timeout_s: Some(30),
        };

        // 1. A refused `--prefix` leaves nothing behind.
        let rt8 = a.plan.prefix.as_str().rsplit('-').next().unwrap();
        let other = wtm_model::PrefixId::game("other-game", rt8).unwrap();
        assert_ne!(other, a.plan.prefix);
        let e = steps
            .start(&req(Some(other)), FallbackCursor::default(), 0, None)
            .await
            .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported, "{e:?}");
        assert!(e.message.contains("another prefix"), "{e:?}");
        assert!(prefix_dirs(data.path(), "g-").is_empty(), "no prefix made");
        assert!(prefix_dirs(data.path(), "s-probe-").is_empty());
        assert!(load_probes(data.path()).unwrap().is_empty(), "no verdict");

        // 2. The Play.
        let first = steps
            .start(&req(None), FallbackCursor::default(), 0, None)
            .await
            .unwrap();
        let probes = load_probes(data.path()).unwrap();
        assert_eq!(probes.len(), 1, "the probe ran: {probes:?}");
        assert!(probes[0].passed, "{probes:?}");
        assert_eq!(probes[0].key.renderer.as_str(), "dxmt-0.80");
        assert!(
            prefix_dirs(data.path(), "s-probe-").is_empty(),
            "the clone went"
        );
        assert_eq!(first.plan.prefix, a.plan.prefix);
        let made = layout_meta(data.path(), &first.plan.prefix);
        assert_eq!(made.role, wtm_model::PrefixRole::Game { game: id.clone() });
        assert_eq!(
            first.plan.chosen_choice().map(|c| c.renderer.as_str()),
            Some("dxmt-0.80")
        );
        // The attempt's own end (`session_wait` would wait for the loop, which only `play_loop`
        // drives).
        let j = crate::services::sessions::journal(&s);
        let t0 = std::time::Instant::now();
        let ended = loop {
            use wtm_supervisor::journal::SessionJournal as _;
            let rec = j.get(&first.session).unwrap().expect("journaled");
            if let Some(o) = rec.outcome {
                break o;
            }
            assert!(t0.elapsed() < std::time::Duration::from_secs(60), "{rec:?}");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        };
        assert_eq!(ended.prefix, a.plan.prefix);
        assert_eq!(ended.attempt, Some(0));
        assert_eq!(ended.outcome, Outcome::CleanExit { code: 0 }, "{ended:?}");
        assert!(
            attempt(&s, &id, FallbackCursor::default())
                .await
                .probe
                .is_none(),
            "the verdict holds"
        );
        let drained = sup.drain().await.unwrap();
        assert!(drained.is_clean(), "{drained:?}");
    }

    /// The product's loop steps on a Mac where one renderer is broken (T1, fake Wine). Before an
    /// attempt starts, fake Wine's `game.exe` in the game's prefix is scripted by the renderer
    /// the product plans at that cursor (`pfx/.fake-wine/script`; the prefix is made first, as
    /// the attempt's own probe or launch would make it): `dxmt` on DXMT, `other` on any other
    /// renderer. Everything else is [`ProductLoop`](crate::services::sessions::ProductLoop)
    /// itself: the plan, the probe, the launch and [`after_attempt`]'s turn. The product's own
    /// plan of the attempt names the same renderer: the launch's options and shim do not enter
    /// the choice, and fake Wine's probe passes on every renderer, so a probe never moves it.
    #[derive(Clone)]
    struct ScriptedByRenderer {
        inner: crate::services::sessions::ProductLoop,
        dxmt: wtm_testkit::script::Script,
        other: wtm_testkit::script::Script,
    }

    #[wtm_model::async_trait]
    impl crate::services::sessions::LoopSteps for ScriptedByRenderer {
        fn services(&self) -> &Services {
            &self.inner.s
        }

        async fn start(
            &self,
            req: &crate::services::sessions::LaunchRequest,
            cursor: FallbackCursor,
            index: u8,
            play: Option<&SessionId>,
        ) -> Result<crate::services::sessions::Attempted, CoreError> {
            let s = &self.inner.s;
            let planned = library::launch_attempt(
                s,
                req.target.clone(),
                req.renderer.clone(),
                req.args.clone(),
                None,
                LaunchOptions::default(),
                cursor.clone(),
            )
            .await?;
            ensure_probe_source(s, &req.target, &planned.plan.prefix).await?;
            let on_dxmt = planned
                .plan
                .chosen_choice()
                .is_some_and(|c| c.renderer.as_str().starts_with("dxmt"));
            let script = if on_dxmt { &self.dxmt } else { &self.other };
            let state = wtm_prefix::layout::prefix_dir(&s.root.data, &planned.plan.prefix)
                .join(wtm_prefix::layout::PFX)
                .join(".fake-wine");
            std::fs::create_dir_all(&state)
                .and_then(|()| std::fs::write(state.join("script"), format!("game.exe {script}\n")))
                .map_err(|e| CoreError::internal(format!("{}: {e}", state.display())))?;
            self.inner.start(req, cursor, index, play).await
        }

        fn after(
            &self,
            a: &crate::services::sessions::Attempted,
            record: &OutcomeRecord,
            windowed: bool,
            win_recorded: bool,
        ) -> Result<LoopStep, CoreError> {
            self.inner.after(a, record, windowed, win_recorded)
        }

        fn running_win(&self, a: &crate::services::sessions::Attempted) -> Result<bool, CoreError> {
            self.inner.running_win(a)
        }
    }

    /// The loop steps of a T1 world: the product's own, with the test shims the other T1 cases
    /// use (no LaunchServices registration).
    fn product_loop(s: &Services, data: &Path) -> crate::services::sessions::ProductLoop {
        crate::services::sessions::ProductLoop {
            s: s.clone(),
            shims: wtm_shim::ShimWriter::new(data.join("shims"))
                .with_namespace("io.github.dsgallups.wintomac.test")
                .without_registration(),
            gate: wtm_supervisor::steam::GatePolicy::default(),
        }
    }

    /// One Play of `id` through `sessions::play_loop` over [`ScriptedByRenderer`]: `game.exe`
    /// runs `dxmt` on DXMT, and runs for a moment and exits 0 on any other renderer. The Play's
    /// report (`run`'s `attempts=`, `fallback=`).
    async fn play_scripted(
        inner: &crate::services::sessions::ProductLoop,
        id: &GameId,
        dxmt: wtm_testkit::script::Script,
    ) -> crate::api::RunReport {
        use wtm_testkit::script::Script;
        let steps = ScriptedByRenderer {
            inner: inner.clone(),
            dxmt,
            other: Script::new().print("frames=300").sleep_ms(300).exit(0),
        };
        let req = crate::services::sessions::LaunchRequest {
            target: PlanTarget::Game(id.clone()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            args: Vec::new(),
            timeout_s: Some(30),
        };
        let first = crate::services::sessions::play_loop(&steps, req)
            .await
            .unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(90),
            crate::services::sessions::session_wait(&inner.s, first),
        )
        .await
        .expect("the Play ended in time")
        .unwrap()
    }

    /// `game.exe` on a DXMT that cannot load: Wine's loader line (matched as
    /// `renderer-dll-init-failed`) and exit 66, as the rehearsal of row 48 saw it.
    fn dxmt_cannot_load() -> wtm_testkit::script::Script {
        wtm_testkit::script::Script::new()
            .eprint("0024:err:module:loader_init \"winemetal.dll\" failed to initialize, aborting")
            .exit(66)
    }

    /// The renderer switches the bus carried: `(from, to, attempt)` of each `FallbackAdvanced`.
    fn switches(events: &Mutex<Vec<CoreEvent>>) -> Vec<(String, String, Option<u8>)> {
        events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                CoreEvent::Session(SessionEvent::FallbackAdvanced {
                    from, to, attempt, ..
                }) => Some((from.to_string(), to.to_string(), *attempt)),
                _ => None,
            })
            .collect()
    }

    /// DXMT → DXVK as a Play's second attempt.
    fn dxmt_to_dxvk() -> (String, String, Option<u8>) {
        (
            "dxmt-0.80".to_owned(),
            "dxvk-macos-1.10.3".to_owned(),
            Some(1),
        )
    }

    /// `(wins, failures, latest verdict)` of DXMT in `l`.
    fn dxmt_result(l: &LearnedResults) -> (u32, u32, Verdict) {
        let r = l
            .results
            .iter()
            .find(|r| r.key.renderer.as_str() == "dxmt-0.80")
            .expect("DXMT's result");
        (r.wins, r.failures, r.last)
    }

    /// `learned.renderer` and `learned.state` of `game explain`.
    async fn learned_keys(s: &Services, id: &GameId) -> (Option<String>, Option<String>) {
        let e = library::game_explain(s, id.clone()).await.unwrap();
        let value = |k: &str| {
            e.values
                .iter()
                .find(|v| v.key == k)
                .map(|v| v.value.clone())
        };
        (value("learned.renderer"), value("learned.state"))
    }

    /// Open item `second-failure-no-fallback` (the rehearsal of ATTENDED_QUEUE row 48,
    /// 2026-11-14) through the product's own loop (T1, fake Wine): `sessions::play_loop` over
    /// `ProductLoop`'s steps, a library game whose `game.exe` dies on DXMT as a DXMT that cannot
    /// load does and runs for a moment and exits 0 on DXVK.
    ///
    /// 0. The row's set-up: DXMT has a passing probe verdict on the root (recorded here as
    ///    `canary --game` records it with the intact DXMT), then DXMT is broken.
    /// 1. Play 1 owes DXMT no probe and falls back: two attempts (DXVK's probe runs and passes
    ///    before the second), `fallback=dxmt-0.80->dxvk-macos-1.10.3`, exit 0. The good run is
    ///    far shorter than a success, so the store holds DXMT's failure and no winner, and
    ///    `game explain` says `learned.state=probation` with no `learned.renderer`.
    /// 2. Play 2 is the finding: it used to start on DXMT off probation and end there as a plain
    ///    crash (`attempts=1`, no toast). It falls back again, exactly as Play 1.
    ///
    /// The run that counts as a success (30 s) is the core-level test's
    /// (`a_second_play_after_a_fallback_that_did_not_win_falls_back_again`) and `wtm-plan`'s.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_second_play_through_the_loop_falls_back_again_after_a_short_run() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let _kill = KillUnder(data.path().to_path_buf());
        let (s, sup) = fake_wine(data.path()).await;
        let events = capture(&s);
        let id = add_game(&s, apps.path()).await;
        let a = attempt(&s, &id, FallbackCursor::default()).await;
        let ctx = a.learn.clone().expect("a library game learns");
        // 0. DXMT's passing verdict, from before it broke.
        let case = a.probe.clone().expect("a first Play owes DXMT a probe");
        assert_eq!(case.key.renderer.as_str(), "dxmt-0.80");
        record_probe(
            data.path(),
            wtm_plan::probe::probe_record(
                &case,
                &Outcome::CleanExit { code: 0 },
                &["feature_level=11_1", "PASS d3d11"],
                Millis(3100),
                now(),
            ),
        )
        .unwrap();
        let inner = product_loop(&s, data.path());
        let fell_back = |r: &crate::api::RunReport| {
            let seen: Vec<_> = r
                .attempts
                .iter()
                .map(|a| (a.renderer.as_str(), a.outcome.clone()))
                .collect();
            assert_eq!(
                seen,
                [
                    (
                        "dxmt-0.80",
                        Outcome::Crash {
                            code: 66,
                            signature: Some(SignatureId::new("renderer-dll-init-failed").unwrap()),
                        }
                    ),
                    ("dxvk-macos-1.10.3", Outcome::CleanExit { code: 0 }),
                ],
                "DXMT fails to load, DXVK runs"
            );
            let (from, to) = r.fallback().expect("fallback=");
            assert_eq!(
                (from.as_str(), to.as_str()),
                ("dxmt-0.80", "dxvk-macos-1.10.3")
            );
            assert_eq!(r.outcome, Outcome::CleanExit { code: 0 });
            assert_eq!(r.attempt, Some(1));
        };

        // 1. Play 1.
        let one = play_scripted(&inner, &id, dxmt_cannot_load()).await;
        fell_back(&one);
        let mut probed: Vec<_> = load_probes(data.path())
            .unwrap()
            .iter()
            .map(|p| (p.key.renderer.to_string(), p.passed))
            .collect();
        probed.sort();
        assert_eq!(
            probed,
            [
                ("dxmt-0.80".to_owned(), true),
                ("dxvk-macos-1.10.3".to_owned(), true)
            ],
            "DXMT's verdict stands (a passing probe does not see the broken game run), and \
             DXVK's probe ran before the fallback attempt"
        );
        let learned = load(data.path(), &id).unwrap();
        assert_eq!(learned.results.len(), 1, "{learned:?}");
        assert_eq!(dxmt_result(&learned), (0, 1, Verdict::Fail));
        assert!(
            learned.winner(&ctx).is_none(),
            "a short run teaches no winner"
        );
        assert_eq!(
            learned_keys(&s, &id).await,
            (None, Some("probation".into()))
        );
        assert_eq!(switches(&events), [dxmt_to_dxvk()]);

        // 2. Play 2: the same again, not a plain crash on DXMT.
        let two = play_scripted(&inner, &id, dxmt_cannot_load()).await;
        fell_back(&two);
        let learned = load(data.path(), &id).unwrap();
        assert_eq!(learned.results.len(), 1, "{learned:?}");
        assert_eq!(dxmt_result(&learned), (0, 2, Verdict::Fail));
        assert!(learned.winner(&ctx).is_none());
        assert_eq!(
            learned_keys(&s, &id).await,
            (None, Some("probation".into()))
        );
        assert_eq!(switches(&events), [dxmt_to_dxvk(), dxmt_to_dxvk()]);

        let drained = sup.drain().await.unwrap();
        assert!(drained.is_clean(), "{drained:?}");
    }

    /// M4 exit 1's last clause through the product's own loop (T1, fake Wine), on the state the
    /// probation rule changes: DXMT has a failure recorded and no win, so the Play plans it on
    /// probation again. A DRM exit there (a Steamworks failure line, exit 1) never advances the
    /// chain: one attempt, `steam_not_ready`, no `FallbackAdvanced`, and nothing recorded.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_drm_exit_through_the_loop_never_advances_after_a_recorded_failure() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let _kill = KillUnder(data.path().to_path_buf());
        let (s, sup) = fake_wine(data.path()).await;
        let events = capture(&s);
        let id = add_game(&s, apps.path()).await;
        let a = attempt(&s, &id, FallbackCursor::default()).await;
        let ctx = a.learn.clone().expect("a library game learns");
        // An earlier Play's DXMT failure, as its turn recorded it.
        let key = attempt_key(&a.plan, &ctx).unwrap();
        assert_eq!(key.renderer.as_str(), "dxmt-0.80");
        let died = Outcome::Crash {
            code: 66,
            signature: Some(SignatureId::new("renderer-dll-init-failed").unwrap()),
        };
        update(data.path(), &id, |l| {
            l.record(key, Verdict::Fail, &died, false, now());
        })
        .unwrap();
        let stored = load(data.path(), &id).unwrap();
        assert_eq!(dxmt_result(&stored), (0, 1, Verdict::Fail));
        assert_eq!(
            learned_keys(&s, &id).await,
            (None, Some("probation".into()))
        );

        let drm = play_scripted(
            &product_loop(&s, data.path()),
            &id,
            wtm_testkit::script::Script::new()
                .print("[S_API FAIL] SteamAPI_Init() failed; SteamAPI_IsSteamRunning() failed.")
                .exit(1),
        )
        .await;
        assert_eq!(drm.outcome, Outcome::SteamNotReady);
        assert_eq!(drm.attempts.len(), 1, "{:?}", drm.attempts);
        assert_eq!(drm.attempts[0].renderer.as_str(), "dxmt-0.80");
        assert_eq!(drm.attempt, Some(0));
        assert!(drm.fallback().is_none());
        assert_eq!(load(data.path(), &id).unwrap(), stored, "nothing recorded");
        assert!(switches(&events).is_empty(), "no switch");
        // The next Play still plans DXMT first, on probation.
        let again = attempt(&s, &id, FallbackCursor::default()).await;
        assert_eq!(again.plan.chain[0].renderer.as_str(), "dxmt-0.80");
        assert!(again.plan.telemetry.probation);

        let drained = sup.drain().await.unwrap();
        assert!(drained.is_clean(), "{drained:?}");
    }

    fn layout_meta(data: &Path, id: &wtm_model::PrefixId) -> wtm_model::PrefixMeta {
        wtm_prefix::layout::read_meta(&wtm_prefix::layout::prefix_dir(data, id))
            .unwrap()
            .unwrap_or_else(|| panic!("prefix {id} is there"))
    }

    /// Reads never migrate (`plan`, `game explain`, `game list` write nothing): a root whose
    /// `state.sqlite` no M4 build has migrated keeps its schema, and has learned nothing.
    #[tokio::test]
    async fn a_read_never_migrates_the_state_database() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        put_d3d11_artifacts(data.path());
        let s = services(data.path());
        let id = add_game(&s, apps.path()).await;
        let path = data.path().join("state.sqlite");
        let m3: Vec<_> = wtm_store::db::migrations()
            .iter()
            .copied()
            .filter(|(v, _, _)| *v <= 50 || *v >= 100)
            .collect();
        drop(wtm_store::StateDb::open_with(&path, &m3).unwrap());
        let a = attempt(&s, &id, FallbackCursor::default()).await;
        assert!(a.plan.telemetry.probation);
        library::game_explain(&s, id.clone()).await.unwrap();
        library::games_list(&s, GameQuery::default()).await.unwrap();
        library::game_get(&s, id.clone()).await.unwrap();
        let applied = wtm_store::StateDb::open_read(&path)
            .unwrap()
            .unwrap()
            .applied_migrations()
            .unwrap();
        assert!(!applied.contains(&"0060_learned".to_owned()), "{applied:?}");
    }

    /// A `state.sqlite` this build cannot read (here two migrations newer) plans as if nothing were
    /// learned and the experimental toggle were off; a reset is refused (a write), and removing the
    /// game still works (learned results may be lost without harm).
    #[tokio::test]
    async fn an_unreadable_state_database_plans_as_nothing_learned() {
        let apps = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        put_d3d11_artifacts(data.path());
        let s = services(data.path());
        let id = add_game(&s, apps.path()).await;
        let a = attempt(&s, &id, FallbackCursor::default()).await;
        let ctx = a.learn.clone().unwrap();
        assert!(record_running_win(&s, &a.plan, &ctx).unwrap());
        assert!(
            !attempt(&s, &id, FallbackCursor::default())
                .await
                .plan
                .telemetry
                .probation
        );
        let mut newer: Vec<(u32, &str, &str)> = wtm_store::db::migrations().to_vec();
        newer.push((9998, "9998_future", "SELECT 1;"));
        newer.push((9999, "9999_future", "SELECT 1;"));
        drop(wtm_store::StateDb::open_with(&data.path().join("state.sqlite"), &newer).unwrap());

        let b = attempt(&s, &id, FallbackCursor::default()).await;
        assert_eq!(b.plan.chain[0].renderer.as_str(), "dxmt-0.80");
        assert!(b.plan.telemetry.probation, "nothing learned");
        library::game_explain(&s, id.clone()).await.unwrap();
        let page = library::games_list(&s, GameQuery::default()).await.unwrap();
        assert_eq!(page.games[0].state, GameState::Installed);
        let e = library::game_reset_learned(&s, id.clone())
            .await
            .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported, "{e:?}");
        let job = library::game_remove(&s, id.clone(), false).await.unwrap();
        match s.jobs.wait(job.job).await.unwrap().result {
            crate::api::JobResult::Removal(r) => assert_eq!(r.removed, 1),
            other => panic!("{}", other.name()),
        }
        assert_eq!(
            library::games_list(&s, GameQuery::default())
                .await
                .unwrap()
                .total,
            0
        );
    }
}
