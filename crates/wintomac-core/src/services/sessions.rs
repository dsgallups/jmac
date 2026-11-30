//! Sessions: play, run, warm, stop, wait, log tail (ARCHITECTURE §7, §11), and the **single
//! composer** of shim, plan and supervisor (§3.2).
//!
//! Owner: WP-1.5 (Team Supervisor, M1); WP-3.2 in M3 (Steam-aware launching, the speculative
//! warm, the concurrency prompt).
//!
//! The order (§3.2, "Composition happens only in the core"):
//! 0. "Stop X and start Y?" ([`concurrency`]): a Play beyond `max_gui_sessions` is refused before
//!    anything is written, across processes (the journal); after a DRM outcome in a Steam
//!    title's own prefix the learned route to the Steam prefix is recorded first
//!    ([`steam::reroute_after_drm`]);
//! 1. `wtm-shim::ensure` (WP-1.4): write, sign and register the game's shim bundle, on the
//!    runtime the planner routes the game to ([`launch_subject`]: one place for that runtime's
//!    installed facts, the shim's slug and its Dock title);
//! 2. `wtm-plan::plan` (WP-1.3b), through the library service's `launch_plan`: the same inputs as
//!    `wintomac plan`, with the ensured shim;
//!
//!    2b. **the display step** ([`displays`], §7.2 "Displays"), before the gate and the prefix
//!    step: an idle wineserver in the plan's prefix that lived across a change of the macOS main
//!    display is ended (in the Steam prefix: the signed-in client is stopped, and the gate
//!    starts it again), because a game started on it opens as a 1024x768 window with no
//!    monitors or resolutions to choose;
//! 3. **the Steam gate** ([`steam::gate`], §7.4 step 4) for a plan with `steam.gate`, before the
//!    prefix: the Steam prefix is the client host's; a client that is not signed in ends the
//!    launch as a session with outcome `SteamNotReady`, nothing spawned. Past the gate, a title
//!    just rerouted there gets its saves ([`steam::move_rerouted_saves`]). Then, in the shared
//!    Steam prefix, the **launch slot** ([`steam::slot`]): one launch at a time until its first
//!    window, so its registry deltas are the ones its process reads;
//! 4. the prefix, WP-1.2's `prefix::ensure_for_launch`: created from the runtime's ready template
//!    when missing, `d:` on the directory the plan expects (`library::launch_drive_root`; none in
//!    the Steam prefix), every `prefix_op` reconciled (`wtm_prefix::reconcile`; registry deltas
//!    through `PrefixProcesses::reg_import`, `OnlineRegExe`, while a server runs, as in the Steam
//!    prefix), attached to the supervisor; the supervisor then starts the plan with no op left.
//!    No server is started here, so `elapsed_ms`/`spawn_ms` keep the server's start (T8);
//! 5. the shim's one-time pre-warm (§11.2) through the PrefixHost, when the bundle is new;
//! 6. the supervisor: `LaunchModelDriver::start` with a session dir (`sessions/<game>/<ts>/`),
//!    and `run --timeout` ([`start_planned`]).
//!
//! `game_warm` ([`warm`], §11.5) runs steps 1–2 and 4–5 and leaves the server up with `-p30` (or
//! starts the Steam client for a Steam-prefix title). While the plan still owes a canary probe
//! (§10.6) it runs steps 1–2 and 4 only (no pre-warm, no client) and leaves the server down, so
//! the first Play's probe can clone the prefix ([`run_probe`]); a Play whose plan owes a probe the
//! warm's did not ends the warm's server first ([`end_warm_server`]).
//!
//! Everything after a start (`session_wait`, `sessions`, `sessions stop`, the log tail) works
//! over the injected seams (`launch_driver`, `prefix_processes`) and the supervisor's journal
//! (`$DATA/journal/sessions`), so it also sees sessions another process started (§7.6). All of
//! it needs the supervisor wired: without it every entry fails `not_implemented(…, WP-1.5)`
//! (exit 3), as on the M0 product core, before anything is written.
//!
//! No domain crate composes these sideways: a program (`run --exe`) launches through
//! [`compose`], and a library game's Play through the self-healing loop ([`play_loop`]), whose
//! every attempt runs the same steps ([`start_attempt`]: the shim, the plan, then
//! `ProductSteps::start_composed`'s steps 3–6).
//! A loop attempt's `Exited` event follows its turn, so the turn's `FallbackAdvanced` comes
//! first ([`LoopAttemptSink`]; a Steam game's gated attempt included); its `State{Exited}` and
//! journal row do not wait.
//!
//! **M4 seams** (contracts C2, C9; pre-declared by Core in Wave 0, WP-4.2 fills the loop): each
//! attempt plans through `library::launch_attempt` at the loop's cursor, `learned::after_attempt`
//! says what follows an attempt, a probe the plan still owes runs through C2's seams
//! ([`run_probe`]: `prefix::throwaway_clone`, `library::probe_plan`, `learned::record_probe`,
//! `prefix::discard_clone`), and `prefix::ensure_runtime` serves the on-demand runtime (A8).
//! [`run_for_bench`] is written in full: `run` with the bench's HUD log, waited for, for WP-4.4's
//! bench. The composition root calls `storage::sessions_changed` when a session starts or ends
//! (`core.rs`).

pub(crate) mod displays;
#[cfg(test)]
mod displays_tests;
pub(crate) mod steam;
#[cfg(test)]
mod steam_tests;
mod warm;

use super::Services;
use crate::api::{
    FramePoint, FrameSeries, LastSession, LogSink, NativeFeelView, PlanTarget, RunReport,
    RunRequest, SessionIdDto, SessionView, StopModeDto,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wtm_model::{
    ArtifactRef, CancellationToken, CoreError, CoreEvent, EventSink, GameId, InstalledRuntime,
    JobCx, LaunchModel, LaunchOptions, LaunchPlan, Linger, LogLine, LogStream, Outcome,
    OutcomeRecord, PrefixId, PrefixIdKind, ProgressSink, RendererId, SessionEvent, SessionId,
    SessionIo, SessionKind, SessionState, ShimRef, StopMode, StopTarget, UnixPath, async_trait,
};
use wtm_shim::{EnsureOptions, Prewarm, ShimTarget, ShimWriter};
use wtm_supervisor::hud::HudParser;
use wtm_supervisor::journal::{FileJournal, SessionJournal, SessionRecord};
use wtm_supervisor::os::{Os, SystemOs, same_start};
use wtm_supervisor::steam::GatePolicy;

/// One launch as the composer sees it (from `game_play` or `run`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchRequest {
    pub(crate) target: PlanTarget,
    pub(crate) prefix: Option<PrefixId>,
    pub(crate) renderer: Option<RendererId>,
    pub(crate) diagnostics: bool,
    pub(crate) args: Vec<String>,
    /// `run --timeout S`: the stop ladder after S seconds.
    pub(crate) timeout_s: Option<u32>,
}

impl LaunchRequest {
    /// The planner's launch options (`run --diagnostics`). Every session asks for frame
    /// statistics (`hud.csv`, M4 contracts A7: `frame_stats`). The planner's rule R2 (U6,
    /// decided 2026-11-09) gives them only to a diagnostics or a bench launch: the HUD logs its
    /// frames only with its visible overlay (WP-4.2 Q8a), and plain play gets no overlay.
    fn options(&self) -> LaunchOptions {
        LaunchOptions {
            diagnostics: self.diagnostics,
            frame_stats: true,
            ..LaunchOptions::default()
        }
    }
}

/// The three composed steps. The product implements them with `wtm-shim`, `wtm-plan` and the
/// supervisor; tests implement them with fakes to pin the order.
#[async_trait]
pub(crate) trait LaunchSteps: Send + Sync {
    type Shim: Send + Sync;
    type Plan: Send + Sync;

    /// Step 1: the shim bundle (`None` for launch models without one).
    async fn ensure_shim(&self, req: &LaunchRequest) -> Result<Self::Shim, CoreError>;
    /// Step 2: the plan, which needs the shim's path (`PlanInputs.shim`).
    async fn plan(&self, req: &LaunchRequest, shim: &Self::Shim) -> Result<Self::Plan, CoreError>;
    /// Steps 3–5: the prefix, the pre-warm and the process on the supervisor; returns the
    /// journaled session.
    async fn start(&self, req: &LaunchRequest, plan: &Self::Plan) -> Result<SessionId, CoreError>;
}

/// Shim, then plan, then supervisor; the first failure stops the launch.
pub(crate) async fn compose<S: LaunchSteps>(
    steps: &S,
    req: &LaunchRequest,
) -> Result<SessionId, CoreError> {
    let shim = steps.ensure_shim(req).await?;
    let plan = steps.plan(req, &shim).await?;
    steps.start(req, &plan).await
}

/// The product's steps, over the injected seams (`Services`: `launch_driver()`,
/// `prefix_processes()`, …) and the library service's planner.
pub(crate) struct ProductSteps<'a> {
    pub(crate) s: &'a Services,
    /// `$DATA/shims` with the product's bundle ids (`…wintomac.lib.<slug>`), registered; unit
    /// tests use their own namespace (no test registers a product id).
    pub(crate) shims: ShimWriter,
    /// The Steam gate's bounds (§7.4 step 4: 60 s).
    pub(crate) gate: GatePolicy,
}

impl<'a> ProductSteps<'a> {
    pub(crate) fn new(s: &'a Services) -> ProductSteps<'a> {
        ProductSteps {
            s,
            shims: ShimWriter::new(s.root.data.join("shims")),
            gate: GatePolicy::default(),
        }
    }
}

/// What step 1 hands on: the bundle, and its pre-warm while it has not had one.
#[derive(Debug, Clone)]
pub(crate) struct EnsuredShim {
    pub(crate) shim: ShimRef,
    pub(crate) prewarm: Option<Prewarm>,
}

/// What step 2 hands on.
#[derive(Debug, Clone)]
pub(crate) struct ComposedPlan {
    pub(crate) plan: LaunchPlan,
    pub(crate) shim: Option<EnsuredShim>,
    /// The inputs the plan was made from, for `inputs.json` (M4 contracts A12), when the
    /// library's planning hands them on (not yet: contract-changes "M4: WP-4.2" request R1).
    pub(crate) inputs: Option<wtm_model::PlanInputs>,
}

fn shim_err(e: wtm_shim::ShimError) -> CoreError {
    CoreError::from(e)
}

/// The compiled catalog.
pub(crate) fn catalog() -> Result<&'static wtm_catalog::LoadedCatalog, CoreError> {
    wtm_catalog::compiled().map_err(|e| CoreError::internal(format!("the compiled catalog: {e}")))
}

/// The installed facts of the runtime `aref` (WP-3.2, carried from WP-1.5 item 7c and WP-1.8b
/// item 7: one rule for the sessions and the Steam client): what `wtm-runtime`'s providers say
/// over the store's committed trees (receipts, WP-1.1), as the prefix service and the Steam
/// client host resolve it (`services::prefix`'s `Ctx::runtime`). The injected providers when a
/// test injects them. A runtime that is not installed is `not_found`; the build must be the one
/// `aref` names.
pub(crate) async fn store_runtime(
    s: &Services,
    aref: &ArtifactRef,
) -> Result<InstalledRuntime, CoreError> {
    let rt = super::prefix::runtime(s, &aref.id).await.map_err(|e| {
        if e.kind == wtm_model::ErrorKind::NotFound {
            CoreError::not_found(format!(
                "runtime {} is not installed; install it on the Engines page",
                aref.id
            ))
            .with_detail(format!("`jmac artifacts import-local`; {}", e.message))
        } else {
            e
        }
    })?;
    if rt.spec.artifact != *aref {
        return Err(CoreError::integrity(format!(
            "the plan's runtime {} ({}) is not the one installed ({})",
            aref.id,
            aref.sha8(),
            rt.spec.artifact.sha8()
        )));
    }
    Ok(rt)
}

/// What a launch is about (WP-3.2, carried from WP-1.5 item 7c: `launch_subject`): the runtime
/// the library routes it to, with its installed facts, and the shim it gets (one per game and
/// runtime, §11.2).
pub(crate) struct LaunchSubject {
    pub(crate) runtime: InstalledRuntime,
    pub(crate) target: ShimTarget,
    pub(crate) icon: Option<wtm_model::IconImage>,
}

/// The slug of the shim: a library game's is the one the library lays its prefix out with
/// (`g-<slug>-<rt8>`: the index's slug, which is not de-duplicated, so two games with one title
/// share a prefix and a shim, whether local or Steam); otherwise the title's. [`shim_slug`] then
/// keeps it off the reserved slug.
fn subject_slug(route: &LaunchPlan, title: &str) -> String {
    if route.prefix.kind() == PrefixIdKind::Game {
        let suffix = format!("-{}", route.runtime.sha8());
        if let Some(slug) = route
            .prefix
            .as_str()
            .strip_prefix("g-")
            .and_then(|r| r.strip_suffix(suffix.as_str()))
            .filter(|s| !s.is_empty())
        {
            return slug.to_owned();
        }
    }
    wtm_model::slug(title)
}

/// The slug of `target`'s shim, given its game's slug (or its exe's). The Steam client's shim lives
/// in the same root, so a game never takes `steam-client`: such a game gets `game-<target key>`.
/// Every path that names a game's shims goes through this, the launch and `game remove` alike.
pub(crate) fn shim_slug(slug: String, target: &PlanTarget) -> String {
    if slug.is_empty() || slug == wtm_shim::STEAM_CLIENT_SLUG {
        return format!("game-{}", wtm_model::slug(&target_key(target)));
    }
    slug
}

/// The launch's subject: the routed plan, the runtime's facts, and the shim's slug, Dock title and
/// icon (`--exe` → the exe's stem and icon; a library game → its title, its icon being read only
/// for a bundle that has none, in `ensure_shim`). `None` for a launch that has no shim (a session
/// kind other than `Game`).
pub(crate) async fn launch_subject(
    s: &Services,
    req: &LaunchRequest,
) -> Result<Option<LaunchSubject>, CoreError> {
    let route = super::library::launch_plan(
        s,
        req.target.clone(),
        req.renderer.clone(),
        req.args.clone(),
        None,
        req.options(),
    )
    .await?;
    if route.kind != SessionKind::Game {
        return Ok(None);
    }
    let runtime = store_runtime(s, &route.runtime).await?;
    let (title, icon) = match &req.target {
        PlanTarget::Exe(exe) => {
            let path = PathBuf::from(exe);
            let title = path
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("game")
                .to_owned();
            let icon =
                tokio::task::spawn_blocking(move || wtm_pe::icon_from_file(&path).ok().flatten())
                    .await
                    .ok()
                    .flatten();
            (title, icon)
        }
        PlanTarget::Game(id) => (
            super::library::game_get(s, id.clone()).await?.summary.title,
            None,
        ),
    };
    let slug = shim_slug(subject_slug(&route, &title), &req.target);
    let target = ShimTarget::game(slug, title).map_err(shim_err)?;
    Ok(Some(LaunchSubject {
        runtime,
        target,
        icon,
    }))
}

fn target_key(t: &PlanTarget) -> String {
    match t {
        PlanTarget::Game(g) => g.to_string(),
        PlanTarget::Exe(p) => p.clone(),
    }
}

#[async_trait]
impl LaunchSteps for ProductSteps<'_> {
    type Shim = Option<EnsuredShim>;
    type Plan = ComposedPlan;

    async fn ensure_shim(&self, req: &LaunchRequest) -> Result<Option<EnsuredShim>, CoreError> {
        // Nothing is written for a launch that cannot start.
        require_supervisor(self.s)?;
        self.s.prefix_processes()?;
        // A Steam title that ended `SteamNotReady` in its own prefix moves to the Steam prefix
        // first (the learned route), so the shim below is the Steam lane runtime's.
        steam::reroute_after_drm(self.s, req).await?;
        // The shim is per (game, runtime): a plan without one names the routed runtime.
        let Some(subject) = launch_subject(self.s, req).await? else {
            return Ok(None);
        };
        let LaunchSubject {
            runtime: rt,
            target,
            icon,
        } = subject;
        let writer = self.shims.clone();
        let (data, launched) = (self.s.root.data.clone(), req.target.clone());
        let ensured = tokio::task::spawn_blocking(move || {
            // T6's icon. The program is read only for a bundle `ensure` would build without one
            // (none yet, a rebuild for any reason, or the placeholder), so a kept bundle costs a
            // launch nothing and a rebuild keeps the game's icon. Swapping the placeholder for it
            // is the one rebuild identity asks for by itself (§11.2 "Stability"): it happens
            // once, and after that the icon stays what it is.
            let wants = writer.wants_icon(&target, &rt);
            let icon = icon.or_else(|| {
                let exe = super::library::launch_exe(&data, &launched).ok().flatten();
                wtm_pe::icon_from_file(&exe.filter(|_| wants)?)
                    .ok()
                    .flatten()
            });
            let opts = EnsureOptions {
                refresh_identity: wants && icon.is_some(),
            };
            writer.ensure_with(&target, &rt, icon.as_ref(), opts)
        })
        .await
        .map_err(|e| CoreError::internal(format!("shim task failed: {e}")))?
        .map_err(shim_err)?;
        Ok(Some(EnsuredShim {
            shim: ensured.shim,
            prewarm: ensured.prewarm,
        }))
    }

    async fn plan(
        &self,
        req: &LaunchRequest,
        shim: &Option<EnsuredShim>,
    ) -> Result<ComposedPlan, CoreError> {
        self.plan_with(req, shim, req.options()).await
    }

    async fn start(&self, req: &LaunchRequest, c: &ComposedPlan) -> Result<SessionId, CoreError> {
        self.start_composed(req, c, None).await
    }
}

impl ProductSteps<'_> {
    /// Step 2 with the launch's `options` (the bench's HUD log, [`run_for_bench`]).
    async fn plan_with(
        &self,
        req: &LaunchRequest,
        shim: &Option<EnsuredShim>,
        options: LaunchOptions,
    ) -> Result<ComposedPlan, CoreError> {
        self.plan_owing(req, shim, options).await.map(|(c, _)| c)
    }

    /// Step 2, and the canary probe its plan still owes (§10.6, `library::LaunchAttempt::probe`):
    /// what a first Play through the loop runs before the launch ([`start_attempt`]). Only the
    /// speculative warm reads it (`warm::warm`): it leaves the server down while a probe is owed,
    /// so that Play's probe can clone the prefix (open item `warm-skips-probe`, option (c)).
    async fn plan_owing(
        &self,
        req: &LaunchRequest,
        shim: &Option<EnsuredShim>,
        options: LaunchOptions,
    ) -> Result<(ComposedPlan, Option<wtm_plan::probe::ProbeCase>), CoreError> {
        // The attempt, not just its plan: a session outside the loop (`run --exe`, the bench)
        // records `inputs.json` too (A12), so `replay` works on it (WP-4.4's accept line 3).
        let a = super::library::launch_attempt(
            self.s,
            req.target.clone(),
            req.renderer.clone(),
            req.args.clone(),
            shim.as_ref().map(|e| e.shim.clone()),
            options,
            wtm_model::FallbackCursor::default(),
        )
        .await
        .map_err(with_rejections)?;
        let plan = a.plan;
        if let Some(p) = &req.prefix
            && *p != plan.prefix
        {
            return Err(CoreError::unsupported(format!(
                "running in another prefix ({p}) than the planned one ({}) is not supported yet \
                 (the library plans the launch's own prefix)",
                plan.prefix
            )));
        }
        let c = ComposedPlan {
            plan,
            shim: shim.clone(),
            inputs: Some(a.inputs),
        };
        Ok((c, a.probe))
    }

    /// Steps 3–5 (see the module docs); `attempt`: the session is an attempt of the self-healing
    /// loop.
    async fn start_composed(
        &self,
        req: &LaunchRequest,
        c: &ComposedPlan,
        attempt: Option<AttemptMark<'_>>,
    ) -> Result<SessionId, CoreError> {
        // No launch on files a job is writing, and none of those jobs starts before this session
        // is in the journal, where they look.
        let _files = match &req.target {
            PlanTarget::Game(id) => match id.steam_appid() {
                Some(appid) => Some(
                    crate::services::steam::manage::hold_files(&self.s.root.data, appid).await?,
                ),
                None => None,
            },
            PlanTarget::Exe(_) => None,
        };
        // §12.2 step 6: what the install could not finish, before the gate: the stage snapshots
        // the prefix, a served prefix refuses that, and the gate leaves the client running. Best
        // effort: a stage that cannot run says why in the install record and the launch goes on.
        if let PlanTarget::Game(id) = &req.target
            && let Some(appid) = id.steam_appid()
        {
            let cx = JobCx::new(
                CancellationToken::new(),
                ProgressSink::null(),
                self.s.bus.clone(),
            );
            let target = &c.plan.prefix;
            crate::services::steam::manage::ensure_dependencies(self.s, appid, target, &cx).await;
        }
        // Step 2b (§7.2 "Displays"), then step 3 (§7.4 step 4): the Steam gate, before the
        // prefix (the Steam prefix is the client host's); a client that is not ready ends the
        // launch as `SteamNotReady`. The display step comes first because the gate passes a
        // signed-in client at once: an idle server that lived across a change of the main
        // display is ended here (in the Steam prefix: the client stopped, and the gate starts it
        // again). Once more when the server the gate brought up is stale already: the display
        // changed while the client started.
        let mut pass = crate::services::steam::manage::DisplayPass::new(&self.s.root.data);
        let gated = c.plan.steam.as_ref().is_some_and(|st| st.gate);
        for round in 1..=displays::MAX_ROUNDS {
            let refresh = displays::before_launch(self.s, &c.plan, &mut pass).await;
            if let Some(id) = steam::gate(self.s, req, &c.plan, &self.gate, attempt).await? {
                return Ok(id);
            }
            let look_again = gated
                && round < displays::MAX_ROUNDS
                && match refresh {
                    displays::DisplayRefresh::Deferred(why) => why.passes_with_the_gate(),
                    _ => true,
                }
                && displays::changed(self.s, &c.plan.prefix).await;
            if !look_again {
                break;
            }
        }
        // Past the gate the client has made the Steam prefix: a title just rerouted there gets
        // its saves first (§7.6, §9.5), before it is the prefix's newest session.
        steam::move_rerouted_saves(self.s, req, &c.plan).await;
        // The shared Steam prefix: one launch until its first window (§9.6, WP-3.2 task 1).
        let slot = steam::slot(self.s, &c.plan).await?;
        // Step 4 (WP-1.2): the prefix exists, maps `d:` as planned (none in the Steam prefix),
        // is reconciled to the plan's ops (registry deltas through `OnlineRegExe` while the
        // client's server runs) and is attached; the supervisor gets the plan with none left.
        let d = if steam::is_steam_plan(&c.plan) {
            None
        } else {
            Some(super::library::launch_drive_root(self.s, &req.target).await?)
        };
        super::prefix::ensure_for_launch(self.s, &c.plan, d.as_ref()).await?;
        let plan = LaunchPlan {
            prefix_ops: Vec::new(),
            ..c.plan.clone()
        };
        if let Some(pw) = c.shim.as_ref().and_then(|e| e.prewarm.as_ref()) {
            // The pre-warm runs in the prefix (and starts its server, which the launch right
            // after then finds running).
            self.s
                .prefix_processes()?
                .ensure_server(&plan.prefix, Linger::GAME)
                .await?;
            prewarm(self.s, &self.shims, &plan.prefix, pw).await;
        }
        // The plan's letters once more, right before the spawn: a server the pre-warm started
        // has run Wine's mountmgr, and the game opens its program by `D:\` (contract-changes
        // "M3 sitting: host volume letters"). This undoes a mountmgr pass that is over; one the
        // spawn's own server start runs comes after it, and there the hold's `d:` with no `d::`
        // is what keeps the letter (`prefix::reassert_launch_drives`). The Steam prefix's
        // letters are the client host's.
        if d.is_some() {
            super::prefix::reassert_launch_drives(self.s, &plan.prefix).await?;
        }
        steam::applaunch_notice(self.s, &plan);
        steam::ensure_client_alias(self.s, &plan).await?;
        let recorded = Recorded {
            plan: Some(&c.plan),
            inputs: c.inputs.as_ref(),
            attempt,
        };
        let id = start_spawn_with(self.s, req, &plan, recorded).await?;
        if let Some(slot) = slot {
            steam::hold_slot(self.s, slot, &id, &plan);
        }
        Ok(id)
    }
}

/// Step 4 (§11.2): one `cmd /c exit` through a new shim absorbs the loader path's AOT cost; once
/// it exits the bundle is marked, so later launches skip it. A failure is only a warning (a line
/// in `$LOGS/shims/prewarm-<bundle>.log`; the core has no `tracing` edge): the launch then pays
/// the cost itself.
async fn prewarm(s: &Services, shims: &ShimWriter, prefix: &PrefixId, pw: &Prewarm) {
    let dir = s.root.logs.join("shims");
    let name = pw
        .shim
        .bundle
        .as_path()
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "shim".into());
    let log = dir.join(format!("prewarm-{name}.log"));
    let note = |msg: String| {
        use std::io::Write as _;
        if let Ok(mut f) = wtm_supervisor::os::open_append(&log) {
            let _ = writeln!(f, "--- wintomac: {msg}");
        }
    };
    match prewarm_once(s, shims, prefix, pw, &dir, &log).await {
        Ok(ms) => note(format!("pre-warm of {} done in {ms} ms", pw.shim.bundle)),
        Err(e) => note(format!(
            "pre-warm of {} failed (the launch pays the cost itself): {e}",
            pw.shim.bundle
        )),
    }
}

async fn prewarm_once(
    s: &Services,
    shims: &ShimWriter,
    prefix: &PrefixId,
    pw: &Prewarm,
    dir: &Path,
    log: &Path,
) -> Result<u128, String> {
    let pp = s.prefix_processes().map_err(|e| e.to_string())?;
    let unix = |p: &Path| UnixPath::new(p).map_err(|e| e.to_string());
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let io = SessionIo {
        dir: unix(dir)?,
        events: s.bus.clone(),
        cancel: CancellationToken::new(),
    };
    let t0 = std::time::Instant::now();
    let started = pp
        .spawn(pw.process_spec(prefix.clone(), unix(log)?), &io)
        .await
        .map_err(|e| format!("did not start: {e}"))?;
    let (pid, deadline) = (started.pid, pw.deadline);
    let exited = tokio::task::spawn_blocking(move || wtm_sys::kqueue::wait_exit(pid, deadline))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    if !exited {
        // Its own process group (§7.3); the supervisor reaps it.
        let _ = wtm_sys::spawn::killpg(pid, wtm_sys::spawn::Signal::Kill);
        return Err(format!("pid {pid} did not end within {deadline:?}"));
    }
    let writer = shims.clone();
    let shim = pw.shim.clone();
    tokio::task::spawn_blocking(move || writer.mark_prewarmed(&shim))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("marker: {e}"))?;
    Ok(t0.elapsed().as_millis())
}

/// The supervisor's journal of this data root.
pub(crate) fn journal(s: &Services) -> FileJournal {
    FileJournal::at_data_root(&s.root.data)
}

/// The services need the supervisor wired (the `launch_driver` slot): `not_implemented` names
/// WP-1.5 until it is (exit 3 on the M0 product core).
fn require_supervisor(s: &Services) -> Result<(), CoreError> {
    s.launch_driver().map(|_| ())
}

fn journal_err(e: std::io::Error) -> CoreError {
    CoreError::internal(format!("sessions journal: {e}"))
}

/// The session dirs of one game or program (`sessions/<slug>/`).
fn slug(req: &LaunchRequest, plan: &LaunchPlan) -> String {
    let raw = match (&req.target, &plan.game) {
        (PlanTarget::Game(g), _) | (_, Some(g)) => g.to_string(),
        (PlanTarget::Exe(p), None) => Path::new(p)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "program".into()),
    };
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// §7.7: the last 10 session dirs per game are kept (live sessions never removed).
pub(crate) const KEEP_PER_GAME: usize = 10;

/// Removes the oldest session dirs of `game_dir` beyond [`KEEP_PER_GAME`] (names sort by time).
fn prune_sessions(game_dir: &Path, live: &[PathBuf]) {
    let Ok(rd) = std::fs::read_dir(game_dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let excess = dirs.len().saturating_sub(KEEP_PER_GAME.saturating_sub(1));
    for d in dirs.into_iter().take(excess) {
        if !live.contains(&d) {
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// A fresh `sessions/<slug>/<ts>/` under the log root.
fn new_session_dir(s: &Services, slug: &str) -> Result<PathBuf, CoreError> {
    let game_dir = s.root.logs.join("sessions").join(slug);
    let live: Vec<PathBuf> = journal(s)
        .list()
        .unwrap_or_default()
        .into_iter()
        .filter(SessionRecord::is_live)
        .map(|r| r.dir.as_path().to_path_buf())
        .collect();
    prune_sessions(&game_dir, &live);
    let ms = wtm_supervisor::os::now_micros() / 1000;
    for n in 0..1000u32 {
        let d = game_dir.join(format!("{ms:013}-{n:03}"));
        match std::fs::create_dir_all(&game_dir).and_then(|()| std::fs::create_dir(&d)) {
            Ok(()) => return Ok(d),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(CoreError::internal(format!("mkdir {}: {e}", d.display())));
            }
        }
    }
    Err(CoreError::internal("no free session dir name"))
}

/// A planned launch whose prefix is ready (see the module docs): the Steam gate (§7.4 step 4;
/// `SteamNotReady` ends it there), then [`start_spawn`]. The tests' steps start their plans here.
#[cfg(test)]
pub(crate) async fn start_planned(
    s: &Services,
    req: &LaunchRequest,
    plan: &LaunchPlan,
) -> Result<SessionId, CoreError> {
    if let Some(id) = steam::gate(s, req, plan, &GatePolicy::default(), None).await? {
        return Ok(id);
    }
    // The tests' plans have no prefix op to reconcile: the plan started is the plan as planned.
    let recorded = Recorded {
        plan: Some(plan),
        ..Recorded::default()
    };
    start_spawn_with(s, req, plan, recorded).await
}

/// The session dir, `LaunchModelDriver::start`, the journaled session, and the `run --timeout`
/// stop.
#[allow(dead_code)] // WP-4.1's canary probe starts its plan here (`learned::probe_game`)
pub(crate) async fn start_spawn(
    s: &Services,
    req: &LaunchRequest,
    plan: &LaunchPlan,
) -> Result<SessionId, CoreError> {
    start_spawn_with(s, req, plan, Recorded::default()).await
}

/// What a session dir records of its planning beside the supervisor's files (M4 contracts A12).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Recorded<'a> {
    /// The plan as planned, prefix ops included: the plan the supervisor starts has them cleared
    /// (step 4 applied them), and `replay` and `SessionView.native_feel` need them.
    pub(crate) plan: Option<&'a LaunchPlan>,
    /// The inputs it was planned from.
    pub(crate) inputs: Option<&'a wtm_model::PlanInputs>,
    /// The session is an attempt of the self-healing loop.
    pub(crate) attempt: Option<AttemptMark<'a>>,
}

/// What marks a session as an attempt of the self-healing loop in its dir: its index
/// (`attempt.txt`; the supervisor puts it in `outcome.json`'s `attempt`) and, past the first, the
/// Play's id (`play.txt`: the first attempt's session), so another process finds the loop from
/// any attempt's id ([`session_stop`], [`session_wait`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct AttemptMark<'a> {
    pub(crate) index: u8,
    pub(crate) play: Option<&'a SessionId>,
}

/// In an attempt's dir past the first: the Play's id.
const PLAY_FILE: &str = "play.txt";
/// In the Play's dir (its first attempt's): a stop from another process ends the loop.
const LOOP_STOP_FILE: &str = "loop-stop";
/// In the Play's dir: the loop has ended (no attempt follows).
const LOOP_DONE_FILE: &str = "loop-done";
/// Beside `plan.json`: it is the plan as planned, prefix ops included (R5). A `plan.json` without
/// it is a started plan with its ops cleared (a session from before WP-4.2, or a failed
/// rewrite), whose native-feel values cannot be read.
const PLANNED_FILE: &str = "plan.planned";

/// Writes an attempt's markers (best effort: a launch never fails on them).
pub(crate) fn write_attempt_marks(dir: &Path, mark: AttemptMark<'_>) {
    if let Err(e) = wtm_supervisor::journal::write_attempt(dir, mark.index) {
        tracing::warn!(dir = %dir.display(), error = %e, "the attempt marker not written");
    }
    if let Some(play) = mark.play
        && let Err(e) =
            wtm_supervisor::journal::write_durable(&dir.join(PLAY_FILE), play.as_str().as_bytes())
    {
        tracing::warn!(dir = %dir.display(), error = %e, "the play marker not written");
    }
}

/// Marks a session dir's `plan.json` as the plan as planned ([`PLANNED_FILE`]).
pub(crate) fn mark_planned(dir: &Path) {
    if let Err(e) = std::fs::write(dir.join(PLANNED_FILE), b"") {
        tracing::warn!(dir = %dir.display(), error = %e, "the planned-plan marker not written");
    }
}

/// `RecordedInputs::FILE` beside `plan.json`, verbatim (A12: `PlanInputs` holds no token and no
/// account name, and a redacted copy would never replay), checked by reading it back: its
/// `inputs_hash` must be the plan's, or the file is removed (a launch never fails on it).
pub(crate) fn write_recorded_inputs(
    dir: &Path,
    inputs: &wtm_model::PlanInputs,
    plan: &LaunchPlan,
) -> Result<(), CoreError> {
    let path = dir.join(wtm_model::RecordedInputs::FILE);
    let rec = wtm_model::RecordedInputs {
        schema: wtm_model::RecordedInputs::SCHEMA,
        inputs: inputs.clone(),
    };
    let json = serde_json::to_vec_pretty(&rec).map_err(|e| CoreError::internal(e.to_string()))?;
    std::fs::write(&path, json)
        .map_err(|e| CoreError::internal(format!("write {}: {e}", path.display())))?;
    let back: wtm_model::RecordedInputs = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| CoreError::internal(format!("{} does not read back", path.display())))?;
    let hash = wtm_plan::inputs_hash(&back.inputs);
    if hash != plan.provenance.inputs_hash {
        let _ = std::fs::remove_file(&path);
        return Err(CoreError::integrity(format!(
            "{} hashes to {}, the plan says {}",
            path.display(),
            hash,
            plan.provenance.inputs_hash
        )));
    }
    Ok(())
}

/// `plan.json` with the plan as planned (written over the supervisor's copy, after the start, by
/// rename).
fn write_planned(dir: &Path, plan: &LaunchPlan) -> Result<(), CoreError> {
    let json = serde_json::to_vec_pretty(plan).map_err(|e| CoreError::internal(e.to_string()))?;
    let tmp = dir.join("plan.json.tmp");
    std::fs::write(&tmp, json)
        .and_then(|()| std::fs::rename(&tmp, dir.join("plan.json")))
        .map_err(|e| CoreError::internal(format!("write {}: {e}", dir.display())))
}

/// [`start_spawn`] with what the session dir records of the planning ([`Recorded`]).
pub(crate) async fn start_spawn_with(
    s: &Services,
    req: &LaunchRequest,
    plan: &LaunchPlan,
    recorded: Recorded<'_>,
) -> Result<SessionId, CoreError> {
    let driver = s.launch_driver()?;
    let dir = new_session_dir(s, &slug(req, plan))?;
    if let Some(inputs) = recorded.inputs
        && let Err(e) = write_recorded_inputs(&dir, inputs, recorded.plan.unwrap_or(plan))
    {
        tracing::warn!(dir = %dir.display(), error = %e, "inputs.json not recorded");
    }
    if let Some(mark) = recorded.attempt {
        write_attempt_marks(&dir, mark);
    }
    // `target.txt` gives `exe=` and is what lets [`report`] echo the program's lines, so a
    // `run --exe` session that cannot write it does not start (it would report no program lines,
    // and a canary no verdict).
    if let PlanTarget::Exe(path) = &req.target {
        let marker = dir.join("target.txt");
        if let Err(e) = std::fs::write(&marker, path) {
            // Best effort: the dir is this call's, still empty but for a partial marker.
            let _ = std::fs::remove_file(&marker);
            let _ = std::fs::remove_dir(&dir);
            return Err(CoreError::internal(format!(
                "write {}: {e}",
                marker.display()
            )));
        }
    }
    // A loop attempt's `Exited` waits for its turn ([`LoopAttemptSink`]); every other session's
    // events go straight to the bus.
    let held = recorded
        .attempt
        .is_some()
        .then(|| LoopAttemptSink::new(s.bus.clone()));
    let events: Arc<dyn EventSink> = match &held {
        Some(h) => h.clone(),
        None => s.bus.clone(),
    };
    let io = SessionIo {
        dir: UnixPath::new(&dir).map_err(|e| CoreError::internal(e.to_string()))?,
        events,
        cancel: CancellationToken::new(),
    };
    if let Err(e) = driver.start(plan, &io).await {
        failed_start_ends(s).await;
        return Err(e);
    }
    // From here the session runs. A loop attempt whose start still fails below is one no turn
    // will run for: its `Exited` is let through at once.
    let open_held = || {
        if let Some(h) = &held {
            h.open();
        }
    };
    if let Some(planned) = recorded.plan {
        match if planned == plan {
            Ok(())
        } else {
            write_planned(&dir, planned)
        } {
            Ok(()) => mark_planned(&dir),
            Err(e) => {
                tracing::warn!(dir = %dir.display(), error = %e, "plan.json keeps the started plan")
            }
        }
    }
    let rec = match journal(s).by_dir(&dir).map_err(journal_err).and_then(|r| {
        r.ok_or_else(|| {
            CoreError::internal(format!(
                "the supervisor journaled no session for {}",
                dir.display()
            ))
        })
    }) {
        Ok(rec) => rec,
        Err(e) => {
            open_held();
            return Err(e);
        }
    };
    if let Some(secs) = req.timeout_s {
        let pp = match s.prefix_processes() {
            Ok(pp) => pp,
            Err(e) => {
                open_held();
                return Err(e);
            }
        };
        let j = journal(s);
        let id = rec.id.clone();
        let prefix = rec.prefix.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(u64::from(secs))).await;
            if j.get(&id).ok().flatten().is_some_and(|r| r.is_live()) {
                let _ = ladder(&*pp, &j, &prefix, &id, StopModeDto::Graceful).await;
            }
        });
    }
    if let Some(h) = held {
        attempt_sinks()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(rec.id.clone(), h);
    }
    Ok(rec.id)
}

/// The end edge of a start that failed (M4 contracts C9; contract-changes "M4: WP-4.10" R10). A
/// launch that fails after `Starting` sends no `Exited` (no outcome fits a session that never
/// ran), and the supervisor has removed its journal row by the time `start` returns. So when no
/// GUI session is live now, the downloads its `Starting` paused resume here at once, not at the
/// storage watcher's next count. With a game still running it tells storage nothing: an end edge
/// never pauses, and the last game's end resumes them.
async fn failed_start_ends(s: &Services) {
    let j = journal(s);
    let none = tokio::task::spawn_blocking(move || live_gui_sessions(&j).is_empty())
        .await
        .unwrap_or(false);
    if none {
        super::storage::sessions_changed(s, 0).await;
    }
}

/// How long [`ladder`] waits for the journal to show the end of a session whose stop rung was
/// refused, before it returns the refusal. It guards against any `PrefixProcesses` host that
/// refuses a stop while the session ends. It was sized for `wtm-supervisor`'s window from
/// dropping a drained session to its journal write (the dev Wine lock's release in between),
/// which that supervisor no longer refuses: a stop there finds the session in
/// `Inner::finishing` and answers `Ok` (M4 follow-up supervisor-drop-journal-window). Taking
/// the wait out waits on Q9's real-Wine run without it.
const ENDING_GRACE: Duration = Duration::from_secs(5);

/// Whether a journaled session has ended (or vanished from the journal).
fn ended(j: &FileJournal, id: &SessionId) -> bool {
    j.get(id).ok().flatten().is_none_or(|r| !r.is_live())
}

/// The stop ladder (§7.5) over `PrefixProcesses::stop`: from the graceful rung (WM_CLOSE, 5 s;
/// SIGTERM, 3 s; kill) or straight to kill (`--force`), until the journal shows it ended.
///
/// Each rung's time is counted from the rung's start (WP-4.2 task 11): the supervisor's own rung
/// already waits for the processes (`stop_graceful`, 5 s, for a session it watches), so the
/// ladder waits only what is left of the rung's time for the journal, not the whole time again
/// (5 + 5 s before SIGTERM). A session another process watches gets a stop request, which returns
/// at once, so its rung's whole time is spent here.
async fn ladder(
    pp: &dyn wtm_model::PrefixProcesses,
    j: &FileJournal,
    prefix: &PrefixId,
    id: &SessionId,
    mode: StopModeDto,
) -> Result<(), CoreError> {
    let rungs: &[(StopMode, Duration)] = match mode {
        StopModeDto::Graceful => &[
            (StopMode::Graceful, Duration::from_secs(5)),
            (StopMode::Terminate, Duration::from_secs(3)),
            (StopMode::Kill, Duration::from_secs(10)),
        ],
        StopModeDto::Force => &[(StopMode::Kill, Duration::from_secs(10))],
    };
    for (rung, wait) in rungs {
        if ended(j, id) {
            return Ok(());
        }
        let start = std::time::Instant::now();
        if let Err(e) = pp
            .stop(
                prefix,
                StopTarget::Session {
                    session: id.clone(),
                },
                *rung,
            )
            .await
        {
            // The session may be ending under this rung, and a host may refuse a stop then.
            // (`wtm-supervisor` answered `Busy`, "runs with no process watching it", between its
            // drain dropping the session and journaling its exit; it answers `Ok` there now,
            // `Inner::finishing`.) The stop has done its job if the journal shows the end soon
            // after.
            let refused = std::time::Instant::now();
            while refused.elapsed() < ENDING_GRACE {
                if ended(j, id) {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            return Err(e);
        }
        // A stopped session is classified, drained and journaled shortly after its processes
        // are gone; the next rung runs only if it is still live after this one's time.
        while start.elapsed() < *wait {
            if ended(j, id) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    Ok(())
}

pub(crate) async fn game_play(
    s: &Services,
    id: GameId,
    o: crate::api::PlayOptions,
) -> Result<SessionIdDto, CoreError> {
    let req = LaunchRequest {
        target: PlanTarget::Game(id),
        prefix: None,
        renderer: o.renderer,
        diagnostics: o.diagnostics,
        args: o.args,
        timeout_s: None,
    };
    concurrency(s, &req).await?;
    let session = play(s, req).await?;
    Ok(SessionIdDto { session })
}

pub(crate) async fn run(s: &Services, r: RunRequest) -> Result<SessionIdDto, CoreError> {
    let req = LaunchRequest {
        target: r.target,
        prefix: r.prefix,
        renderer: r.renderer,
        diagnostics: r.diagnostics,
        args: r.args,
        timeout_s: r.timeout_s,
    };
    concurrency(s, &req).await?;
    let session = play(s, req).await?;
    Ok(SessionIdDto { session })
}

/// A launch: a library game through the self-healing loop ([`play_loop`]), a program (`--exe`)
/// as one attempt.
async fn play(s: &Services, req: LaunchRequest) -> Result<SessionId, CoreError> {
    match &req.target {
        PlanTarget::Game(_) => play_loop(&ProductLoop::new(s), req).await,
        PlanTarget::Exe(_) => compose(&ProductSteps::new(s), &req).await,
    }
}

// ------------------------------------------------------------------------------------------------
// The self-healing loop (ARCHITECTURE §10.5, §10.6; M4 contracts C2, A8, E8; WP-4.2 task 1)

/// One started attempt of a Play.
#[derive(Debug, Clone)]
pub(crate) struct Attempted {
    pub(crate) session: SessionId,
    pub(crate) plan: LaunchPlan,
    /// The learned context (`library::launch_attempt`): what `learned::after_attempt` records
    /// against.
    pub(crate) learn: Option<wtm_plan::LearnContext>,
    pub(crate) api: Option<wtm_model::GfxApi>,
    /// The cursor the plan was made with.
    pub(crate) cursor: wtm_model::FallbackCursor,
}

/// The two sides of the loop: an attempt's start, and the turn after it ended. The product
/// implements them with the composer's steps, `library::launch_attempt` and
/// `learned::after_attempt` ([`ProductLoop`]); tests implement them over fake Wine.
#[async_trait]
pub(crate) trait LoopSteps: Send + Sync + 'static {
    fn services(&self) -> &Services;
    /// Starts attempt `index` (0-based) at `cursor`; `play`: the Play's id (the first attempt's
    /// session), for the attempts after the first.
    async fn start(
        &self,
        req: &LaunchRequest,
        cursor: wtm_model::FallbackCursor,
        index: u8,
        play: Option<&SessionId>,
    ) -> Result<Attempted, CoreError>;
    /// What follows an ended attempt; `windowed`: it had a window; `win_recorded`:
    /// [`LoopSteps::running_win`] recorded its win while it ran. It may record the verdict in the
    /// learned store (sqlite): the loop calls it off the async workers (`spawn_blocking`).
    fn after(
        &self,
        a: &Attempted,
        record: &OutcomeRecord,
        windowed: bool,
        win_recorded: bool,
    ) -> Result<wtm_plan::LoopStep, CoreError>;
    /// The attempt is a win while it still runs (its first window plus 120 s, §10.5): record it
    /// now, so a crash afterwards does not undo it; whether it was recorded. Off the async
    /// workers too.
    fn running_win(&self, a: &Attempted) -> Result<bool, CoreError>;
    /// A first window plus this long alive is a win while the attempt runs (§10.5,
    /// `wtm_plan::SuccessRule::alive_with_window`, 120 s).
    fn running_win_after(&self) -> Duration {
        wtm_plan::SuccessRule::default()
            .alive_with_window
            .as_duration()
    }
}

/// Waits for an attempt's outcome; at its first window plus [`LoopSteps::running_win_after`], while it still
/// runs, the steps record its win once ([`LoopSteps::running_win`]). The record, the outcome and
/// whether the win was recorded.
async fn wait_attempt<L: LoopSteps + Clone>(
    steps: &L,
    a: &Attempted,
) -> Result<(SessionRecord, OutcomeRecord, bool), CoreError> {
    let s = steps.services();
    let wait = wait_record(s, &a.session);
    tokio::pin!(wait);
    let (mut looked, mut recorded) = (false, false);
    loop {
        tokio::select! {
            r = &mut wait => {
                let (rec, o) = r?;
                return Ok((rec, o, recorded));
            }
            () = tokio::time::sleep(Duration::from_millis(500)), if !looked => {
                let window = journal(s)
                    .get(&a.session)
                    .ok()
                    .flatten()
                    .filter(SessionRecord::is_live)
                    .and_then(|r| r.first_window_at_us);
                let due = window.is_some_and(|at| {
                    wtm_supervisor::os::now_micros().saturating_sub(at)
                        >= u64::try_from(steps.running_win_after().as_micros()).unwrap_or(u64::MAX)
                });
                if due {
                    looked = true;
                    let (st, at) = (steps.clone(), a.clone());
                    match tokio::task::spawn_blocking(move || st.running_win(&at)).await {
                        Ok(Ok(r)) => recorded = r,
                        Ok(Err(e)) => {
                            tracing::warn!(session = %a.session, error = %e, "the running win was not recorded");
                        }
                        Err(e) => {
                            tracing::warn!(session = %a.session, error = %e, "the running win did not run");
                        }
                    }
                }
            }
        }
    }
}

/// More attempts than this end the loop whatever the steps say (the cursor's own bound is 3,
/// `FallbackCursor::MAX_ATTEMPTS`, §10.5: the loop never spins).
const MAX_ATTEMPTS: u8 = 4;

/// A Play's loop as this process runs it.
#[derive(Debug, Clone, Default)]
struct LoopState {
    /// The attempts' sessions, in order: the first is the Play's id.
    sessions: Vec<SessionId>,
    /// One per ended attempt.
    attempts: Vec<crate::api::AttemptView>,
    /// A stop of any attempt stops the loop: no further attempt starts.
    stopped: bool,
    done: bool,
}

struct PlayLoop {
    state: tokio::sync::watch::Sender<LoopState>,
}

impl PlayLoop {
    fn snapshot(&self) -> LoopState {
        self.state.borrow().clone()
    }

    fn update(&self, f: impl FnOnce(&mut LoopState)) {
        self.state.send_modify(f);
    }

    /// The loop's state once it has ended.
    async fn done(&self) -> LoopState {
        let mut rx = self.state.subscribe();
        loop {
            let st = rx.borrow().clone();
            if st.done {
                return st;
            }
            if rx.changed().await.is_err() {
                return self.snapshot();
            }
        }
    }
}

/// The loops this process runs, by every attempt's session id (contracts E8: `session_wait` and
/// `sessions stop` take any attempt's id and act on the loop). Ended loops stay for the waits
/// that come after (a few bytes each; a CLI ends with its run, the app keeps the Plays of its
/// life). Another process finds a loop through the attempts' markers instead ([`AttemptMark`],
/// [`foreign_loop`]).
fn loops() -> &'static std::sync::Mutex<std::collections::BTreeMap<SessionId, Arc<PlayLoop>>> {
    static LOOPS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<SessionId, Arc<PlayLoop>>>,
    > = std::sync::OnceLock::new();
    LOOPS.get_or_init(Default::default)
}

/// The events of one loop attempt (finding 18): everything passes at once except its
/// `SessionEvent::Exited`, which waits until the loop's turn for the attempt has run
/// ([`release_exit`]), so that turn's `FallbackAdvanced` comes first and the app can tell a
/// crash the loop recovers from (§7.6: a toast) from a final one (a notification).
/// `State{Exited}` and the journal are not held.
struct LoopAttemptSink {
    inner: Arc<dyn EventSink>,
    /// Whether the attempt's turn has run (or none will), and the `Exited` held until then.
    gate: std::sync::Mutex<(bool, Option<CoreEvent>)>,
}

impl LoopAttemptSink {
    fn new(inner: Arc<dyn EventSink>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            gate: std::sync::Mutex::new((false, None)),
        })
    }

    /// Publishes the held `Exited`, if any, and lets the next one through.
    fn open(&self) {
        let held = {
            let mut g = self.gate.lock().unwrap_or_else(|p| p.into_inner());
            g.0 = true;
            g.1.take()
        };
        // After the guard is gone: a sink never emits under its lock.
        if let Some(e) = held {
            self.inner.emit(e);
        }
    }
}

impl EventSink for LoopAttemptSink {
    fn emit(&self, event: CoreEvent) {
        if matches!(event, CoreEvent::Session(SessionEvent::Exited { .. })) {
            let mut g = self.gate.lock().unwrap_or_else(|p| p.into_inner());
            if !g.0 {
                g.1 = Some(event);
                return;
            }
        }
        self.inner.emit(event);
    }
}

/// The started loop attempts whose turn has not run yet, by session id ([`start_spawn_with`]
/// fills it, [`release_exit`] empties it).
fn attempt_sinks()
-> &'static std::sync::Mutex<std::collections::BTreeMap<SessionId, Arc<LoopAttemptSink>>> {
    static SINKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<SessionId, Arc<LoopAttemptSink>>>,
    > = std::sync::OnceLock::new();
    SINKS.get_or_init(Default::default)
}

/// The loop is done with attempt `id` (its turn ran, or it lost the attempt): its `Exited` is
/// published now, or as it comes.
fn release_exit(id: &SessionId) {
    let sink = attempt_sinks()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(id);
    if let Some(sink) = sink {
        sink.open();
    }
}

fn loop_of(id: &SessionId) -> Option<Arc<PlayLoop>> {
    loops()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(id)
        .cloned()
}

fn register_attempt(l: &Arc<PlayLoop>, id: &SessionId) {
    l.update(|st| st.sessions.push(id.clone()));
    loops()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(id.clone(), l.clone());
}

/// The loops of this process between two attempts: not ended, not stopped, and no attempt live
/// in the journal (the last one has ended and the next is still being started: shim, plan,
/// probe, gate, prefix). Each holds the game's GUI slot as its last attempt's record, so
/// [`concurrency`] asks before a second Play starts a loop of its own.
fn loops_between_attempts(j: &FileJournal) -> Vec<SessionRecord> {
    let ls: Vec<Arc<PlayLoop>> = {
        let map = loops().lock().unwrap_or_else(|p| p.into_inner());
        let mut v: Vec<Arc<PlayLoop>> = Vec::new();
        for l in map.values() {
            if !v.iter().any(|x| Arc::ptr_eq(x, l)) {
                v.push(l.clone());
            }
        }
        v
    };
    ls.iter()
        .filter_map(|l| {
            let st = l.snapshot();
            if st.done || st.stopped {
                return None;
            }
            let rec = j.get(st.sessions.last()?).ok().flatten()?;
            (!rec.is_live()).then_some(rec)
        })
        .collect()
}

/// Starts a Play's first attempt and runs the loop after it in the background: each attempt is
/// its own session; when it ends, `after` says what follows. `Next`/`RetryWithAvx` start the
/// next attempt with the step's cursor (the step's `FallbackAdvanced` and learned verdict are
/// `after`'s), `RerouteToSteam` records the learned route to the Steam prefix
/// (`steam::reroute_after_drm`; the next Play takes it), anything else ends the loop, and so does
/// an attempt the user stopped (from this process or another). Returns the first attempt's
/// session (contracts E8).
pub(crate) async fn play_loop<L: LoopSteps + Clone>(
    steps: &L,
    req: LaunchRequest,
) -> Result<SessionId, CoreError> {
    let first = steps
        .start(&req, wtm_model::FallbackCursor::default(), 0, None)
        .await?;
    let id = first.session.clone();
    let (state, _) = tokio::sync::watch::channel(LoopState::default());
    let l = Arc::new(PlayLoop { state });
    register_attempt(&l, &id);
    let steps = steps.clone();
    tokio::spawn(async move { drive(&steps, req, first, l).await });
    Ok(id)
}

/// The Play's dir (its first attempt's session dir), where another process leaves a stop and the
/// loop marks its end.
fn play_dir(s: &Services, play: &SessionId) -> Option<PathBuf> {
    journal(s)
        .get(play)
        .ok()
        .flatten()
        .map(|r| r.dir.as_path().to_path_buf())
}

/// The loop after the first attempt (see [`play_loop`]).
async fn drive<L: LoopSteps + Clone>(
    steps: &L,
    req: LaunchRequest,
    first: Attempted,
    l: Arc<PlayLoop>,
) {
    let s = steps.services();
    let play = first.session.clone();
    let dir = play_dir(s, &play);
    let stopped = |l: &PlayLoop| {
        l.snapshot().stopped
            || dir
                .as_ref()
                .is_some_and(|d| d.join(LOOP_STOP_FILE).exists())
    };
    let mut cur = first;
    let mut index: u8 = 0;
    loop {
        let (rec, o, win_recorded) = match wait_attempt(steps, &cur).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(session = %cur.session, error = %e, "the loop lost its attempt");
                release_exit(&cur.session);
                break;
            }
        };
        // An attempt without a renderer (a plan with no chain) is no renderer attempt to list.
        if let Some(renderer) = o
            .renderer
            .clone()
            .or_else(|| cur.plan.chosen_choice().map(|c| c.renderer.clone()))
        {
            l.update(|st| {
                st.attempts.push(crate::api::AttemptView {
                    renderer,
                    outcome: o.outcome.clone(),
                    at: crate::crash::utc_stamp(rec.ended_at_us.unwrap_or_default() / 1000, true),
                })
            });
        }
        // The turn may write the learned store: off the async workers.
        let (st, a, rec_o, windowed) = (
            steps.clone(),
            cur.clone(),
            o.clone(),
            rec.first_window_at_us.is_some(),
        );
        let turn =
            tokio::task::spawn_blocking(move || st.after(&a, &rec_o, windowed, win_recorded)).await;
        // The turn has run (its `FallbackAdvanced` is out): the attempt's `Exited` follows.
        release_exit(&cur.session);
        let step = match turn {
            Ok(Ok(step)) => step,
            Ok(Err(e)) => {
                tracing::warn!(session = %cur.session, error = %e, "the loop's turn failed");
                break;
            }
            Err(e) => {
                tracing::warn!(session = %cur.session, error = %e, "the loop's turn did not run");
                break;
            }
        };
        // A stop of the attempt, from here or from another process (whose stop reaches the
        // attempt, not this loop), ends the loop.
        if o.outcome == Outcome::StoppedByUser || stopped(&l) {
            break;
        }
        let cursor = match step.advance {
            wtm_model::Advance::Next { .. } | wtm_model::Advance::RetryWithAvx => step.cursor,
            wtm_model::Advance::RerouteToSteam => {
                if let Err(e) = steam::reroute_after_drm(s, &req).await {
                    tracing::warn!(session = %cur.session, error = %e, "reroute to the Steam prefix");
                }
                break;
            }
            wtm_model::Advance::Keep | wtm_model::Advance::Exhausted => break,
        };
        index += 1;
        if index >= MAX_ATTEMPTS {
            break;
        }
        match steps.start(&req, cursor, index, Some(&play)).await {
            Ok(next) => {
                register_attempt(&l, &next.session);
                if stopped(&l) {
                    // A stop came while it started: it goes too.
                    let _ = session_stop(s, next.session.clone(), StopModeDto::Graceful).await;
                }
                cur = next;
            }
            Err(e) => {
                tracing::warn!(session = %cur.session, error = %e, "the next attempt did not start");
                s.bus.emit(CoreEvent::Notice(wtm_model::Notice {
                    level: wtm_model::NoticeLevel::Warning,
                    code: wtm_model::NoticeCode::NeedsAttention,
                    message: format!("The next renderer could not start: {}", e.message),
                }));
                break;
            }
        }
    }
    if let Some(d) = &dir
        && let Err(e) = std::fs::write(d.join(LOOP_DONE_FILE), b"")
    {
        tracing::warn!(dir = %d.display(), error = %e, "the loop's end marker not written");
    }
    l.update(|st| st.done = true);
}

/// A loop another process runs, as its attempts' markers show it: the Play's id, its dir and its
/// attempts in the journal, oldest first.
struct ForeignLoop {
    dir: PathBuf,
    owner: wtm_supervisor::journal::Owner,
    attempts: Vec<SessionRecord>,
}

impl ForeignLoop {
    /// The live attempt, if one runs.
    fn live(&self) -> Option<&SessionRecord> {
        self.attempts.iter().rev().find(|r| r.is_live())
    }

    /// Whether no attempt can follow: the loop marked its end, or its process is gone.
    fn over(&self) -> bool {
        self.dir.join(LOOP_DONE_FILE).exists() || !owner_alive(&self.owner)
    }
}

/// Whether a journal owner (a wintomac process) still runs.
fn owner_alive(o: &wtm_supervisor::journal::Owner) -> bool {
    match SystemOs.process(o.pid) {
        Ok(Some(p)) => !p.zombie && same_start(p.start_time, o.start_time),
        Ok(None) => false,
        Err(_) => true,
    }
}

/// The loop `id` is an attempt of, when another process runs it (blocking: journal reads).
/// `None` for a session outside the loop (no `attempt.txt`: `run --exe`, a canary, an older
/// build's).
fn foreign_loop(j: &FileJournal, id: &SessionId) -> Result<Option<ForeignLoop>, CoreError> {
    let Some(rec) = j.get(id).map_err(journal_err)? else {
        return Ok(None);
    };
    let dir = rec.dir.as_path();
    if wtm_supervisor::journal::read_attempt(dir).is_none() {
        return Ok(None);
    }
    let play_of = |d: &Path| {
        std::fs::read_to_string(d.join(PLAY_FILE))
            .ok()
            .and_then(|t| SessionId::new(t.trim()).ok())
    };
    let play = play_of(dir).unwrap_or_else(|| rec.id.clone());
    let Some(first) = j.get(&play).map_err(journal_err)? else {
        return Ok(None);
    };
    let mut attempts: Vec<SessionRecord> = j
        .list()
        .map_err(journal_err)?
        .into_iter()
        .filter(|r| r.id == play || play_of(r.dir.as_path()).as_ref() == Some(&play))
        .collect();
    attempts.sort_by_key(|r| {
        (
            wtm_supervisor::journal::read_attempt(r.dir.as_path()).unwrap_or(0),
            r.started_at_us,
        )
    });
    Ok(Some(ForeignLoop {
        dir: first.dir.as_path().to_path_buf(),
        owner: first.owner,
        attempts,
    }))
}

/// The product's loop steps: the composer's steps (the production shims and Steam gate unless a
/// test gives its own).
#[derive(Clone)]
pub(crate) struct ProductLoop {
    pub(crate) s: Services,
    pub(crate) shims: ShimWriter,
    pub(crate) gate: GatePolicy,
}

impl ProductLoop {
    pub(crate) fn new(s: &Services) -> ProductLoop {
        let p = ProductSteps::new(s);
        ProductLoop {
            s: s.clone(),
            shims: p.shims,
            gate: p.gate,
        }
    }

    fn steps(&self) -> ProductSteps<'_> {
        ProductSteps {
            s: &self.s,
            shims: self.shims.clone(),
            gate: self.gate,
        }
    }
}

#[async_trait]
impl LoopSteps for ProductLoop {
    fn services(&self) -> &Services {
        &self.s
    }

    async fn start(
        &self,
        req: &LaunchRequest,
        cursor: wtm_model::FallbackCursor,
        index: u8,
        play: Option<&SessionId>,
    ) -> Result<Attempted, CoreError> {
        let mark = AttemptMark { index, play };
        match start_attempt(&self.steps(), req, cursor.clone(), mark).await {
            // A8: the route's runtime is installable but not installed: install it, then plan
            // again (once).
            Err(e) if let Some(rt) = runtime_not_installed(&e) => {
                let cx = JobCx::new(
                    CancellationToken::new(),
                    ProgressSink::null(),
                    self.s.bus.clone(),
                );
                super::prefix::ensure_runtime(&self.s, &rt, &cx).await?;
                start_attempt(&self.steps(), req, cursor, mark).await
            }
            r => r,
        }
    }

    fn after(
        &self,
        a: &Attempted,
        record: &OutcomeRecord,
        windowed: bool,
        win_recorded: bool,
    ) -> Result<wtm_plan::LoopStep, CoreError> {
        // A Steam title whose session ended in a third-party launcher's hands keeps that
        // launcher as its `needs-launcher:<id>` flag (WP-4.6 request 3, wired by Core at its
        // merge). Off the async workers already (the loop's `spawn_blocking`); best effort.
        if let Some(appid) = record.game.as_ref().and_then(GameId::steam_appid)
            && let Err(e) = super::steam::manage::record_launcher_outcome(
                &self.s.root.data,
                appid,
                &record.outcome,
            )
        {
            tracing::warn!(appid, error = %e, "the launcher outcome was not recorded");
        }
        super::learned::after_attempt(
            &self.s,
            &super::learned::Finished {
                plan: &a.plan,
                cursor: &a.cursor,
                record,
                windowed,
                learn: a.learn.as_ref(),
                api: a.api,
                win_recorded,
            },
        )
    }

    fn running_win(&self, a: &Attempted) -> Result<bool, CoreError> {
        match &a.learn {
            Some(learn) => super::learned::record_running_win(&self.s, &a.plan, learn),
            None => Ok(false),
        }
    }
}

/// The artifact of a `PlanError::RuntimeNotInstalled` behind `e` (A8).
fn runtime_not_installed(e: &CoreError) -> Option<wtm_model::ArtifactId> {
    let mut next: Option<&(dyn std::error::Error + 'static)> = e
        .source
        .as_deref()
        .map(|s| s as &(dyn std::error::Error + 'static));
    while let Some(err) = next {
        if let Some(wtm_model::PlanError::RuntimeNotInstalled(id)) =
            err.downcast_ref::<wtm_model::PlanError>()
        {
            return Some(id.clone());
        }
        if let Some(wtm_plan::Error::Plan(wtm_model::PlanError::RuntimeNotInstalled(id))) =
            err.downcast_ref::<wtm_plan::Error>()
        {
            return Some(id.clone());
        }
        next = err.source();
    }
    None
}

/// Names each renderer a `PlanError::NoViableRenderer` behind `e` rejected, and why, in the
/// error's detail (`renderer=reason`, the values `plan` prints as `rejected[i].*`): the CLI
/// prints it as `wintomac: detail:` and the app's failure panel and "Copy diagnostics" carry it.
/// Any other error, one with no rejections (an exhausted cursor can carry an empty or partial
/// list, `wtm-plan`'s planner), and one that already has a detail pass unchanged. Kind, message
/// and source are kept, so [`runtime_not_installed`] still sees through it (A8).
fn with_rejections(e: CoreError) -> CoreError {
    if e.detail.is_some() {
        return e;
    }
    let mut detail = None;
    let mut next: Option<&(dyn std::error::Error + 'static)> = e
        .source
        .as_deref()
        .map(|s| s as &(dyn std::error::Error + 'static));
    while let Some(err) = next {
        let rejected = match err.downcast_ref::<wtm_model::PlanError>() {
            Some(wtm_model::PlanError::NoViableRenderer { rejected, .. }) => Some(rejected),
            _ => match err.downcast_ref::<wtm_plan::Error>() {
                Some(wtm_plan::Error::Plan(wtm_model::PlanError::NoViableRenderer {
                    rejected,
                    ..
                })) => Some(rejected),
                _ => None,
            },
        };
        if let Some(rejected) = rejected {
            if !rejected.is_empty() {
                let list: Vec<String> = rejected
                    .iter()
                    .map(|r| format!("{}={}", r.renderer.as_str(), r.reason.key()))
                    .collect();
                detail = Some(format!("rejected: {}", list.join(", ")));
            }
            break;
        }
        next = err.source();
    }
    match detail {
        Some(d) => e.with_detail(d),
        None => e,
    }
}

/// One attempt through the composer's steps: the shim, the plan at `cursor`
/// (`library::launch_attempt`), the canary probe it still owes (§10.6, [`run_probe`]; planned
/// again, once, after a probe that ran), and the start with the attempt's markers.
async fn start_attempt(
    steps: &ProductSteps<'_>,
    req: &LaunchRequest,
    cursor: wtm_model::FallbackCursor,
    mark: AttemptMark<'_>,
) -> Result<Attempted, CoreError> {
    let s = steps.s;
    let shim = steps.ensure_shim(req).await?;
    let shim_ref = shim.as_ref().map(|e| e.shim.clone());
    let attempt = |shim_ref: Option<ShimRef>, cursor: wtm_model::FallbackCursor| {
        super::library::launch_attempt(
            s,
            req.target.clone(),
            req.renderer.clone(),
            req.args.clone(),
            shim_ref,
            req.options(),
            cursor,
        )
    };
    // `--prefix` naming another prefix is refused before the probe, which makes the game's prefix
    // when it never ran and records a verdict, so a refused launch leaves nothing behind; and
    // again after a probe's re-plan.
    let other_prefix = |plan: &LaunchPlan| match &req.prefix {
        Some(p) if *p != plan.prefix => Err(CoreError::unsupported(format!(
            "running in another prefix ({p}) than the planned one ({}) is not supported yet",
            plan.prefix
        ))),
        _ => Ok(()),
    };
    let mut a = attempt(shim_ref.clone(), cursor.clone())
        .await
        .map_err(with_rejections)?;
    other_prefix(&a.plan)?;
    if let (Some(case), PlanTarget::Game(game)) = (a.probe.take(), &req.target) {
        match run_probe(s, req, case, &a.plan.prefix).await {
            Ok(r) => {
                tracing::info!(game = %game, passed = r.passed, canary = %r.canary, "canary probe before the launch");
                a = attempt(shim_ref, cursor.clone())
                    .await
                    .map_err(with_rejections)?;
                other_prefix(&a.plan)?;
            }
            // A probe that cannot run leaves the launch as planned (it is a shortcut, not a gate).
            Err(e) => tracing::warn!(game = %game, error = %e, "canary probe not run"),
        }
    }
    let c = ComposedPlan {
        plan: a.plan.clone(),
        shim,
        // R1 (Core): `inputs.json` for the attempt (A12), checked against the plan's hash.
        inputs: Some(a.inputs),
    };
    let session = steps.start_composed(req, &c, Some(mark)).await?;
    Ok(Attempted {
        session,
        plan: a.plan,
        learn: a.learn,
        api: a.api,
        cursor,
    })
}

/// A probe is a 60-frame test app (3–5 s, §10.6); `run --timeout` stops one that hangs (as
/// `learned::probe_game` does).
const PROBE_TIMEOUT_S: u32 = 30;

/// §10.6's probe through M4 contracts C2's seams: a throwaway clone of the game's prefix `of`
/// (`prefix::throwaway_clone`; a game's first Play makes that prefix first, as step 4 would,
/// `learned::ensure_probe_source`), the probe's plan in it (`library::probe_plan`, the test app
/// from `testapps/bin`), its run as `canary --game` runs it (`learned::probe_game`: the clone
/// reconciled and attached, the test app as a program in it, bounded by `run --timeout`), its
/// verdict by WP-4.1's rule (`wtm_plan::probe::probe_record`: a clean exit, a `PASS` line, no
/// `FAIL`/`MISMATCH`) recorded under the attempt's probe key (`learned::record_probe`), and the
/// clone discarded (`prefix::discard_clone`) whatever happened. A prefix whose server is up is
/// refused `busy` by the clone, so the probe runs only on a cold prefix. The speculative warm
/// leaves a game's prefix cold while its plan owes a probe (`warm::warm`; open item
/// `warm-skips-probe`, option (c)), and a warm server left by a warm whose plan owed none is
/// ended here ([`end_warm_server`]), so a Play inside the warm's window probes in a game's own
/// prefix. In the Steam prefix the server is the Steam client's, which a probe never ends: a
/// Steam-prefix title probes only while no client runs, so with the warm on (the default, which
/// starts the client on a page view) its first Play from the UI does not probe (`warm`'s docs).
pub(crate) async fn run_probe(
    s: &Services,
    req: &LaunchRequest,
    case: wtm_plan::probe::ProbeCase,
    of: &PrefixId,
) -> Result<wtm_plan::ProbeRecord, CoreError> {
    super::learned::ensure_probe_source(s, &req.target, of).await?;
    end_warm_server(s, of).await?;
    let clone = super::prefix::throwaway_clone(s, of).await?;
    let ran = probe_in(s, req, &case, &clone).await;
    if let Err(e) = super::prefix::discard_clone(s, &clone).await {
        tracing::warn!(clone = %clone.meta.id, error = %e, "the probe's clone was not discarded");
    }
    let record = ran?;
    let (data, r) = (s.root.data.clone(), record.clone());
    tokio::task::spawn_blocking(move || super::learned::record_probe(&data, r))
        .await
        .map_err(|e| CoreError::internal(format!("probe record task: {e}")))??;
    Ok(record)
}

/// Before a probe clones `of`: ends a speculative warm's server there, which the clone would refuse
/// (`busy`) (open item `warm-skips-probe`). The warm leaves a game's
/// prefix cold while its own plan owes a probe, but the plan of a Play inside the warm's 30 s can
/// owe one that the warm's did not: the game's chain reordered in the UI
/// (`library::game_overrides_set`, "drag to reorder"), its learned renderers reset, or a CLI
/// `run --renderer` after `game warm`. That Play then pays what a probe-owing warm leaves it, a
/// cold start (T3), once per probe key, instead of skipping the probe.
///
/// Only a warm's server is ended: one in a game's own prefix (never the Steam prefix, whose server
/// is the Steam client's) with no live session there (the journal), started with a linger longer
/// than a game prefix's (`-p30`, `Linger::WARM`, read from its argv as a drain reads it,
/// `procs::server_linger`, so a warm by another process counts too). Nothing else starts one
/// there: the dependencies stage's installers, a reconcile's registry import and a game's session
/// start theirs with `-p3`, and such a server is left alone (the clone then refuses it and the
/// probe is not run). As the dependencies stage does (`steam::manage::end_idle_server`), the
/// server and every process of the prefix go (the warm's client has exited, or the warm is cut
/// short), and the server is waited for.
///
/// The prefix is attached first (`prefix::attach_existing`), as the dependencies stage attaches
/// before it asks. The host answers for a server (`PrefixProcesses::server`) and stops one only in
/// a prefix this process has attached, and a launch attaches at its prefix step, after the probe.
/// So a CLI `run` after another process's `game warm` (two processes; the app is one, and its
/// warm has attached the prefix) saw no server here and ended nothing, while the clone, which
/// reads the server's lock itself, still refused the prefix: "canary probe not run … busy", and
/// the game ran unprobed (sitting block 1.2 (k), root 2, 2026-11-11).
///
/// The attach waits for the prefix lock (up to `prefix::LOCK_WAIT`, 60 s, while another process's
/// prefix step holds it) and hands it back held, and it stays held until the server is gone. So:
///
/// - No other process is inside its prefix step while the server is ended: a launch's reconcile
///   there (its registry import runs through the prefix's server) either finished before, or
///   starts after and finds no server.
/// - The journal is read twice. Once before the attach, so a prefix with a running game is not
///   even attached. And again as the last thing before the stop: a launch that was inside its
///   prefix step during the wait has since started its game on this very server, and ending it
///   then killed that game (`Crash { code: 137 }`; the review of this function, 2026-11-14).
///
/// What that leaves is a launch of another process between its holds of the prefix lock and its
/// row in the journal, where neither shows it: after its prefix step its pre-warm runs through
/// the server with no lock (cut short, it only costs the launch that warm-up), and after its last
/// hold (`prefix::reassert_launch_drives`, right before the spawn) come a few milliseconds until
/// `session::start` writes the row. A stop that lands there still takes the server from under a
/// starting game. Closing that needs a claim a launch holds across processes from its prefix step
/// to its journal row; nothing provides one yet.
///
/// Each way out that ends nothing says why at `debug` ("no warm server to end: …"), and so does
/// the step into the attach ("looking for a warm server to end: …").
async fn end_warm_server(s: &Services, of: &PrefixId) -> Result<(), CoreError> {
    if of.kind() != PrefixIdKind::Game {
        tracing::debug!(prefix = %of, "no warm server to end: not a game's own prefix");
        return Ok(());
    }
    // First, and from the journal alone: a prefix where a session runs is not touched at all.
    if prefix_live(s, of).await? {
        tracing::debug!(prefix = %of, "no warm server to end: a session is live there");
        return Ok(());
    }
    // Said before the wait for the prefix lock, so a log shows where a slow probe stood.
    tracing::debug!(prefix = %of, "looking for a warm server to end: no session is live there");
    let Some((_prefix, _lock)) = super::prefix::attach_existing(s, of).await? else {
        tracing::debug!(prefix = %of, "no warm server to end: no such prefix");
        return Ok(()); // `throwaway_clone` says `not_found`
    };
    let procs = s.prefix_processes()?;
    let Some(server) = procs.server(of).await? else {
        tracing::debug!(prefix = %of, "no warm server to end: no server runs there");
        return Ok(());
    };
    let linger = tokio::task::spawn_blocking(move || {
        SystemOs
            .process(server.pid)
            .ok()
            .flatten()
            .filter(|p| !p.zombie && same_start(p.start_time, server.start_time))
            .and_then(|p| wtm_supervisor::procs::server_linger(&p.args))
    })
    .await
    .map_err(|e| CoreError::internal(format!("process table task: {e}")))?;
    if !linger.is_some_and(|l| l > Linger::GAME) {
        tracing::debug!(prefix = %of, ?linger, "no warm server to end: the server there is not a warm's");
        return Ok(());
    }
    // Again, with nothing between this read and the stop: the wait for the prefix lock is over,
    // and a session that went live during it runs on this server.
    if prefix_live(s, of).await? {
        tracing::debug!(prefix = %of, "no warm server to end: a session went live there meanwhile");
        return Ok(());
    }
    super::steam::manage::end_idle_server(
        s,
        procs.as_ref(),
        of,
        server,
        "the canary probe a Play owes (a warm whose plan owed none left it)",
    )
    .await
}

/// Whether a session is live in `prefix` (the journal; another process's too). A journal that
/// cannot be read counts as one, and says so at `warn`: the callers start a server there (the
/// warm) or end one ([`end_warm_server`]) only when no session runs, so not knowing is "leave it".
async fn prefix_live(s: &Services, prefix: &PrefixId) -> Result<bool, CoreError> {
    let (j, p) = (journal(s), prefix.clone());
    let live = tokio::task::spawn_blocking(move || {
        j.list()
            .map(|rows| rows.iter().any(|r| r.is_live() && r.prefix == p))
    })
    .await
    .map_err(|e| CoreError::internal(format!("journal task: {e}")))?;
    Ok(live.unwrap_or_else(|e| {
        tracing::warn!(prefix = %prefix, error = %e, "the sessions journal could not be read: the prefix counts as in use");
        true
    }))
}

/// The probe's run in `clone` (see [`run_probe`]).
async fn probe_in(
    s: &Services,
    req: &LaunchRequest,
    case: &wtm_plan::probe::ProbeCase,
    clone: &wtm_model::InstalledPrefix,
) -> Result<wtm_plan::ProbeRecord, CoreError> {
    let apps = wtm_diag::canary::testapps_dir();
    let apps_u = UnixPath::new(&apps)
        .map_err(|e| CoreError::internal(format!("{}: {e}", apps.display())))?;
    let plan =
        super::library::probe_plan(s, req.target.clone(), case.clone(), clone.clone(), apps_u)
            .await?;
    // As `learned::probe_game` (and step 4 for every launch): the probe plan's ops applied and
    // the clone attached to the supervisor, which then starts the plan with none left. Without
    // it the start failed "no prefix s-probe-… is attached to the supervisor".
    super::prefix::ensure_for_launch(s, &plan, None).await?;
    let plan = LaunchPlan {
        prefix_ops: Vec::new(),
        ..plan
    };
    let exe = apps.join(&case.app);
    let started = std::time::Instant::now();
    let id = start_spawn(
        s,
        &LaunchRequest {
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
    let report = session_wait(s, id).await?;
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Ok(wtm_plan::probe::probe_record(
        case,
        &report.outcome,
        &report.program_output,
        wtm_model::Millis::from(started.elapsed()),
        at,
    ))
}

/// One bench launch (WP-4.4's `bench run`, M4 contracts C2): what `run` takes, with the HUD log.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // WP-4.4's bench builds it
pub(crate) struct BenchLaunch {
    pub(crate) target: PlanTarget,
    pub(crate) renderer: Option<RendererId>,
    pub(crate) args: Vec<String>,
    /// The stop ladder after this many seconds (`run --timeout`).
    pub(crate) timeout_s: Option<u32>,
}

/// A finished bench launch: its session, the session dir (with `hud.csv`) and its outcome.
#[derive(Debug, Clone)]
#[allow(dead_code)] // WP-4.4's bench reads it
pub(crate) struct BenchSession {
    pub(crate) session: SessionId,
    pub(crate) log_dir: UnixPath,
    pub(crate) outcome: OutcomeRecord,
}

/// The product's steps with the bench's HUD log (`LaunchOptions::bench_hud_log`).
struct BenchSteps<'a>(ProductSteps<'a>);

#[async_trait]
impl LaunchSteps for BenchSteps<'_> {
    type Shim = Option<EnsuredShim>;
    type Plan = ComposedPlan;

    async fn ensure_shim(&self, req: &LaunchRequest) -> Result<Option<EnsuredShim>, CoreError> {
        self.0.ensure_shim(req).await
    }

    async fn plan(
        &self,
        req: &LaunchRequest,
        shim: &Option<EnsuredShim>,
    ) -> Result<ComposedPlan, CoreError> {
        let options = LaunchOptions {
            bench_hud_log: true,
            ..req.options()
        };
        self.0.plan_with(req, shim, options).await
    }

    async fn start(&self, req: &LaunchRequest, c: &ComposedPlan) -> Result<SessionId, CoreError> {
        self.0.start(req, c).await
    }
}

/// `run` for the bench (M4 contracts C2, written in full): the launch with the HUD log
/// (`hud.csv` in the session dir), waited for until its outcome.
#[allow(dead_code)] // WP-4.4's bench calls it
pub(crate) async fn run_for_bench(s: &Services, b: BenchLaunch) -> Result<BenchSession, CoreError> {
    let req = LaunchRequest {
        target: b.target,
        prefix: None,
        renderer: b.renderer,
        diagnostics: false,
        args: b.args,
        timeout_s: b.timeout_s,
    };
    concurrency(s, &req).await?;
    let session = compose(&BenchSteps(ProductSteps::new(s)), &req).await?;
    session_wait(s, session.clone()).await?;
    let j = journal(s);
    let id = session.clone();
    let (log_dir, outcome) = tokio::task::spawn_blocking(move || {
        let rec = j
            .get(&id)
            .map_err(journal_err)?
            .ok_or_else(|| CoreError::not_found(format!("no session {id}")))?;
        let outcome = match &rec.outcome {
            Some(o) => o.clone(),
            None => wtm_supervisor::journal::read_outcome(&rec.outcome_path())
                .unwrap_or_else(|| rec.orphaned_outcome(wtm_supervisor::os::now_micros())),
        };
        Ok::<_, CoreError>((rec.dir.clone(), outcome))
    })
    .await
    .map_err(|e| CoreError::internal(format!("journal task: {e}")))??;
    Ok(BenchSession {
        session,
        log_dir,
        outcome,
    })
}

/// The GUI sessions that are live now, in this process or another one (the journal's rows of
/// kind `Game` or `Canary` whose owner or leader runs).
pub(crate) fn live_gui_sessions(j: &FileJournal) -> Vec<SessionRecord> {
    let os = SystemOs;
    j.list()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| matches!(r.kind, SessionKind::Game | SessionKind::Canary(_)))
        .filter(|r| !matches!(shown_state(&os, r), SessionState::Exited { .. }))
        .collect()
}

/// The live GUI session that holds the game `id` in the library: one of the game itself, or any
/// session on one of `slug`'s shims, whoever started it (a game of the same title, Steam or local;
/// a `run --exe` of a program with that stem has another game id and the same bundle).
pub(crate) fn session_holding(j: &FileJournal, id: &GameId, slug: &str) -> Option<SessionRecord> {
    live_gui_sessions(j).into_iter().find(|r| {
        r.game.as_ref() == Some(id)
            || matches!(
                &r.launch_model,
                LaunchModel::DirectShim { bundle } | LaunchModel::SpawnEmbedded { bundle }
                    if wtm_shim::is_shim_of(bundle.as_path(), slug)
            )
    })
}

/// §7.5 "Concurrency" (WP-3.2 task 5): `max_gui_sessions` (Settings, 1 by default; the Steam
/// client and tools do not count) GUI sessions at a time, across wintomac processes. A Play
/// beyond it is refused before anything is written, as the "Stop X and start Y?" prompt:
/// `conflict`, the message is the prompt, and the detail names each running session
/// (`running=<session id> title=<title>` lines) so the UI can stop them and play again
/// (`session_stop`, then `game_play`). [`SessionEvent::ConcurrencyPrompt`] carries the same facts
/// just before the error, so the app needs no parsing. Settings reach the supervisor here, at
/// each Play (they can change while the app runs), and it checks again where it takes the slot,
/// so two Plays at once in one process cannot both pass.
pub(crate) async fn concurrency(s: &Services, req: &LaunchRequest) -> Result<(), CoreError> {
    let driver = s.launch_driver()?;
    let max = super::system::settings_get(s)
        .await?
        .max_gui_sessions
        .max(1);
    driver.set_max_gui_sessions(max);
    let limit = usize::from(max);
    let j = journal(s);
    let live = tokio::task::spawn_blocking(move || {
        // A Play of this process between two attempts holds its slot too (its next attempt is
        // being started), or a second Play would start a loop of its own and one of the two
        // would lose at the supervisor's slot.
        let mut live = live_gui_sessions(&j);
        live.extend(loops_between_attempts(&j));
        live
    })
    .await
    .map_err(|e| CoreError::internal(format!("journal task: {e}")))?;
    if live.len() < limit {
        return Ok(());
    }
    let wanted = match &req.target {
        PlanTarget::Game(id) => super::library::game_get(s, id.clone())
            .await
            .map(|g| g.summary.title)
            .unwrap_or_else(|_| id.to_string()),
        PlanTarget::Exe(p) => Path::new(p)
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| p.clone()),
    };
    s.bus
        .emit(CoreEvent::Session(SessionEvent::ConcurrencyPrompt {
            running: live.iter().map(|r| r.id.clone()).collect(),
            running_titles: live.iter().map(|r| r.title.clone()).collect(),
            wanted: match &req.target {
                PlanTarget::Game(id) => Some(id.clone()),
                PlanTarget::Exe(_) => None,
            },
            wanted_title: wanted.clone(),
            limit: max,
        }));
    Err(concurrency_conflict(&live, &wanted, limit))
}

/// The "Stop X and start Y?" error (see [`concurrency`]).
pub(crate) fn concurrency_conflict(
    live: &[SessionRecord],
    wanted: &str,
    limit: usize,
) -> CoreError {
    let titles: Vec<&str> = live.iter().map(|r| r.title.as_str()).collect();
    let mut detail = vec![format!("max_gui_sessions={limit}")];
    detail.extend(
        live.iter()
            .map(|r| format!("running={} title={}", r.id, r.title)),
    );
    CoreError::conflict(format!("Stop {} and start {wanted}?", titles.join(", ")))
        .with_detail(detail.join("\n"))
}

/// Whether a line in `wine.log` is the program's own stdout rather than Wine's, a renderer's or
/// the HUD's (`run --exe` echoes the program's lines after its keys, §16.5).
pub(crate) fn is_program_line(line: &str) -> bool {
    let l = line.trim_end_matches('\r');
    if l.trim().is_empty() {
        return false;
    }
    let b = l.as_bytes();
    // Wine's debug channels: `0024:err:module:…`.
    if b.len() > 5
        && b[4] == b':'
        && b[..4].iter().all(u8::is_ascii_hexdigit)
        && ["err:", "warn:", "fixme:", "trace:", "info:"]
            .iter()
            .any(|c| l[5..].starts_with(c))
    {
        return false;
    }
    // NSLog-style lines (`2026-11-01 20:12:20.581 wine[…] metal-HUD: …`).
    if b.len() > 24 && b[4] == b'-' && b[7] == b'-' && b[10] == b' ' && l.contains(" wine[") {
        return false;
    }
    const NOT_PROGRAM: [&str; 13] = [
        "wine: ",
        "wineserver: ",
        "err:",
        "warn:",
        "fixme:",
        "info:  ",
        MVK_RECORD,
        "MoltenVK",
        "dyld[",
        "--- wintomac:",
        "msync: ",
        "esync: ",
        "Assertion failed:",
    ];
    !NOT_PROGRAM.iter().any(|p| l.starts_with(p)) && !l.contains("metal-HUD:")
}

/// The head of one of MoltenVK's log records (`[mvk-info] GPU device:`). The record's detail
/// follows on lines that start with a tab: the device, the 150-odd extensions, the GPU features.
const MVK_RECORD: &str = "[mvk-";

/// The program's own lines from a session's `wine.log` ([`is_program_line`]), less the detail
/// lines of MoltenVK's records. A record ends at the first line that is the program's and does
/// not start with a tab; Wine's own lines from other threads can fall inside one and do not end
/// it.
fn program_output(log: &str) -> Vec<String> {
    let mut in_record = false;
    let mut out = Vec::new();
    for raw in log.lines() {
        let l = raw.trim_end_matches('\r');
        if l.starts_with(MVK_RECORD) {
            in_record = true;
            continue;
        }
        // Wine's, a renderer's or the HUD's line, or a record's detail.
        if !is_program_line(l) || (in_record && l.starts_with('\t')) {
            continue;
        }
        in_record = false;
        out.push(l.to_owned());
    }
    out
}

/// Why the Steam gate stopped a launch: the record at the head of the session's `wine.log`
/// (`wtm_supervisor::steam`), which is not program output.
fn gate_note(outcome: &Outcome, log: &str) -> Option<String> {
    if *outcome != Outcome::SteamNotReady {
        return None;
    }
    let line = log.lines().next()?.strip_prefix("--- wintomac: ")?;
    line.starts_with("the Steam gate").then(|| line.to_owned())
}

fn report(rec: &SessionRecord, o: &OutcomeRecord) -> RunReport {
    let dir = rec.dir.as_path();
    let exe = std::fs::read_to_string(dir.join("target.txt"))
        .ok()
        .filter(|s| !s.is_empty());
    let log = std::fs::read(rec.log.as_path())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    // Only a `run --exe` session (the one that wrote `target.txt`) echoes its program's lines
    // (§16.5: a tool's or a test app's results). A game's own output (Unity's, Steamworks',
    // MoltenVK's) stays in the session's `wine.log` for diagnostics and never reaches `run`'s
    // stdout.
    let program_output = if exe.is_some() {
        program_output(&log)
    } else {
        Vec::new()
    };
    RunReport {
        session: rec.id.clone(),
        game: rec.game.clone(),
        exe,
        renderer: o.renderer.clone(),
        outcome: o.outcome.clone(),
        focus: o.focus,
        game_mode: o.game_mode,
        elapsed: o.elapsed_ms,
        spawn: o.spawn_ms,
        note: gate_note(&o.outcome, &log),
        program_output,
        attempt: o.attempt,
        metrics: o.metrics.clone(),
        // The loop's attempts (M4 contracts D9, E8): WP-4.2 fills them from the attempts'
        // sessions.
        attempts: Vec::new(),
    }
}

/// Waits for a session's outcome through the journal (the session may run in this process or in
/// another one).
///
/// A live row whose owner died is watched by nobody until a supervisor re-adopts it (§7.6); the
/// wait then ends when its leader is gone too, as `orphaned` (what `sessions` shows), instead of
/// polling forever. The next supervisor start re-adopts or closes the row.
pub(crate) async fn session_wait(s: &Services, id: SessionId) -> Result<RunReport, CoreError> {
    require_supervisor(s)?;
    // Under the self-healing loop (contracts E8): any attempt's id waits for the loop, and the
    // report is the last attempt's, with every attempt of the loop listed (one when it did not
    // advance).
    let (last, attempts) = match loop_of(&id) {
        Some(l) => {
            let st = l.done().await;
            let last = st.sessions.last().cloned().unwrap_or_else(|| id.clone());
            (last, st.attempts)
        }
        None => follow_foreign_loop(s, id).await?,
    };
    let (rec, o) = wait_record(s, &last).await?;
    if o.outcome == Outcome::SteamNotReady
        && let Some(game) = &rec.game
    {
        // The learned route to the Steam prefix is recorded at once (a DRM outcome in the game's
        // own prefix), so `game explain` shows it before the next Play.
        let req = LaunchRequest {
            target: PlanTarget::Game(game.clone()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            args: Vec::new(),
            timeout_s: None,
        };
        if let Err(e) = steam::reroute_after_drm(s, &req).await {
            tracing::warn!(session = %last, error = %e, "reroute to the Steam prefix");
        }
    }
    let mut r = report(&rec, &o);
    r.attempts = attempts;
    Ok(r)
}

/// [`session_wait`] for a session this process does not run a loop for: when it is an attempt of
/// a loop another process runs ([`foreign_loop`]), the attempts in turn until the loop is over,
/// and the last one; otherwise the session itself.
async fn follow_foreign_loop(
    s: &Services,
    id: SessionId,
) -> Result<(SessionId, Vec<crate::api::AttemptView>), CoreError> {
    let find = |id: SessionId| {
        let j = journal(s);
        async move {
            tokio::task::spawn_blocking(move || foreign_loop(&j, &id))
                .await
                .map_err(|e| CoreError::internal(format!("journal task: {e}")))?
        }
    };
    if find(id.clone()).await?.is_none() {
        return Ok((id, Vec::new()));
    }
    let mut last = id.clone();
    loop {
        let Some(fl) = find(last.clone()).await? else {
            break;
        };
        let newest = fl
            .attempts
            .last()
            .map_or_else(|| last.clone(), |r| r.id.clone());
        let _ = wait_record(s, &newest).await?;
        last = newest.clone();
        // The next attempt is journaled once its start is done (seconds: shim, plan, probe,
        // gate, prefix), unless the loop ended.
        loop {
            let Some(fl) = find(last.clone()).await? else {
                break;
            };
            if fl.attempts.last().is_some_and(|r| r.id != newest) {
                break;
            }
            if fl.over() {
                let attempts = fl
                    .attempts
                    .iter()
                    .filter_map(|r| {
                        let o = wtm_supervisor::journal::read_outcome(&r.outcome_path())?;
                        Some(crate::api::AttemptView {
                            renderer: o.renderer.clone()?,
                            outcome: o.outcome,
                            at: crate::crash::utc_stamp(
                                r.ended_at_us.unwrap_or_default() / 1000,
                                true,
                            ),
                        })
                    })
                    .collect();
                return Ok((last, attempts));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    Ok((last, Vec::new()))
}

/// A session's journal row once it has an outcome, and that outcome (see [`session_wait`]).
async fn wait_record(
    s: &Services,
    id: &SessionId,
) -> Result<(SessionRecord, OutcomeRecord), CoreError> {
    let j = journal(s);
    let os = SystemOs;
    let mut n = 0u64;
    loop {
        n = n.wrapping_add(1);
        let rec = j
            .get(id)
            .map_err(journal_err)?
            .ok_or_else(|| CoreError::not_found(format!("no session {id}")))?;
        if let Some(o) = rec.outcome.clone() {
            return Ok((rec, o));
        }
        if !rec.is_live() {
            // Ended without a record (an old journal): read outcome.json.
            let o: OutcomeRecord = wtm_supervisor::journal::read_outcome(&rec.outcome_path())
                .ok_or_else(|| CoreError::internal(format!("session {id} has no outcome")))?;
            return Ok((rec, o));
        }
        // About once a second: are its owner and its leader both gone?
        if n.is_multiple_of(20) && matches!(shown_state(&os, &rec), SessionState::Exited { .. }) {
            let o = rec.orphaned_outcome(wtm_supervisor::os::now_micros());
            return Ok((rec, o));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// How many sessions `sessions` lists (the newest).
pub(crate) const LIST_LIMIT: usize = 50;

/// The state to show: a live-looking record whose owner and leader are both gone (or whose
/// owner died before it spawned one) is shown as `exited` (`orphaned`); the next supervisor
/// start re-adopts or closes it (§7.6).
fn shown_state(os: &dyn Os, r: &SessionRecord) -> SessionState {
    if !r.is_live() {
        return r.state.clone();
    }
    let alive = |pid: i32, start: u64| match os.process(pid) {
        Ok(Some(p)) => !p.zombie && same_start(p.start_time, start),
        Ok(None) => false,
        Err(_) => true,
    };
    let owner = alive(r.owner.pid, r.owner.start_time);
    let leader = r.leader.is_some_and(|l| alive(l.pid, l.start_time));
    if owner || leader {
        r.state.clone()
    } else {
        SessionState::Exited {
            outcome: Outcome::Orphaned,
        }
    }
}

pub(crate) async fn sessions_list(s: &Services) -> Result<Vec<SessionView>, CoreError> {
    require_supervisor(s)?;
    let j = journal(s);
    tokio::task::spawn_blocking(move || {
        let rows = j.list().map_err(journal_err)?;
        let skip = rows.len().saturating_sub(LIST_LIMIT);
        let os = SystemOs;
        Ok(rows
            .into_iter()
            .skip(skip)
            .map(|r| SessionView {
                id: r.id.clone(),
                game: r.game.clone(),
                title: r.title.clone(),
                state: shown_state(&os, &r),
                renderer: r.renderer.clone(),
                prefix: Some(r.prefix.clone()),
                native_feel: session_plan(&r).as_ref().map(native_feel_view),
            })
            .collect())
    })
    .await
    .map_err(|e| CoreError::internal(format!("journal task: {e}")))?
}

/// A session's `plan.json` (the plan as planned, [`record_plan`]), if it reads.
/// A session's plan as planned: its `plan.json` when the core marked it so ([`PLANNED_FILE`]),
/// `None` for a started plan with its ops cleared (whose native-feel values it cannot show).
fn session_plan(r: &SessionRecord) -> Option<LaunchPlan> {
    let dir = r.dir.as_path();
    if !dir.join(PLANNED_FILE).exists() {
        return None;
    }
    let bytes = std::fs::read(dir.join("plan.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

const MAC_DRIVER: &str = "Software\\Wine\\Mac Driver";
const DESKTOP: &str = "Control Panel\\Desktop";

/// `SessionView.native_feel` (M4 contracts D9) from the session's plan: the template profile's
/// values (the global layer, `EffectiveConfig::builtin_defaults`), changed by the plan's registry
/// ops for the Mac Driver and the desktop DPI (the planner emits one only when a layer above the
/// global one sets it, `wtm_plan::ops`), the frame cap the plan's renderer env carries, and the
/// HUD.
pub(crate) fn native_feel_view(plan: &LaunchPlan) -> NativeFeelView {
    use wtm_model::{Hive, PrefixOp, RegData};
    let nf = wtm_model::EffectiveConfig::builtin_defaults().native_feel;
    let mut v = NativeFeelView {
        retina: nf.retina.value,
        log_pixels: nf.log_pixels.value,
        option_is_alt: nf.option_is_alt.value,
        command_is_ctrl: nf.command_is_ctrl.value,
        max_fps: max_fps_of(&plan.env),
        hud: plan.telemetry.hud,
    };
    for op in &plan.prefix_ops {
        let PrefixOp::Registry(r) = op else {
            continue;
        };
        if r.hive != Hive::User {
            continue;
        }
        let yes = match &r.data {
            Some(RegData::Sz(t)) => Some(t.eq_ignore_ascii_case("y")),
            _ => None,
        };
        match (r.key.as_str(), r.value.as_str()) {
            (MAC_DRIVER, "RetinaMode") => v.retina = yes.unwrap_or(v.retina),
            (MAC_DRIVER, "LeftOptionIsAlt") => v.option_is_alt = yes.unwrap_or(v.option_is_alt),
            (MAC_DRIVER, "LeftCommandIsCtrl") => {
                v.command_is_ctrl = yes.unwrap_or(v.command_is_ctrl)
            }
            (DESKTOP, "LogPixels") => {
                if let Some(RegData::Dword(n)) = &r.data {
                    v.log_pixels = *n;
                }
            }
            _ => {}
        }
    }
    v
}

/// The frame cap the renderer env carries (WP-4.1's frame-cap keys, ARCHITECTURE §11.4, all
/// [I]): `D3DM_MAX_FPS`, `DXVK_FRAME_RATE`, `DXMT_CONFIG`'s `d3d11.preferredMaxFrameRate` or
/// `DXVK_CONFIG`'s `maxFrameRate`. 0 means no cap.
fn max_fps_of(env: &wtm_model::EnvSet) -> Option<u32> {
    let plain = |k: &str| env.get(k).and_then(|v| v.trim().parse::<u32>().ok());
    let option = |k: &str, opt: &str| {
        env.get(k)?.split(';').find_map(|kv| {
            let (key, value) = kv.split_once('=')?;
            (key.trim() == opt || key.trim().ends_with(&format!(".{opt}")))
                .then(|| value.trim().parse::<u32>().ok())
                .flatten()
        })
    };
    [
        plain("D3DM_MAX_FPS"),
        plain("DXVK_FRAME_RATE"),
        option("DXMT_CONFIG", "preferredMaxFrameRate"),
        option("DXVK_CONFIG", "maxFrameRate"),
    ]
    .into_iter()
    .flatten()
    .find(|n| *n > 0)
}

/// A session's frame times, downsampled from its `hud.csv` to at most `max_points` (M4 contracts
/// D9): consecutive frames in equal buckets, each point the slowest frame of its bucket (a hitch
/// stays visible), at the time of the bucket's first frame. A frame's time is the sum of the HUD's
/// intervals before it, from the first window (`first_window_ms`, where the HUD's first frame
/// comes) once the session has measured it: the HUD logs no clock of its own. `steady_from` is
/// the first steady frame's index (Game Mode on + 1 s), from the outcome's steady frames, which
/// run to the session's end. A session without a HUD log has no frames and no points.
pub(crate) async fn session_frames(
    s: &Services,
    session: SessionId,
    max_points: u32,
) -> Result<FrameSeries, CoreError> {
    if max_points == 0 {
        return Err(CoreError::invalid_input(
            "Ask for at least one frame point.",
        ));
    }
    require_supervisor(s)?;
    let j = journal(s);
    tokio::task::spawn_blocking(move || {
        let rec = j
            .get(&session)
            .map_err(journal_err)?
            .ok_or_else(|| CoreError::not_found(format!("no session {session}")))?;
        let outcome = rec
            .outcome
            .clone()
            .or_else(|| wtm_supervisor::journal::read_outcome(&rec.outcome_path()));
        let csv = read_capped(
            &rec.dir.as_path().join("hud.csv"),
            wtm_supervisor::hud::HUD_CSV_CAP + 4096,
        );
        let rows: Vec<f64> = wtm_supervisor::hud::csv_rows(&csv).map(|r| r.1).collect();
        let start = outcome
            .as_ref()
            .and_then(|o| o.metrics.first_window_ms)
            .map_or(0, |m| m.0);
        let steady_from = outcome.as_ref().and_then(|o| {
            let total = o.metrics.hud_frames?;
            Some(total.saturating_sub(o.metrics.steady?.frames))
        });
        Ok(FrameSeries {
            session: rec.id.clone(),
            frames: u32::try_from(rows.len()).unwrap_or(u32::MAX),
            steady_from,
            points: frame_points(&rows, start, max_points),
        })
    })
    .await
    .map_err(|e| CoreError::internal(format!("journal task: {e}")))?
}

/// At most `limit` bytes of `path` (empty when it cannot be read).
fn read_capped(path: &Path, limit: u64) -> String {
    use std::io::Read as _;
    let mut buf = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(limit).read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// [`session_frames`]' points: `intervals` (ms) in equal buckets of consecutive frames, at most
/// `max_points`, each the slowest frame of its bucket at its first frame's time from `start_ms`.
pub(crate) fn frame_points(intervals: &[f64], start_ms: u64, max_points: u32) -> Vec<FramePoint> {
    let per = intervals
        .len()
        .div_ceil(usize::try_from(max_points.max(1)).unwrap_or(usize::MAX))
        .max(1);
    let milli = |ms: f64| {
        if ms.is_finite() && ms > 0.0 {
            (ms * 1000.0).round().min(f64::from(u32::MAX)) as u32
        } else {
            0
        }
    };
    let mut at = start_ms as f64;
    let mut out = Vec::new();
    for chunk in intervals.chunks(per) {
        let t_ms = at.round().clamp(0.0, f64::from(u32::MAX)) as u32;
        out.push(FramePoint {
            t_ms,
            frame_milli: chunk.iter().copied().map(milli).max().unwrap_or(0),
        });
        at += chunk
            .iter()
            .filter(|v| v.is_finite() && **v > 0.0)
            .sum::<f64>();
    }
    out
}

pub(crate) async fn session_stop(
    s: &Services,
    id: SessionId,
    mode: StopModeDto,
) -> Result<(), CoreError> {
    require_supervisor(s)?;
    // Under the self-healing loop any attempt's id stops the loop and its current attempt: this
    // process's loop by its registry; another process's through the attempts' markers (a stop
    // marker in the Play's dir that its loop reads before it starts an attempt, and the stop of
    // the live attempt, whose `stopped_by_user` ends that loop too).
    let id = match loop_of(&id) {
        Some(l) => {
            l.update(|st| st.stopped = true);
            l.snapshot().sessions.last().cloned().unwrap_or(id)
        }
        None => {
            let j = journal(s);
            let probe = id.clone();
            let fl = tokio::task::spawn_blocking(move || foreign_loop(&j, &probe))
                .await
                .map_err(|e| CoreError::internal(format!("journal task: {e}")))??;
            match fl {
                Some(fl) => {
                    if let Err(e) = std::fs::write(fl.dir.join(LOOP_STOP_FILE), b"") {
                        tracing::warn!(dir = %fl.dir.display(), error = %e, "the loop's stop marker not written");
                    }
                    fl.live().map_or(id, |r| r.id.clone())
                }
                None => id,
            }
        }
    };
    let pp = s.prefix_processes()?;
    let j = journal(s);
    let rec = j
        .get(&id)
        .map_err(journal_err)?
        .ok_or_else(|| CoreError::not_found(format!("no session {id}")))?;
    if !rec.is_live() {
        return Ok(());
    }
    ladder(&*pp, &j, &rec.prefix, &id, mode).await
}

/// The last lines of a session's `wine.log`, then new ones until the session ends (§7.7 "UI
/// tail": a 2,000-line ring per call).
pub(crate) async fn session_log_tail(
    s: &Services,
    id: SessionId,
    sink: Arc<dyn LogSink>,
) -> Result<(), CoreError> {
    require_supervisor(s)?;
    const RING: usize = 2000;
    let j = journal(s);
    let rec = j
        .get(&id)
        .map_err(journal_err)?
        .ok_or_else(|| CoreError::not_found(format!("no session {id}")))?;
    let log = rec.log.as_path().to_path_buf();
    let mut seq: u32 = 0;
    let mut offset: u64 = 0;
    let mut partial = String::new();
    let mut first = true;
    loop {
        let (bytes, at) = read_from(&log, offset);
        if at < offset {
            partial.clear(); // cut back by the log cap
        }
        offset = at + u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        partial.push_str(&String::from_utf8_lossy(&bytes));
        if first && at > 0 {
            // Started mid-file: the first line is a fragment.
            partial = partial
                .split_once('\n')
                .map(|(_, rest)| rest.to_owned())
                .unwrap_or_default();
        }
        let mut lines: Vec<String> = partial.split('\n').map(str::to_owned).collect();
        partial = lines.pop().unwrap_or_default();
        if first {
            first = false;
            let skip = lines.len().saturating_sub(RING);
            lines.drain(..skip);
        }
        for text in lines {
            sink.line(LogLine {
                seq,
                stream: LogStream::Wine,
                text: text.trim_end_matches('\r').to_owned(),
            });
            seq = seq.wrapping_add(1);
        }
        if ended(&j, &id) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The first poll of a tail reads at most the last 4 MiB (the 2,000-line ring); later ones read
/// what was appended since `offset` (at most 4 MiB per poll).
const TAIL_READ: u64 = 4 * 1024 * 1024;

/// The bytes of `log` from `offset` on (or from the start, if the file was cut back below it),
/// and the offset they start at. The first call (`offset` 0) starts at most [`TAIL_READ`] before
/// the end (the caller drops the partial first line).
fn read_from(log: &Path, offset: u64) -> (Vec<u8>, u64) {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let Ok(mut f) = std::fs::File::open(log) else {
        return (Vec::new(), offset);
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let at = if offset == 0 {
        len.saturating_sub(TAIL_READ)
    } else if len < offset {
        0
    } else {
        offset
    };
    let mut buf = Vec::new();
    if f.seek(SeekFrom::Start(at)).is_ok() {
        let _ = f.take(TAIL_READ).read_to_end(&mut buf);
    }
    (buf, at)
}

/// The newest ended session of `game` in the journal of the data root `data`.
pub(crate) fn last_ended(data: &Path, game: &GameId) -> Option<SessionRecord> {
    FileJournal::at_data_root(data)
        .list()
        .ok()?
        .into_iter()
        .rev()
        .find(|r| r.game.as_ref() == Some(game) && !r.is_live())
}

/// `GameDetail.last_session` (contract-changes "WP-3.5" item 7): the game's newest ended session,
/// with the present-interval percentiles of its `hud.csv` when the HUD ran. Reads files, so
/// `game_get` calls it on its blocking thread.
pub(crate) fn last_session(data: &Path, game: &GameId) -> Option<LastSession> {
    let last = last_ended(data, game)?;
    let o = last
        .outcome
        .clone()
        .or_else(|| wtm_supervisor::journal::read_outcome(&last.outcome_path()))?;
    let (p50_milli, p99_milli) = std::fs::read_to_string(last.dir.as_path().join("hud.csv"))
        .ok()
        .and_then(|csv| HudParser::percentiles_of_csv(&csv))
        .unzip();
    Some(LastSession {
        outcome: o.outcome,
        renderer: o.renderer,
        p50_milli,
        p99_milli,
    })
}

/// `game_warm` (§11.5): see [`warm`].
pub(crate) async fn game_warm(s: &Services, id: GameId) -> Result<(), CoreError> {
    require_supervisor(s)?;
    warm::game_warm(s, id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventBus;
    use crate::jobs::JobManager;
    use crate::wiring::{DataRoot, Seams};
    use std::sync::Mutex;
    use wtm_model::{
        Deadlines, EnvSet, FocusState, InstalledPrefix, InstalledRuntime, Millis, PrefixProcesses,
        SyncMode,
    };
    use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig, Timings};
    use wtm_testkit::contract::harnesses::plan_for;
    use wtm_testkit::fixtures;
    use wtm_testkit::script::Script;

    /// Records the order of the steps; `fail_plan` makes step 2 fail.
    #[derive(Default)]
    struct Recorder {
        calls: Mutex<Vec<&'static str>>,
        fail_plan: bool,
    }

    #[async_trait]
    impl LaunchSteps for Recorder {
        type Shim = &'static str;
        type Plan = String;

        async fn ensure_shim(&self, _req: &LaunchRequest) -> Result<&'static str, CoreError> {
            self.calls.lock().unwrap().push("shim");
            Ok("/shims/x.app")
        }

        async fn plan(
            &self,
            _req: &LaunchRequest,
            shim: &&'static str,
        ) -> Result<String, CoreError> {
            self.calls.lock().unwrap().push("plan");
            if self.fail_plan {
                return Err(CoreError::invalid_input("no renderer"));
            }
            Ok(format!("plan with {shim}"))
        }

        async fn start(&self, _req: &LaunchRequest, plan: &String) -> Result<SessionId, CoreError> {
            assert_eq!(plan, "plan with /shims/x.app", "the plan sees the shim");
            self.calls.lock().unwrap().push("start");
            Ok(SessionId::new("01JC0000000000000000000001").unwrap())
        }
    }

    fn req() -> LaunchRequest {
        LaunchRequest {
            target: PlanTarget::Game(GameId::steam(588430)),
            prefix: None,
            renderer: None,
            diagnostics: false,
            args: Vec::new(),
            timeout_s: None,
        }
    }

    #[tokio::test]
    async fn sessions_compose_shim_then_plan_then_supervisor() {
        let r = Recorder::default();
        compose(&r, &req()).await.unwrap();
        assert_eq!(*r.calls.lock().unwrap(), ["shim", "plan", "start"]);
    }

    #[tokio::test]
    async fn sessions_compose_stops_at_the_first_failure() {
        let r = Recorder {
            fail_plan: true,
            ..Recorder::default()
        };
        let e = compose(&r, &req()).await.unwrap_err();
        assert_eq!(e.message, "no renderer");
        assert_eq!(*r.calls.lock().unwrap(), ["shim", "plan"]);
    }

    #[tokio::test]
    async fn sessions_product_steps_write_nothing_without_the_supervisor() {
        let s = Services::for_tests(Seams::new());
        let e = compose(&ProductSteps::new(&s), &req()).await.unwrap_err();
        assert!(crate::is_not_implemented(&e), "{e:?}");
        assert!(
            e.detail.as_deref().unwrap_or("").contains("WP-1.5"),
            "{e:?}"
        );
        assert!(!s.root.data.join("shims").exists());
    }

    #[tokio::test]
    async fn sessions_need_the_supervisor_wired() {
        let s = Services::for_tests(Seams::new());
        for e in [
            sessions_list(&s).await.unwrap_err(),
            session_wait(&s, SessionId::new("01JC0000000000000000000001").unwrap())
                .await
                .unwrap_err(),
            session_stop(
                &s,
                SessionId::new("01JC0000000000000000000001").unwrap(),
                StopModeDto::Force,
            )
            .await
            .unwrap_err(),
        ] {
            assert!(crate::is_not_implemented(&e), "{e:?}");
            assert!(
                e.detail.as_deref().unwrap_or("").contains("WP-1.5"),
                "{e:?}"
            );
        }
    }

    #[test]
    fn program_lines_are_told_from_wine_lines() {
        for keep in [
            "app=crashtest",
            "PASS hello",
            "underruns=0",
            "nowindow: alive 3",
        ] {
            assert!(is_program_line(keep), "{keep}");
        }
        for drop in [
            "",
            "0024:err:module:import_dll Library X.dll not found",
            "0110:trace:process:NtCreateUserProcess …",
            "wine: Unhandled page fault on read access to 0000000000000000 at address 0000000140008A6F (thread 00e0), starting debugger...",
            "2026-11-01 20:12:20.581 wine[82122:450922] metal-HUD: 51,21.42,457.55,9.06,0.00",
            "info:  Using feature level D3D_FEATURE_LEVEL_11_1",
            "[mvk-info] MoltenVK version 1.4.2",
            "MoltenVK: an unprefixed renderer line",
            "--- wintomac: log capped at 8192 bytes; 1 bytes dropped ---",
            "msync: up and running.",
        ] {
            assert!(!is_program_line(drop), "{drop}");
        }
    }

    /// The core's line rules and the direct canary runner's copy of them
    /// (`wtm_diag::canary::is_program_line`, WP-1.7) agree line by line; only the core's
    /// [`program_output`] also leaves out a MoltenVK record's tab-indented detail.
    #[test]
    fn program_lines_match_the_canary_runners_rules() {
        for l in [
            "",
            "   ",
            "app=crashtest",
            "PASS hello",
            "\tindented by the program",
            "0024:err:module:import_dll Library X.dll not found",
            "0110:trace:process:NtCreateUserProcess …",
            "wine: Unhandled page fault",
            "wineserver: using server-side synchronization.",
            "err:   a bare channel",
            "warn:  a bare channel",
            "fixme: a bare channel",
            "2026-11-01 20:12:20.581 wine[82122:450922] metal-HUD: 51,21.42,457.55,9.06,0.00",
            "metal-HUD: 51,21.42,457.55,9.06,0.00",
            "info:  Using feature level D3D_FEATURE_LEVEL_11_1",
            "[mvk-info] MoltenVK version 1.4.2",
            "MoltenVK: an unprefixed renderer line",
            "dyld[123]: missing symbol",
            "--- wintomac: log capped at 8192 bytes; 1 bytes dropped ---",
            "msync: up and running.",
            "esync: up and running.",
            "Assertion failed: x, file y.c, line 3",
            "vk_driver_name=MoltenVK",
        ] {
            assert_eq!(
                is_program_line(l),
                wtm_diag::canary::is_program_line(l),
                "{l:?}"
            );
        }
    }

    /// MoltenVK's records (a `[mvk-…]` head, then tab-indented detail) are not the program's
    /// output, even with Wine's lines from another thread inside them; the program's own lines
    /// around them are, a tab-indented one too once a line of the program's has ended the record.
    /// The excerpt follows `run steam:356670`'s `wine.log` (2026-11-08 sitting, C5).
    #[test]
    fn program_output_leaves_out_moltenvks_records() {
        let log = "\
app=vktri\r
[mvk-info] MoltenVK version 1.4.2, supporting Vulkan version 1.4.357.
\tThe following 154 Vulkan extensions are supported:
\tVK_KHR_16bit_storage v1
0438:err:dmsynth:synth_sink_write_data Underrun detected, sink 0B4F8128!
\tVK_KHR_8bit_storage v1
[mvk-info] GPU device:
\tmodel: Apple M4 Max
\tsupports the following GPU Features:
\t\tGPU Family Metal 4

\t\tRead-Write Texture Tier 2
frames=300
\tindented by the program
[mvk-info] Destroying VkInstance for Vulkan version 1.4.357 with 3 Vulkan extensions enabled.
PASS vktri
";
        assert_eq!(
            program_output(log),
            [
                "app=vktri",
                "frames=300",
                "\tindented by the program",
                "PASS vktri"
            ]
        );
    }

    #[test]
    fn session_dirs_keep_the_last_ten_per_game() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..14 {
            std::fs::create_dir_all(d.path().join(format!("{i:013}-000"))).unwrap();
        }
        let live = vec![d.path().join("0000000000001-000")];
        prune_sessions(d.path(), &live);
        let mut left: Vec<String> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        // Room for the new one: 9 kept, plus the live one that was never removed.
        assert_eq!(left.len(), 10, "{left:?}");
        assert_eq!(left[0], "0000000000001-000");
        assert_eq!(left[1], "0000000000005-000");
    }

    /// Services with the supervisor over fake Wine wired as `launch_driver` and
    /// `prefix_processes`, and a fake Sikarugir prefix attached.
    struct World {
        dir: tempfile::TempDir,
        s: Services,
        rt: InstalledRuntime,
        prefix: InstalledPrefix,
    }

    /// Ends every process this world started (their argv names its temp root), even when a test
    /// panics before its own cleanup.
    impl Drop for World {
        fn drop(&mut self) {
            let root = self.dir.path().display().to_string();
            for p in SystemOs.processes().unwrap_or_default() {
                if !p.zombie && p.args.contains(&root) {
                    SystemOs.signal(p.pid, wtm_supervisor::os::Sig::Kill);
                }
            }
        }
    }

    async fn world() -> World {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let rt = fixtures::sikarugir(&root.join("data"));
        let bins = fixtures::FakeWineBins::locate().unwrap();
        fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins).unwrap();
        let prefix = world_prefix(&root, &rt);
        std::fs::create_dir_all(prefix.pfx.as_path()).unwrap();
        let s = world_services(&root, &rt, &prefix).await;
        World { dir, s, rt, prefix }
    }

    /// The world's prefix at `root` (a pure function of the root and the runtime).
    fn world_prefix(root: &Path, rt: &InstalledRuntime) -> InstalledPrefix {
        fixtures::scratch_prefix(&root.join("prefixes"), "core", rt, SyncMode::Msync).unwrap()
    }

    /// A supervisor over the world at `root` (its journal, logs and Wine lock there), `prefix`
    /// attached: the world's own, a helper process's, or a later process's that finds their rows.
    async fn world_supervisor(
        root: &Path,
        rt: &InstalledRuntime,
        prefix: &InstalledPrefix,
    ) -> Supervisor {
        let data = DataRoot::custom(root.join("data"));
        let cfg = SupervisorConfig::new(
            fixtures::test_session(root),
            &data.data,
            &data.logs,
            wtm_catalog::compiled()
                .unwrap()
                .catalog()
                .signatures
                .clone(),
        )
        .with_lock(DevLockPolicy::At(root.join("wine.lock")))
        .with_timings(Timings {
            quiet_after_exit: Duration::from_millis(300),
            quiet_poll: Duration::from_millis(100),
            drain_grace: Duration::from_millis(500),
            quiet_wait: Duration::from_secs(2),
            ..Timings::default()
        });
        let sup = Supervisor::with_displays(
            cfg,
            std::sync::Arc::new(wtm_supervisor::os::SystemOs),
            wtm_supervisor::displays::SetDisplays::fixed(),
        );
        sup.attach(prefix, rt).await.unwrap();
        sup
    }

    /// `SystemOs`, except that a fake-wine process whose script has a `window` step owns a
    /// window on screen (as the supervisor's own T1 worlds see fake Wine).
    struct FakeWindows;

    impl Os for FakeWindows {
        fn spawn(
            &self,
            req: &wtm_supervisor::os::SpawnRequest<'_>,
        ) -> std::io::Result<Box<dyn wtm_supervisor::os::ChildProcess>> {
            SystemOs.spawn(req)
        }
        fn processes(&self) -> std::io::Result<Vec<wtm_supervisor::os::ProcInfo>> {
            SystemOs.processes()
        }
        fn process(&self, pid: i32) -> std::io::Result<Option<wtm_supervisor::os::ProcInfo>> {
            SystemOs.process(pid)
        }
        fn cwds(&self) -> std::io::Result<Vec<(i32, PathBuf)>> {
            SystemOs.cwds()
        }
        fn mappings(&self) -> std::io::Result<Vec<(i32, PathBuf)>> {
            SystemOs.mappings()
        }
        fn mappings_of(&self, pids: &[i32]) -> std::io::Result<Vec<(i32, PathBuf)>> {
            SystemOs.mappings_of(pids)
        }
        fn signal(&self, pid: i32, sig: wtm_supervisor::os::Sig) -> bool {
            SystemOs.signal(pid, sig)
        }
        fn signal_group(&self, pgid: i32, sig: wtm_supervisor::os::Sig) -> bool {
            SystemOs.signal_group(pgid, sig)
        }
        fn alive(&self, pid: i32) -> bool {
            SystemOs.alive(pid)
        }
        fn windows(&self) -> std::io::Result<Vec<wtm_supervisor::os::WindowInfo>> {
            Ok(SystemOs
                .processes()?
                .into_iter()
                .filter(|p| {
                    !p.zombie
                        && p.args.split_once("--fake ").is_some_and(|(_, script)| {
                            script.split([';', ',', ' ']).any(|s| s == "window")
                        })
                })
                .map(|p| wtm_supervisor::os::WindowInfo {
                    pid: p.pid,
                    layer: 0,
                    x: 0,
                    y: 0,
                    width: 640,
                    height: 480,
                    on_screen: true,
                })
                .collect())
        }
        fn screen_locked(&self) -> Option<bool> {
            Some(false)
        }
        fn frontmost_pid(&self) -> Option<i32> {
            None
        }
        fn app_identity(&self, _pid: i32) -> Option<wtm_supervisor::os::AppIdentity> {
            None
        }
        fn game_mode_status(&self) -> Option<wtm_supervisor::os::GameModeStatus> {
            None
        }
        fn server_lock_owner(&self, lock_file: &Path) -> Option<i32> {
            SystemOs.server_lock_owner(lock_file)
        }
    }

    /// [`world`] whose supervisor sees fake Wine's windows ([`FakeWindows`]).
    async fn world_with_windows() -> World {
        let w = world().await;
        let root = w.dir.path().to_path_buf();
        let data = DataRoot::custom(root.join("data"));
        let cfg = SupervisorConfig::new(
            fixtures::test_session(&root),
            &data.data,
            &data.logs,
            wtm_catalog::compiled()
                .unwrap()
                .catalog()
                .signatures
                .clone(),
        )
        .with_lock(DevLockPolicy::At(root.join("wine.lock")))
        .with_timings(Timings {
            quiet_after_exit: Duration::from_millis(300),
            quiet_poll: Duration::from_millis(100),
            drain_grace: Duration::from_millis(500),
            quiet_wait: Duration::from_secs(2),
            ..Timings::default()
        });
        let sup = Supervisor::with_displays(
            cfg,
            Arc::new(FakeWindows),
            wtm_supervisor::displays::SetDisplays::fixed(),
        );
        sup.attach(&w.prefix, &w.rt).await.unwrap();
        let mut w = w;
        w.s.seams = Seams::new()
            .with_launch_driver(Arc::new(sup.clone()))
            .with_prefix_processes(Arc::new(sup));
        w
    }

    /// The world's services at `root` over a supervisor of their own ([`world_supervisor`]).
    async fn world_services(
        root: &Path,
        rt: &InstalledRuntime,
        prefix: &InstalledPrefix,
    ) -> Services {
        let sup = world_supervisor(root, rt, prefix).await;
        let seams = Seams::new()
            .with_launch_driver(Arc::new(sup.clone()))
            .with_prefix_processes(Arc::new(sup));
        let bus = EventBus::new();
        Services {
            jobs: JobManager::new(bus.clone()),
            bus,
            root: DataRoot::custom(root.join("data")),
            seams,
        }
    }

    /// Steps whose plan runs a fake-wine script in the world's prefix (steps 1–2 are WP-1.4's
    /// and WP-1.3b's; step 3 is the product's).
    struct ScriptSteps<'a> {
        w: &'a World,
        script: Script,
        deadlines: Deadlines,
    }

    #[async_trait]
    impl LaunchSteps for ScriptSteps<'_> {
        type Shim = ();
        type Plan = LaunchPlan;

        async fn ensure_shim(&self, _req: &LaunchRequest) -> Result<(), CoreError> {
            Ok(())
        }

        async fn plan(&self, _req: &LaunchRequest, _shim: &()) -> Result<LaunchPlan, CoreError> {
            let mut p = plan_for(
                &self.w.prefix.meta.id,
                EnvSet::new(),
                self.w.rt.spec.artifact.clone(),
                self.script.program(),
            );
            p.game = None;
            p.deadlines = self.deadlines;
            Ok(p)
        }

        async fn start(
            &self,
            req: &LaunchRequest,
            plan: &LaunchPlan,
        ) -> Result<SessionId, CoreError> {
            start_planned(&self.w.s, req, plan).await
        }
    }

    /// The product composer over fake Wine: Sikarugir (fake binaries) at its canonical store root
    /// of the compiled catalog (provisioned by the testkit's fake provider), the supervisor wired
    /// with this user's session (the prefix service builds the template and clones it for this
    /// user), a PE copied as `crashtest.exe` (fake-wine imitates the test apps by file name).
    struct ProductWorld {
        w: World,
        exe: PathBuf,
        sup: Supervisor,
        rt: InstalledRuntime,
    }

    async fn product_world() -> ProductWorld {
        let w = world().await;
        let data = w.s.root.data.clone();
        let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
        let rt = fixtures::installed_runtime(&catalog, fixtures::SIKARUGIR, &|r| {
            Some(fixtures::artifact_root(&data, r))
        })
        .unwrap();
        let bins = fixtures::FakeWineBins::locate().unwrap();
        fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins).unwrap();
        let games = w.dir.path().join("games");
        std::fs::create_dir_all(&games).unwrap();
        let exe = games.join("crashtest.exe");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wtm-pe/tests/fixtures/scanfix/scanfix.exe"),
            &exe,
        )
        .unwrap();
        // The world's own supervisor, reused: same lock, same journal.
        let cfg = SupervisorConfig::new(
            wtm_supervisor::config::current_session().unwrap(),
            &w.s.root.data,
            &w.s.root.logs,
            wtm_catalog::compiled()
                .unwrap()
                .catalog()
                .signatures
                .clone(),
        )
        .with_lock(DevLockPolicy::At(w.dir.path().join("wine.lock")))
        .with_timings(Timings {
            quiet_after_exit: Duration::from_millis(300),
            quiet_poll: Duration::from_millis(100),
            drain_grace: Duration::from_millis(500),
            quiet_wait: Duration::from_secs(2),
            ..Timings::default()
        });
        let sup = Supervisor::with_displays(
            cfg,
            std::sync::Arc::new(wtm_supervisor::os::SystemOs),
            wtm_supervisor::displays::SetDisplays::fixed(),
        );
        let provider = wtm_testkit::fakes::FakeRuntimeProvider::with_catalog(
            catalog,
            &data,
            wtm_model::MacVersion::new(26, 6, 0),
        )
        .with_fake_binaries(bins);
        let mut w = w;
        w.s.seams = Seams::new()
            .with_launch_driver(Arc::new(sup.clone()))
            .with_prefix_processes(Arc::new(sup.clone()))
            .with_runtime_provider(Arc::new(provider));
        ProductWorld { w, exe, sup, rt }
    }

    fn test_shims(s: &Services) -> ShimWriter {
        ShimWriter::new(s.root.data.join("shims"))
            .with_namespace("io.github.dsgallups.wintomac.test")
            .without_registration()
    }

    fn product_req(exe: &Path) -> LaunchRequest {
        LaunchRequest {
            target: PlanTarget::Exe(exe.display().to_string()),
            ..exe_req(None)
        }
    }

    /// M4 contracts C2 and rule R2 (U6, decided 2026-11-09): the bench's launches and a
    /// `--diagnostics` launch plan with the Metal HUD and its log; a plain run, which asks for
    /// frame statistics too, plans neither. Without a supervisor `run_for_bench` refuses before
    /// anything is written, as `run` does.
    #[tokio::test]
    async fn sessions_bench_launches_plan_with_the_hud_log() {
        let pw = product_world().await;
        let s = &pw.w.s;
        let req = product_req(&pw.exe);
        let steps = BenchSteps(ProductSteps {
            s,
            shims: test_shims(s),
            gate: GatePolicy::default(),
        });
        let bench = steps.plan(&req, &None).await.unwrap();
        let plain = steps.0.plan(&req, &None).await.unwrap();
        let diagnostics = steps
            .0
            .plan(
                &LaunchRequest {
                    diagnostics: true,
                    ..product_req(&pw.exe)
                },
                &None,
            )
            .await
            .unwrap();
        let hud_env = |p: &LaunchPlan| {
            p.env
                .iter()
                .filter(|e| e.key.starts_with("MTL_HUD"))
                .map(|e| format!("{}={}", e.key, e.value))
                .collect::<Vec<_>>()
        };
        let both = ["MTL_HUD_ENABLED=1", "MTL_HUD_LOG_ENABLED=1"];
        for (what, c) in [("bench", &bench), ("diagnostics", &diagnostics)] {
            let t = &c.plan.telemetry;
            assert!(t.hud && t.hud_log, "{what}: {t:?}");
            assert_eq!(hud_env(&c.plan), both, "{what}");
        }
        // A plain run asks for frame statistics (A7), and R2 plans no HUD for it.
        assert!(req.options().frame_stats && !req.options().bench_hud_log);
        let t = &plain.plan.telemetry;
        assert!(!t.hud && !t.hud_log, "plain: {t:?}");
        assert_eq!(hud_env(&plain.plan), Vec::<String>::new(), "plain");
        assert_ne!(
            bench.plan.provenance.inputs_hash, plain.plan.provenance.inputs_hash,
            "the bench's HUD log is part of the inputs"
        );
        let bare = Services::for_tests(Seams::new());
        let e = run_for_bench(
            &bare,
            BenchLaunch {
                target: req.target.clone(),
                renderer: None,
                args: Vec::new(),
                timeout_s: Some(5),
            },
        )
        .await
        .unwrap_err();
        assert!(crate::is_not_implemented(&e), "{e:?}");
        let _ = &pw.w.dir;
    }

    /// M4 contracts D9: a request for no points is refused first; without the supervisor the
    /// series is not served (exit 3, as every sessions call).
    #[tokio::test]
    async fn sessions_frame_series_refuse_no_points_and_need_the_supervisor() {
        let s = Services::for_tests(Seams::new());
        let id = SessionId::new("01JC0000000000000000000001").unwrap();
        let e = session_frames(&s, id.clone(), 0).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput);
        let e = session_frames(&s, id, 200).await.unwrap_err();
        assert!(crate::is_not_implemented(&e));
    }

    /// D9's downsampling: equal buckets of consecutive frames, each the slowest of its bucket at
    /// its first frame's time.
    #[test]
    fn frame_points_keep_the_slowest_frame_of_each_bucket() {
        let mut iv = vec![10.0; 10];
        iv[3] = 50.0;
        let p = frame_points(&iv, 1_000, 4);
        assert_eq!(p.len(), 4, "{p:?}");
        assert_eq!(
            p.iter().map(|x| x.t_ms).collect::<Vec<_>>(),
            [1_000, 1_030, 1_100, 1_130]
        );
        assert_eq!(
            p.iter().map(|x| x.frame_milli).collect::<Vec<_>>(),
            [10_000, 50_000, 10_000, 10_000]
        );
        // More points than frames: one per frame.
        assert_eq!(frame_points(&iv, 0, 100).len(), 10);
        assert!(frame_points(&[], 0, 10).is_empty());
    }

    /// The frame cap the renderer env carries, whichever key the renderer reads.
    #[test]
    fn the_frame_cap_comes_from_the_renderer_env() {
        use wtm_model::{EnvSet, EnvSource};
        let env = |pairs: &[(&str, &str)]| {
            let mut e = EnvSet::new();
            for (k, v) in pairs {
                e.set(*k, *v, EnvSource::Plan).unwrap();
            }
            e
        };
        assert_eq!(max_fps_of(&env(&[])), None);
        assert_eq!(max_fps_of(&env(&[("D3DM_MAX_FPS", "60")])), Some(60));
        assert_eq!(max_fps_of(&env(&[("DXVK_FRAME_RATE", "0")])), None);
        assert_eq!(max_fps_of(&env(&[("DXVK_FRAME_RATE", "55")])), Some(55));
        assert_eq!(
            max_fps_of(&env(&[(
                "DXMT_CONFIG",
                "d3d11.metalSpatialUpscaleFactor=2;d3d11.preferredMaxFrameRate=40"
            )])),
            Some(40)
        );
        assert_eq!(
            max_fps_of(&env(&[(
                "DXVK_CONFIG",
                "dxgi.maxFrameRate=82;d3d9.maxFrameRate=82"
            )])),
            Some(82)
        );
    }

    /// D9: the native-feel view is the template's values changed by the plan's ops, with the
    /// env's frame cap and the HUD.
    #[test]
    fn the_native_feel_view_reads_the_plans_ops() {
        use wtm_model::{Hive, PrefixOp, RegData, RegOp};
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let mut plan = plan_for(
            &wtm_model::PrefixId::scratch("exe", "67e29fb3").unwrap(),
            EnvSet::new(),
            rt.spec.artifact.clone(),
            Script::new().exit(0).program(),
        );
        let plain = native_feel_view(&plan);
        assert_eq!(
            (
                plain.retina,
                plain.log_pixels,
                plain.option_is_alt,
                plain.command_is_ctrl
            ),
            (false, 96, true, false)
        );
        assert_eq!((plain.max_fps, plain.hud), (None, false));
        let reg = |key: &str, value: &str, data: RegData| {
            PrefixOp::Registry(RegOp {
                hive: Hive::User,
                key: key.into(),
                value: value.into(),
                data: Some(data),
            })
        };
        plan.prefix_ops = vec![
            reg(MAC_DRIVER, "RetinaMode", RegData::Sz("y".into())),
            reg(DESKTOP, "LogPixels", RegData::Dword(192)),
            reg(MAC_DRIVER, "LeftCommandIsCtrl", RegData::Sz("y".into())),
            reg(MAC_DRIVER, "LeftOptionIsAlt", RegData::Sz("n".into())),
        ];
        plan.env
            .set("DXVK_FRAME_RATE", "60", wtm_model::EnvSource::Plan)
            .unwrap();
        plan.telemetry.hud = true;
        let v = native_feel_view(&plan);
        assert_eq!(
            (v.retina, v.log_pixels, v.option_is_alt, v.command_is_ctrl),
            (true, 192, false, true)
        );
        assert_eq!((v.max_fps, v.hud), (Some(60), true));
    }

    /// A12: `inputs.json` is written verbatim and checked against the plan's `inputs_hash`; a
    /// file that does not hash to it is removed.
    #[test]
    fn recorded_inputs_hash_to_the_plan() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let catalog = wtm_catalog::compiled().unwrap().catalog().view().unwrap();
        let inputs = wtm_model::PlanInputs {
            kind: SessionKind::Game,
            game: None,
            scan: None,
            config: wtm_model::EffectiveConfig::builtin_defaults(),
            catalog,
            installed: wtm_model::InstalledSet::default(),
            prefix: None,
            steam: None,
            template_report: None,
            host: wtm_model::HostFacts {
                macos: wtm_model::MacVersion::new(26, 6, 0),
                macos_build: "25G83".into(),
                rosetta: true,
                cpu: wtm_model::CpuArch::Arm64,
                displays: Vec::new(),
                session: fixtures::test_session(d.path()),
                signing: wtm_model::SigningIdentity::AdHoc,
            },
            learned: None,
            learned_ran: Vec::new(),
            cursor: wtm_model::FallbackCursor::default(),
            shim: None,
            options: LaunchOptions::default(),
        };
        let mut plan = plan_for(
            &wtm_model::PrefixId::scratch("exe", "67e29fb3").unwrap(),
            EnvSet::new(),
            rt.spec.artifact.clone(),
            Script::new().exit(0).program(),
        );
        plan.provenance.inputs_hash = wtm_plan::inputs_hash(&inputs);
        write_recorded_inputs(d.path(), &inputs, &plan).unwrap();
        let back: wtm_model::RecordedInputs = serde_json::from_slice(
            &std::fs::read(d.path().join(wtm_model::RecordedInputs::FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(back.schema, 1);
        assert_eq!(back.inputs, inputs);
        plan.provenance.inputs_hash = wtm_model::Digest([9; 32]);
        let e = write_recorded_inputs(d.path(), &inputs, &plan).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Integrity, "{e:?}");
        assert!(!d.path().join(wtm_model::RecordedInputs::FILE).exists());
    }

    /// WP-4.2 task 13: the native-feel ops a plan carries (WP-4.1's planner emits them when a
    /// layer above the global one sets them) reach the game's prefix through step 4's reconcile,
    /// with no server running, and the next plan without them undoes them.
    #[tokio::test]
    async fn sessions_native_feel_ops_reach_the_prefix_and_are_undone() {
        use wtm_model::{Hive, PrefixOp, RegData, RegOp};
        let pw = product_world().await;
        let s = &pw.w.s;
        let req = product_req(&pw.exe);
        let job = crate::services::prefix::template_build(s, pw.rt.spec.artifact.id.clone(), false)
            .await
            .unwrap();
        s.jobs.wait(job.job).await.unwrap();
        let template = wtm_runtime::template::template_id(&pw.rt.spec.artifact);
        let tdir = wtm_runtime::template::template_dir(&s.root.data, &template);
        let mut report = wtm_prefix::template::read_report(&tdir).unwrap().unwrap();
        report.ready = true;
        wtm_prefix::template::write_report(&tdir, &report).unwrap();
        let mut plan = crate::services::library::launch_plan(
            s,
            req.target.clone(),
            None,
            Vec::new(),
            None,
            LaunchOptions::default(),
        )
        .await
        .unwrap();
        let d = crate::services::library::launch_drive_root(s, &req.target)
            .await
            .unwrap();
        let reg = |key: &str, value: &str, data: RegData| {
            PrefixOp::Registry(RegOp {
                hive: Hive::User,
                key: key.into(),
                value: value.into(),
                data: Some(data),
            })
        };
        plan.prefix_ops = vec![
            reg(MAC_DRIVER, "RetinaMode", RegData::Sz("y".into())),
            reg(DESKTOP, "LogPixels", RegData::Dword(192)),
        ];
        let p = crate::services::prefix::ensure_for_launch(s, &plan, Some(&d))
            .await
            .unwrap();
        let user_reg = || std::fs::read_to_string(p.pfx.as_path().join("user.reg")).unwrap();
        let applied = user_reg();
        assert!(applied.contains("\"RetinaMode\"=\"y\""), "{applied}");
        assert!(
            applied.contains("\"LogPixels\"=dword:000000c0"),
            "{applied}"
        );
        // `SessionView.native_feel` reads the same ops back from the plan.
        let v = native_feel_view(&plan);
        assert_eq!((v.retina, v.log_pixels), (true, 192));
        plan.prefix_ops.clear();
        crate::services::prefix::ensure_for_launch(s, &plan, Some(&d))
            .await
            .unwrap();
        let undone = user_reg();
        assert!(!undone.contains("\"RetinaMode\"=\"y\""), "{undone}");
        assert!(!undone.contains("\"LogPixels\"=dword:000000c0"), "{undone}");
        // R5 through the composer: a plan with native-feel ops is reconciled before the start,
        // and its `plan.json` is the plan as planned, ops kept and marked so, which is what
        // `sessions` shows.
        let steps = ProductSteps {
            s,
            shims: test_shims(s),
            gate: GatePolicy::default(),
        };
        let shim = steps.ensure_shim(&req).await.unwrap();
        let mut c = steps.plan(&req, &shim).await.unwrap();
        c.plan
            .prefix_ops
            .push(reg(MAC_DRIVER, "RetinaMode", RegData::Sz("y".into())));
        c.plan
            .prefix_ops
            .push(reg(DESKTOP, "LogPixels", RegData::Dword(192)));
        let id = steps.start_composed(&req, &c, None).await.unwrap();
        tokio::time::timeout(Duration::from_secs(60), session_wait(s, id.clone()))
            .await
            .unwrap()
            .unwrap();
        assert!(
            user_reg().contains("\"RetinaMode\"=\"y\""),
            "reconciled before the start"
        );
        let dir = journal(s)
            .get(&id)
            .unwrap()
            .unwrap()
            .dir
            .as_path()
            .to_path_buf();
        let planned: LaunchPlan =
            serde_json::from_slice(&std::fs::read(dir.join("plan.json")).unwrap()).unwrap();
        assert_eq!(
            planned.prefix_ops, c.plan.prefix_ops,
            "plan.json keeps the ops"
        );
        assert!(dir.join(PLANNED_FILE).exists());
        let view = || async {
            sessions_list(s)
                .await
                .unwrap()
                .into_iter()
                .find(|v| v.id == id)
                .unwrap()
                .native_feel
        };
        let nf = view().await.expect("native_feel of a marked plan.json");
        assert_eq!((nf.retina, nf.log_pixels), (true, 192));
        // A `plan.json` without the marker (a session from before WP-4.2: the started plan, its
        // ops cleared) shows no native-feel values rather than the defaults.
        std::fs::remove_file(dir.join(PLANNED_FILE)).unwrap();
        assert_eq!(view().await, None);
        let drained = pw.sup.drain().await.unwrap();
        assert!(drained.is_clean(), "{drained:?}");
        let _ = &pw.w.dir;
    }

    #[tokio::test]
    async fn sessions_product_steps_compose_shim_plan_prefix_prewarm_and_start() {
        let pw = product_world().await;
        let s = &pw.w.s;
        let req = product_req(&pw.exe);
        // The prefix the planner lays out, which step 3 creates and attaches.
        let preview = crate::services::library::launch_plan(
            s,
            req.target.clone(),
            None,
            Vec::new(),
            None,
            LaunchOptions::default(),
        )
        .await
        .unwrap();
        let steps = ProductSteps {
            s,
            shims: test_shims(s),
            gate: GatePolicy::default(),
        };
        // The runtime's template, ready (fake Wine passes the canaries only when `cargo xtask
        // testapps` built the programs the template copies).
        let job = crate::services::prefix::template_build(s, pw.rt.spec.artifact.id.clone(), false)
            .await
            .unwrap();
        s.jobs.wait(job.job).await.unwrap();
        let template = wtm_runtime::template::template_id(&pw.rt.spec.artifact);
        let tdir = wtm_runtime::template::template_dir(&s.root.data, &template);
        let mut report = wtm_prefix::template::read_report(&tdir).unwrap().unwrap();
        report.ready = true;
        wtm_prefix::template::write_report(&tdir, &report).unwrap();
        let t0 = std::time::Instant::now();
        let id = compose(&steps, &req).await.unwrap();
        let r = tokio::time::timeout(Duration::from_secs(60), session_wait(s, id.clone()))
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(r.outcome, Outcome::Crash { .. }), "{r:?}");
        assert_elapsed_before_the_quiet_period(r.elapsed, t0.elapsed());
        // Step 1's bundle is what step 2 planned and step 5 ran.
        let rec = journal(s).get(&id).unwrap().unwrap();
        let bundle = s.root.data.join(format!(
            "shims/crashtest-{}.app",
            pw.rt.spec.artifact.sha8()
        ));
        assert_eq!(
            rec.launch_model,
            wtm_model::LaunchModel::DirectShim {
                bundle: fixtures::path(&bundle)
            }
        );
        let plan: LaunchPlan =
            serde_json::from_slice(&std::fs::read(rec.dir.as_path().join("plan.json")).unwrap())
                .unwrap();
        assert_eq!(plan.prefix, preview.prefix);
        assert_eq!(plan.runtime, preview.runtime);
        // R5: `plan.json` is the plan as planned (its ops, reconciled before the start, kept),
        // marked so.
        assert_eq!(plan.prefix_ops, preview.prefix_ops);
        assert!(rec.dir.as_path().join(PLANNED_FILE).exists());
        // A12 outside the loop too: an `--exe` session records the inputs its plan came from.
        let recorded: wtm_model::RecordedInputs = serde_json::from_slice(
            &std::fs::read(rec.dir.as_path().join(wtm_model::RecordedInputs::FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            wtm_plan::inputs_hash(&recorded.inputs),
            plan.provenance.inputs_hash
        );
        assert!(bundle.join("Contents/Info.plist").is_file());
        // Step 3 made the planned prefix: a clone of the template, Scoped, `d:` on the program's
        // directory (the drive the plan's `D:\crashtest.exe` is on), no `z:`.
        let p = wtm_prefix::layout::load(&s.root.data.join("prefixes").join(plan.prefix.as_str()))
            .unwrap();
        assert_eq!(p.meta.template, template);
        assert_eq!(p.meta.role, wtm_model::PrefixRole::Scratch);
        let games = pw.exe.parent().unwrap();
        assert_eq!(
            p.meta.drives,
            wtm_model::DrivePolicy::Scoped {
                map: vec![wtm_model::DriveMap {
                    letter: wtm_model::DriveLetter::D,
                    target: fixtures::path(games),
                }]
            }
        );
        let dev = p.pfx.as_path().join("dosdevices");
        assert_eq!(std::fs::read_link(dev.join("d:")).unwrap(), games);
        assert!(std::fs::symlink_metadata(dev.join("z:")).is_err());
        assert_eq!(plan.program.exe.as_str(), "D:\\crashtest.exe");
        // Step 4 ran once through the PrefixHost and marked the bundle.
        let note = std::fs::read_to_string(s.root.logs.join(format!(
            "shims/prewarm-crashtest-{}.log",
            pw.rt.spec.artifact.sha8()
        )))
        .unwrap();
        assert!(
            note.contains("pre-warm of") && note.contains("done in"),
            "{note}"
        );
        let icon = wtm_pe::icon_from_file(&pw.exe).unwrap();
        let again = test_shims(s)
            .ensure(
                &ShimTarget::game("crashtest", "crashtest").unwrap(),
                &pw.rt,
                icon.as_ref(),
            )
            .unwrap();
        assert_eq!(again.change, wtm_shim::Change::Unchanged);
        assert!(again.prewarm.is_none(), "marked after the pre-warm");
        let drained = pw.sup.drain().await.unwrap();
        assert!(drained.is_clean(), "{drained:?}");
        let _ = &pw.w.dir;
    }

    /// A library game's shim that `ensure` has to rebuild (here a damaged one: its localized
    /// strings table is gone; a schema 1 bundle takes the same path) keeps the game's icon, in one
    /// rebuild. A library game passes no icon of its own, so step 1 reads the program's only when
    /// `wants_icon` asks; had it not asked, the repair would have put the placeholder on the game
    /// and the next launch would have rebuilt again for the icon (two new cdhashes, two TCC
    /// prompts; review of `fix/m3-shim-identity`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_rebuilt_library_shim_keeps_the_games_icon() {
        use std::os::unix::fs::MetadataExt as _;
        let pw = product_world().await;
        let s = &pw.w.s;
        let g = crate::services::library::game_add_local(
            s,
            crate::api::AddLocalGame {
                exe: pw.exe.display().to_string(),
                title: Some("Scan Fix".into()),
            },
        )
        .await
        .unwrap();
        let steps = ProductSteps {
            s,
            shims: test_shims(s),
            gate: GatePolicy::default(),
        };
        let req = LaunchRequest {
            target: PlanTarget::Game(g.id.clone()),
            ..exe_req(None)
        };
        let subject = launch_subject(s, &req).await.unwrap().unwrap();
        assert!(subject.icon.is_none(), "a library game passes no icon");
        let (target, rt) = (&subject.target, &subject.runtime);
        let icon_of = |b: &Path| {
            wtm_shim::info::read(&b.join("Contents/Info.plist"))
                .unwrap()
                .marker
                .unwrap()
                .icon_sha256
        };
        let inode = |b: &Path| {
            std::fs::metadata(b.join("Contents/Info.plist"))
                .unwrap()
                .ino()
        };

        let first = steps.ensure_shim(&req).await.unwrap().unwrap();
        let bundle = first.shim.bundle.as_path().to_path_buf();
        let icon = icon_of(&bundle);
        assert!(
            !steps.shims.wants_icon(target, rt),
            "the first launch gave the bundle the program's icon, not the placeholder"
        );

        std::fs::remove_file(
            bundle
                .join("Contents")
                .join(wtm_shim::info::LOCALIZED_STRINGS),
        )
        .unwrap();
        assert!(steps.shims.verify(target, rt).is_err());
        let damaged = inode(&bundle);
        let repaired = steps.ensure_shim(&req).await.unwrap().unwrap();
        assert_eq!(repaired.shim, first.shim, "the same bundle");
        assert_ne!(inode(&bundle), damaged, "rebuilt");
        assert_eq!(steps.shims.verify(target, rt), Ok(()));
        assert_eq!(icon_of(&bundle), icon, "the repair keeps the game's icon");

        let kept = inode(&bundle);
        steps.ensure_shim(&req).await.unwrap().unwrap();
        assert_eq!(
            inode(&bundle),
            kept,
            "one rebuild: the next launch keeps it"
        );
        let _ = &pw.w.dir;
    }

    /// The M3 sitting's Red Eclipse 2 failure (contract-changes "M3 sitting: host volume
    /// letters"), on fake Wine with a disk image mounted on the fake host the whole time.
    ///
    /// 1. The template is built with it mounted, and the first launch's pre-warm starts the
    ///    prefix's server under a mountmgr that takes `d:` for the image (`force=d`, which
    ///    Wine's own rules never do to a mapped `d:` with no `d::`). The fake's mountmgr is over
    ///    before the server serves, so the composer's hold right before the spawn comes after
    ///    it and the game opens `D:\crashtest.exe` (it crashes, as fake Wine's crashtest does)
    ///    instead of failing to open it (exit 53). Real Wine gives no such order; this checks
    ///    the re-assert step, not that it beats a real mountmgr.
    /// 2. The prefix is then left as the sitting found `g-red-eclipse-67e29fb3` and
    ///    `s-exe-67e29fb3` (`d:`/`d::` and `e:`/`e::` → images, their `"floppy"` types). The next
    ///    launch, with no pre-warm, heals it without a reset: `d:` is the program's directory,
    ///    the images are gone, the types too, and the game's own server start under Wine's rules
    ///    gives the image no letter.
    #[tokio::test]
    async fn a_mounted_disk_image_never_takes_the_launchs_d() {
        use wtm_testkit::fakewine::{HOST_VOLUMES_FILE, HostVolume};
        let pw = product_world().await;
        let s = &pw.w.s;
        let host = pw.w.dir.path().join(HOST_VOLUMES_FILE);
        let image = |n: u32, force: Option<char>| HostVolume {
            device: format!("/dev/rdisk-fake{n}s1").into(),
            mount: pw.w.dir.path().join(format!("Volumes/Bambu Connect {n}")),
            force,
        };
        std::fs::write(&host, format!("{}\n", image(4, Some('d')).line())).unwrap();
        let req = product_req(&pw.exe);
        let steps = ProductSteps {
            s,
            shims: test_shims(s),
            gate: GatePolicy::default(),
        };
        let job = crate::services::prefix::template_build(s, pw.rt.spec.artifact.id.clone(), false)
            .await
            .unwrap();
        s.jobs.wait(job.job).await.unwrap();
        let template = wtm_runtime::template::template_id(&pw.rt.spec.artifact);
        let tdir = wtm_runtime::template::template_dir(&s.root.data, &template);
        let mut report = wtm_prefix::template::read_report(&tdir).unwrap().unwrap();
        report.ready = true;
        wtm_prefix::template::write_report(&tdir, &report).unwrap();
        let letters = |pfx: &Path| -> Vec<char> {
            wtm_prefix::drives::mapped(pfx)
                .iter()
                .map(|(l, _)| l.as_char())
                .collect()
        };
        assert_eq!(letters(&tdir.join("pfx")), ['c', 'z']);
        let games = pw.exe.parent().unwrap().to_path_buf();

        let run = |n: usize| {
            let (steps, req) = (&steps, &req);
            async move {
                let id = compose(steps, req).await.unwrap();
                let r = tokio::time::timeout(Duration::from_secs(60), session_wait(s, id.clone()))
                    .await
                    .unwrap()
                    .unwrap();
                let rec = journal(s).get(&id).unwrap().unwrap();
                let log =
                    std::fs::read_to_string(rec.dir.as_path().join("wine.log")).unwrap_or_default();
                assert!(!log.contains("failed to open"), "launch {n}: {log}");
                assert!(
                    matches!(r.outcome, Outcome::Crash { .. }),
                    "launch {n}: {r:?}"
                );
                rec.prefix
            }
        };
        let id = run(1).await;
        let p = wtm_prefix::layout::load(&s.root.data.join("prefixes").join(id.as_str())).unwrap();
        let pfx = p.pfx.as_path().to_path_buf();
        let dev = pfx.join("dosdevices");
        let note = std::fs::read_to_string(s.root.logs.join(format!(
            "shims/prewarm-crashtest-{}.log",
            pw.rt.spec.artifact.sha8()
        )))
        .unwrap();
        assert!(note.contains("done in"), "the pre-warm ran: {note}");
        let sys = std::fs::read_to_string(pfx.join("system.reg")).unwrap();
        assert!(
            sys.contains("\"d:\"=\"floppy\""),
            "the forced mountmgr took d: at the pre-warm's server start"
        );
        assert_eq!(std::fs::read_link(dev.join("d:")).unwrap(), games);
        assert!(std::fs::symlink_metadata(dev.join("d::")).is_err());
        assert_eq!(letters(&pfx), ['c', 'd']);

        // 2. As the sitting left the prefixes, with the server gone.
        s.prefix_processes()
            .unwrap()
            .stop(&id, StopTarget::All, StopMode::Kill)
            .await
            .unwrap();
        std::fs::write(&host, format!("{}\n", image(4, None).line())).unwrap();
        for (name, to) in [
            ("d:", image(4, None).mount),
            ("d::", "/dev/rdisk-fake4s1".into()),
            ("e:", image(5, None).mount),
            ("e::", "/dev/rdisk-fake5s1".into()),
        ] {
            let _ = std::fs::remove_file(dev.join(name));
            std::os::unix::fs::symlink(to, dev.join(name)).unwrap();
        }
        let sys = std::fs::read_to_string(pfx.join("system.reg")).unwrap();
        std::fs::write(
            pfx.join("system.reg"),
            sys.replace("\"d:\"=\"floppy\"", "\"d:\"=\"floppy\"\n\"e:\"=\"floppy\""),
        )
        .unwrap();
        assert_eq!(run(2).await, id);
        assert_eq!(std::fs::read_link(dev.join("d:")).unwrap(), games);
        assert_eq!(letters(&pfx), ['c', 'd']);
        for c in 'e'..='z' {
            assert_eq!(
                std::fs::read_link(dev.join(format!("{c}::"))).unwrap(),
                Path::new(wtm_prefix::drives::RESERVED_TARGET),
                "{c}::"
            );
        }
        let types = wtm_prefix::OfflineHive::load(&pfx.join("system.reg"))
            .unwrap()
            .value_names(wtm_prefix::drives::TYPES_KEY)
            .len();
        assert_eq!(types, 0);
        let drained = pw.sup.drain().await.unwrap();
        assert!(drained.is_clean(), "{drained:?}");
        let _ = &pw.w.dir;
    }

    fn exe_req(timeout_s: Option<u32>) -> LaunchRequest {
        LaunchRequest {
            target: PlanTarget::Exe("/x/testapps/bin/crashtest.exe".into()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            args: Vec::new(),
            timeout_s,
        }
    }

    /// T8 at this level: `elapsed` is taken when the leader's exit is classified, before the
    /// quiet period (300 ms in these worlds) and the drain, so it trails the caller's wall time by
    /// at least that, and it stays under the 30 s first-window deadline. The absolute bound
    /// (<= 4 s) is asserted where the window probe is faked (`wtm-supervisor`'s
    /// `t1_crash_is_classified_within_4s_with_the_windows_code`) and in the Wine cases: these
    /// worlds use `SystemOs`, whose window probe held the watcher loop for 5.3 s under a full
    /// `cargo nextest run --workspace` on int/m1 (contract-changes "WP-1.5", Core answer).
    fn assert_elapsed_before_the_quiet_period(elapsed: Millis, wall: Duration) {
        assert!(
            Duration::from_millis(elapsed.0) + Duration::from_millis(300) <= wall,
            "elapsed {elapsed:?}, wall {wall:?}"
        );
        assert!(elapsed.0 < 30_000, "{elapsed:?}");
    }

    fn deadlines(first_window_ms: u64) -> Deadlines {
        Deadlines {
            first_window: Millis(first_window_ms),
            exit_grace: Millis(1000),
            ..Deadlines::default()
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_run_reports_the_outcome_keys_and_the_program_output() {
        let w = world().await;
        let steps = ScriptSteps {
            w: &w,
            script: Script::new()
                .print("app=crashtest")
                // A Vulkan renderer's record on stderr, which shares the log.
                .eprint("[mvk-info] MoltenVK version 1.4.2, supporting Vulkan version 1.4.357.")
                .eprint("\tThe following 154 Vulkan extensions are supported:")
                .eprint("\tVK_KHR_16bit_storage v1")
                .print("crashtest: dereferencing NULL (read)")
                .crash(),
            deadlines: deadlines(30_000),
        };
        let t0 = std::time::Instant::now();
        let id = compose(&steps, &exe_req(None)).await.unwrap();
        let r = tokio::time::timeout(Duration::from_secs(60), session_wait(&w.s, id.clone()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.session, id);
        assert_eq!(r.exe.as_deref(), Some("/x/testapps/bin/crashtest.exe"));
        assert_eq!(
            r.outcome,
            Outcome::Crash {
                code: -1_073_741_819,
                signature: Some(wtm_model::SignatureId::new("page-fault").unwrap()),
            }
        );
        assert_elapsed_before_the_quiet_period(r.elapsed, t0.elapsed());
        // A CLI has no app to hand activation from: `cli`, or `locked` with the screen locked.
        assert!(
            matches!(r.focus, FocusState::Cli | FocusState::ScreenLocked),
            "{:?}",
            r.focus
        );
        assert_eq!(
            r.program_output,
            ["app=crashtest", "crashtest: dereferencing NULL (read)"]
        );
        // The session dir lives under the log root, per program.
        let rec = journal(&w.s).get(&id).unwrap().unwrap();
        assert!(
            rec.dir
                .as_path()
                .starts_with(w.s.root.logs.join("sessions/crashtest"))
        );
        assert!(rec.dir.as_path().join("outcome.json").is_file());
        let _ = &w.dir;
    }

    /// A game's own output never reaches `run`'s stdout. In the 2026-11-08 sitting (C1, C5)
    /// `run steam:588430` and `run steam:356670` printed 406 and 344 of the game's lines after
    /// their keys (172 and 344 of them MoltenVK's detail lines, the rest Unity's and
    /// Steamworks'). Here fake Wine prints a game's lines on stdout and stderr, one of them
    /// shaped like a key of `run`'s; the report echoes none of them, and the session's `wine.log`
    /// keeps every one for diagnostics.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_run_of_a_game_echoes_none_of_its_output() {
        let w = world().await;
        let lines = [
            "[Steam Achievements] Stat: VaultsCreated=1",
            "[mvk-info] GPU device:",
            "\tmodel: Apple M4 Max",
            "outcome=crash",
            "Mono path[0] = 'S:/SteamLibrary/steamapps/common/Fallout Shelter/FalloutShelter_Data/Managed'",
        ];
        let steps = ScriptSteps {
            w: &w,
            script: Script::new()
                .print(lines[0])
                .eprint(lines[1])
                .eprint(lines[2])
                .print(lines[3])
                .print(lines[4])
                .exit(0),
            deadlines: deadlines(30_000),
        };
        let id = compose(&steps, &req()).await.unwrap();
        let r = tokio::time::timeout(Duration::from_secs(60), session_wait(&w.s, id.clone()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.outcome, Outcome::CleanExit { code: 0 });
        assert_eq!(r.exe, None, "a game, not `run --exe`");
        assert_eq!(r.program_output, Vec::<String>::new());
        let rec = journal(&w.s).get(&id).unwrap().unwrap();
        let log = std::fs::read_to_string(rec.log.as_path()).unwrap();
        for l in lines {
            assert!(log.lines().any(|x| x == l), "{l:?} not in wine.log:\n{log}");
        }
        let _ = &w.dir;
    }

    /// Only the gate's record is a note: a `SteamNotReady` read from a game's own log (a DRM
    /// signature) has none, and neither has any other outcome.
    #[test]
    fn the_steam_gates_record_is_the_only_note() {
        let gated = "--- wintomac: the Steam gate stopped this launch after 60012 ms: no sign-in\n";
        assert_eq!(
            gate_note(&Outcome::SteamNotReady, gated).as_deref(),
            Some("the Steam gate stopped this launch after 60012 ms: no sign-in")
        );
        assert_eq!(gate_note(&Outcome::NoWindow, gated), None);
        let ran = "--- wintomac: log capped\n[S_API FAIL] SteamAPI_Init() failed\n";
        assert_eq!(gate_note(&Outcome::SteamNotReady, ran), None);
        assert_eq!(gate_note(&Outcome::SteamNotReady, ""), None);
    }

    /// Loop steps over the world's fake Wine: attempt `i` runs `scripts[i]` on a plan whose chain
    /// is `chain` at the cursor's next step; a renderer-class crash advances to the next step with
    /// one `FallbackAdvanced`, a DRM line never advances (the rules WP-4.1's `after_attempt`
    /// applies, here inline so the loop itself is what is tested).
    /// What [`ScriptLoop::after`] says after an attempt.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Rule {
        /// A crash moves to the chain's next renderer (WP-4.1's rule, in short); anything else
        /// keeps the attempt.
        CrashAdvances,
        /// Every outcome moves on (the loop's own bounds and stops are what end it).
        AlwaysNext,
        /// The attempt is rerouted to the Steam prefix.
        Reroute,
    }

    #[derive(Clone)]
    struct ScriptLoop {
        s: Services,
        prefix: wtm_model::PrefixId,
        runtime: wtm_model::ArtifactRef,
        scripts: Arc<Vec<Script>>,
        chain: Arc<Vec<RendererId>>,
        rule: Rule,
        /// This attempt's start fails.
        fail_start: Option<u8>,
        /// The attempts after the first take this long to start (shim, plan, probe, prefix).
        start_delay: Duration,
        /// A window plus this long is a running win (120 s in the product).
        win_after: Duration,
        /// The running wins recorded, and what each `after` was told.
        wins: Arc<Mutex<Vec<SessionId>>>,
        told: Arc<Mutex<Vec<bool>>>,
    }

    #[async_trait]
    impl LoopSteps for ScriptLoop {
        fn services(&self) -> &Services {
            &self.s
        }

        async fn start(
            &self,
            req: &LaunchRequest,
            cursor: wtm_model::FallbackCursor,
            index: u8,
            play: Option<&SessionId>,
        ) -> Result<Attempted, CoreError> {
            if index > 0 {
                tokio::time::sleep(self.start_delay).await;
            }
            if self.fail_start == Some(index) {
                return Err(CoreError::internal("the test's start failed"));
            }
            let script = self.scripts[usize::from(index).min(self.scripts.len() - 1)].clone();
            let mut plan = plan_for(
                &self.prefix,
                EnvSet::new(),
                self.runtime.clone(),
                script.program(),
            );
            plan.game = None;
            plan.deadlines = Deadlines {
                first_window: Millis(30_000),
                exit_grace: Millis(1000),
                ..Deadlines::default()
            };
            plan.chain = self
                .chain
                .iter()
                .map(|r| wtm_model::RendererChoice {
                    renderer: r.clone(),
                    vulkan_driver: None,
                    strategy: wtm_model::InstallStrategy::EnvOnly {},
                    api_switch: Vec::new(),
                    why: wtm_model::Layer::Global,
                })
                .collect();
            plan.chosen = u8::try_from(cursor.attempts.len().min(self.chain.len() - 1)).unwrap();
            let session = start_spawn_with(
                &self.s,
                req,
                &plan,
                Recorded {
                    attempt: Some(AttemptMark { index, play }),
                    ..Recorded::default()
                },
            )
            .await?;
            Ok(Attempted {
                session,
                plan,
                learn: None,
                api: None,
                cursor,
            })
        }

        fn running_win(&self, a: &Attempted) -> Result<bool, CoreError> {
            self.wins.lock().unwrap().push(a.session.clone());
            Ok(true)
        }

        fn running_win_after(&self) -> Duration {
            self.win_after
        }

        fn after(
            &self,
            a: &Attempted,
            record: &OutcomeRecord,
            _windowed: bool,
            win_recorded: bool,
        ) -> Result<wtm_plan::LoopStep, CoreError> {
            self.told.lock().unwrap().push(win_recorded);
            let renderer = a.plan.chosen_choice().unwrap().renderer.clone();
            let mut cursor = a.cursor.clone();
            cursor.attempts.push(wtm_model::Attempt {
                chosen: a.plan.chosen,
                renderer: renderer.clone(),
                outcome: record.outcome.clone(),
            });
            let next = usize::from(a.plan.chosen) + 1;
            let advance = match (self.rule, &record.outcome) {
                (Rule::AlwaysNext, _) => wtm_model::Advance::Next {
                    chosen: u8::try_from(next.min(self.chain.len() - 1)).unwrap(),
                },
                (Rule::Reroute, _) => wtm_model::Advance::RerouteToSteam,
                (Rule::CrashAdvances, Outcome::Crash { .. }) if next < self.chain.len() => {
                    wtm_model::Advance::Next {
                        chosen: u8::try_from(next).unwrap(),
                    }
                }
                _ => wtm_model::Advance::Keep,
            };
            // As the product's turn does (`learned::after_attempt`): an advance to another
            // renderer is announced, from the turn, naming the attempt that ended.
            if let wtm_model::Advance::Next { chosen } = advance {
                let to = self.chain[usize::from(chosen)].clone();
                if to != renderer {
                    self.s
                        .bus
                        .emit(CoreEvent::Session(SessionEvent::FallbackAdvanced {
                            session: record.session.clone(),
                            from: renderer.clone(),
                            to,
                            reason: "test".into(),
                            attempt: u8::try_from(cursor.attempts.len()).ok(),
                        }));
                }
            }
            Ok(wtm_plan::LoopStep {
                advance,
                cursor,
                verdict: None,
                toast: None,
            })
        }
    }

    fn script_loop(w: &World, scripts: Vec<Script>) -> ScriptLoop {
        ScriptLoop {
            s: w.s.clone(),
            prefix: w.prefix.meta.id.clone(),
            runtime: w.rt.spec.artifact.clone(),
            scripts: Arc::new(scripts),
            chain: Arc::new(vec![
                RendererId::new("dxmt-0.80").unwrap(),
                RendererId::new("dxvk-macos-1.10.3").unwrap(),
            ]),
            rule: Rule::CrashAdvances,
            fail_start: None,
            start_delay: Duration::ZERO,
            win_after: Duration::from_secs(3600),
            wins: Arc::default(),
            told: Arc::default(),
        }
    }

    fn crash() -> Script {
        Script::new()
            .print("crashtest: dereferencing NULL (read)")
            .crash()
    }

    /// The sessions the journal holds (every attempt of the world's Plays).
    fn journaled(w: &World) -> Vec<SessionRecord> {
        journal(&w.s).list().unwrap()
    }

    /// Waits for a Play's report (bounded).
    async fn wait_play(w: &World, id: &SessionId, secs: u64) -> RunReport {
        tokio::time::timeout(Duration::from_secs(secs), session_wait(&w.s, id.clone()))
            .await
            .expect("the loop ended in time")
            .unwrap()
    }

    /// WP-4.2 task 1 (M4 contracts E8): a crash on `chain[0]` starts attempt 1 on `chain[1]`,
    /// each attempt its own session with `attempt=` in its `outcome.json` and the Play's id in
    /// its dir; waiting on either attempt's id reports the last attempt with both attempts and
    /// `fallback=`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_the_loop_advances_once_and_reports_every_attempt() {
        let w = world().await;
        let steps = script_loop(&w, vec![crash(), Script::new().print("second").exit(0)]);
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        let r = wait_play(&w, &first, 90).await;
        assert_ne!(r.session, first, "the report is the last attempt's");
        assert_eq!(r.outcome, Outcome::CleanExit { code: 0 });
        assert_eq!(r.attempt, Some(1));
        assert_eq!(r.attempts.len(), 2, "{:?}", r.attempts);
        assert!(matches!(r.attempts[0].outcome, Outcome::Crash { .. }));
        let (from, to) = r.fallback().unwrap();
        assert_eq!(
            (from.as_str(), to.as_str()),
            ("dxmt-0.80", "dxvk-macos-1.10.3")
        );
        let first_rec = journal(&w.s).get(&first).unwrap().unwrap();
        assert_eq!(first_rec.outcome.unwrap().attempt, Some(0));
        let second = journal(&w.s).get(&r.session).unwrap().unwrap();
        assert_eq!(
            std::fs::read_to_string(second.dir.as_path().join(PLAY_FILE)).unwrap(),
            first.as_str()
        );
        assert!(first_rec.dir.as_path().join(LOOP_DONE_FILE).exists());
        assert_eq!(journaled(&w).len(), 2);
        // Waiting on the second attempt's id gives the same report.
        let again = session_wait(&w.s, r.session.clone()).await.unwrap();
        assert_eq!(again.session, r.session);
        assert_eq!(again.attempts.len(), 2);
        // Another process (no loop in its registry) follows the attempts' markers to the same
        // report.
        let (last, attempts) = follow_foreign_loop(&w.s, first.clone()).await.unwrap();
        assert_eq!(last, r.session);
        assert_eq!(attempts.len(), 2, "{attempts:?}");
    }

    /// An attempt that keeps its renderer ends the loop after one attempt, which is still listed
    /// (M4 contracts E8, cli.md `attempts=`: the loop ran). Here a Steamworks DRM line classifies
    /// as `steam_not_ready`, not a crash, so the double's crash rule keeps it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_the_loop_keeps_a_drm_outcome() {
        let w = world().await;
        let steps = script_loop(
            &w,
            vec![
                Script::new()
                    .print("[S_API FAIL] SteamAPI_Init() failed; SteamAPI_IsSteamRunning() failed.")
                    .exit(1),
            ],
        );
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        let r = wait_play(&w, &first, 60).await;
        assert_eq!(r.session, first);
        assert_eq!(r.attempt, Some(0));
        assert_eq!(r.attempts.len(), 1, "{:?}", r.attempts);
        assert_eq!(r.attempts[0].renderer.as_str(), "dxmt-0.80");
        assert!(r.fallback().is_none());
        assert_eq!(journaled(&w).len(), 1);
    }

    /// §10.5 (WP-4.1's R3): an attempt alive at its first window plus the win time has its win
    /// recorded while it runs, once, and its turn is told so (`Finished.win_recorded`); an
    /// attempt without a window, or one that ends first, records none.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_a_running_win_is_recorded_once_at_the_window_plus_the_win_time() {
        let w = world_with_windows().await;
        let steps = ScriptLoop {
            win_after: Duration::from_millis(800),
            ..script_loop(&w, vec![Script::new().window().sleep_ms(4_000).exit(0)])
        };
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        let r = wait_play(&w, &first, 60).await;
        assert_eq!(r.outcome, Outcome::CleanExit { code: 0 });
        assert_eq!(*steps.wins.lock().unwrap(), std::slice::from_ref(&first));
        assert_eq!(*steps.told.lock().unwrap(), [true]);
        // No window: no running win.
        let w2 = world().await;
        let steps = ScriptLoop {
            win_after: Duration::from_millis(800),
            ..script_loop(&w2, vec![Script::new().sleep_ms(3_000).exit(0)])
        };
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        wait_play(&w2, &first, 60).await;
        assert!(steps.wins.lock().unwrap().is_empty());
        assert_eq!(*steps.told.lock().unwrap(), [false]);
    }

    /// The loop never spins: a turn that always moves on ends after `MAX_ATTEMPTS` attempts.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_the_loop_stops_at_its_attempt_bound() {
        let w = world().await;
        let steps = ScriptLoop {
            rule: Rule::AlwaysNext,
            ..script_loop(&w, vec![crash()])
        };
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        let r = wait_play(&w, &first, 120).await;
        assert_eq!(r.attempt, Some(MAX_ATTEMPTS - 1));
        assert_eq!(r.attempts.len(), usize::from(MAX_ATTEMPTS));
        assert_eq!(journaled(&w).len(), usize::from(MAX_ATTEMPTS));
    }

    /// `RerouteToSteam` records the route (the next Play takes it) and starts nothing here.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_a_reroute_starts_no_second_attempt() {
        let w = world().await;
        let steps = ScriptLoop {
            rule: Rule::Reroute,
            ..script_loop(&w, vec![crash(), Script::new().exit(0)])
        };
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        let r = wait_play(&w, &first, 60).await;
        assert_eq!(r.session, first);
        assert_eq!(journaled(&w).len(), 1);
    }

    /// A next attempt that cannot start ends the loop with one "Needs attention" notice; the
    /// report is the attempt that ran.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_a_next_attempt_that_cannot_start_needs_attention() {
        let w = world().await;
        let events = wtm_testkit::fakes::RecordingSink::new();
        w.s.bus.add(events.clone());
        let steps = ScriptLoop {
            rule: Rule::AlwaysNext,
            fail_start: Some(1),
            ..script_loop(&w, vec![crash(), Script::new().exit(0)])
        };
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        let r = wait_play(&w, &first, 60).await;
        assert_eq!(r.session, first);
        assert!(matches!(r.outcome, Outcome::Crash { .. }), "{r:?}");
        let notices = events
            .events()
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    CoreEvent::Notice(wtm_model::Notice {
                        code: wtm_model::NoticeCode::NeedsAttention,
                        ..
                    })
                )
            })
            .count();
        assert_eq!(notices, 1);
        assert_eq!(journaled(&w).len(), 1);
    }

    /// Finding 18 (§7.6): a crashed attempt the loop recovers from has its `Exited` published
    /// after its turn's `FallbackAdvanced`, so the app can leave out its crash note; every
    /// attempt still gets exactly one `Exited`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_a_recovered_attempt_ends_after_its_fallback() {
        let w = world().await;
        let events = wtm_testkit::fakes::RecordingSink::new();
        w.s.bus.add(events.clone());
        let steps = script_loop(&w, vec![crash(), Script::new().exit(0)]);
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        let r = wait_play(&w, &first, 90).await;
        assert_ne!(r.session, first);
        let exited = |e: &CoreEvent| matches!(e, CoreEvent::Session(SessionEvent::Exited { .. }));
        // The last attempt's `Exited` may come after the report (released before it was sent).
        eventually_async("an Exited per attempt", Duration::from_secs(10), || {
            events.events().iter().filter(|e| exited(e)).count() >= 2
        })
        .await;
        let all = events.events();
        assert_eq!(all.iter().filter(|e| exited(e)).count(), 2, "{all:?}");
        let advanced = all
            .iter()
            .position(|e| {
                matches!(e, CoreEvent::Session(SessionEvent::FallbackAdvanced { session, .. })
                    if *session == first)
            })
            .expect("the loop announced its advance");
        let ended = all
            .iter()
            .position(|e| {
                matches!(e, CoreEvent::Session(SessionEvent::Exited { session, .. })
                    if *session == first)
            })
            .expect("the first attempt's Exited");
        assert!(advanced < ended, "Exited came first: {all:?}");
    }

    /// Finding 18: a loop attempt's sink holds its `Exited` until it is opened, in either order,
    /// publishes it exactly once, and passes every other event at once; [`release_exit`] opens
    /// a registered sink, and an unknown id is a no-op.
    #[test]
    fn sessions_a_held_exit_is_published_once_either_order() {
        let rec = wtm_testkit::fakes::RecordingSink::new();
        let exited = |n: u8| {
            CoreEvent::Session(SessionEvent::Exited {
                session: SessionId::new(format!("01JC000000000000000000000{n}")).unwrap(),
                outcome: Outcome::CleanExit { code: 0 },
            })
        };
        // (a) Exited first, then the turn: held, then published once.
        let a = LoopAttemptSink::new(rec.clone());
        a.emit(exited(1));
        assert_eq!(rec.events().len(), 0, "held until its turn");
        a.open();
        assert_eq!(rec.events(), vec![exited(1)]);
        a.open();
        assert_eq!(rec.events().len(), 1, "published once");
        // (b) The turn first, then Exited: let through as it comes.
        rec.clear();
        let b = LoopAttemptSink::new(rec.clone());
        b.open();
        b.emit(exited(2));
        assert_eq!(rec.events(), vec![exited(2)]);
        // (c) Anything else passes at once, held or not.
        rec.clear();
        let c = LoopAttemptSink::new(rec.clone());
        let id = SessionId::new("01JC0000000000000000000003").unwrap();
        let state = CoreEvent::Session(SessionEvent::State {
            session: id.clone(),
            game: None,
            state: SessionState::Exited {
                outcome: Outcome::CleanExit { code: 0 },
            },
        });
        c.emit(state.clone());
        assert_eq!(rec.events(), vec![state]);
        // (d) Through the registry: a held Exited is published by `release_exit`, once.
        rec.clear();
        attempt_sinks()
            .lock()
            .unwrap()
            .insert(id.clone(), c.clone());
        c.emit(exited(3));
        assert_eq!(rec.events().len(), 0);
        release_exit(&id);
        assert_eq!(rec.events(), vec![exited(3)]);
        assert!(!attempt_sinks().lock().unwrap().contains_key(&id));
        release_exit(&id);
        assert_eq!(rec.events().len(), 1);
    }

    /// A stop by the first attempt's id ends the loop although its turn says to move on: no
    /// second attempt is journaled, and the report is the stopped attempt's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_a_stop_ends_the_loop() {
        let w = world().await;
        let steps = ScriptLoop {
            rule: Rule::AlwaysNext,
            ..script_loop(&w, vec![Script::hangs(), Script::new().exit(0)])
        };
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        session_stop(&w.s, first.clone(), StopModeDto::Force)
            .await
            .unwrap();
        let r = wait_play(&w, &first, 60).await;
        assert_eq!(r.session, first);
        assert_eq!(r.outcome, Outcome::StoppedByUser);
        assert_eq!(journaled(&w).len(), 1, "no next attempt after a stop");
    }

    /// A stop by the second attempt's id, while it runs, stops it and ends the loop.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_a_stop_of_a_later_attempt_ends_the_loop() {
        let w = world().await;
        let steps = ScriptLoop {
            rule: Rule::AlwaysNext,
            ..script_loop(&w, vec![crash(), Script::hangs(), Script::new().exit(0)])
        };
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        let l = loop_of(&first).unwrap();
        eventually_async("the second attempt", Duration::from_secs(60), || {
            let st = l.snapshot();
            st.sessions.len() == 2
                && journal(&w.s)
                    .get(&st.sessions[1])
                    .ok()
                    .flatten()
                    .is_some_and(|r| r.is_live())
        })
        .await;
        let second = l.snapshot().sessions[1].clone();
        session_stop(&w.s, second.clone(), StopModeDto::Force)
            .await
            .unwrap();
        let r = wait_play(&w, &first, 60).await;
        assert_eq!(r.session, second);
        assert_eq!(r.outcome, Outcome::StoppedByUser);
        assert_eq!(journaled(&w).len(), 2);
    }

    /// A stop that lands between two attempts (the first has ended, the next is being started)
    /// ends the loop: the next attempt never runs on its own (it would hang here).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_a_stop_between_attempts_ends_the_loop() {
        let w = world().await;
        let steps = ScriptLoop {
            rule: Rule::AlwaysNext,
            start_delay: Duration::from_secs(2),
            ..script_loop(&w, vec![crash(), Script::hangs()])
        };
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        eventually_async("the first attempt's end", Duration::from_secs(60), || {
            ended(&journal(&w.s), &first)
        })
        .await;
        // Between attempts the Play still holds its slot ("Stop X and start Y?").
        let pending: Vec<SessionId> = loops_between_attempts(&journal(&w.s))
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(pending, std::slice::from_ref(&first));
        session_stop(&w.s, first.clone(), StopModeDto::Force)
            .await
            .unwrap();
        assert!(loops_between_attempts(&journal(&w.s)).is_empty());
        let r = wait_play(&w, &first, 60).await;
        assert_ne!(r.outcome, Outcome::CleanExit { code: 0 });
        assert!(
            journaled(&w).iter().all(|r| !r.is_live()),
            "nothing runs after the stop"
        );
    }

    /// A stop from another process (no loop in its registry) leaves the loop's stop marker and
    /// stops the live attempt; the loop ends.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_a_stop_from_another_process_ends_the_loop() {
        let w = world().await;
        let steps = ScriptLoop {
            rule: Rule::AlwaysNext,
            ..script_loop(&w, vec![crash(), Script::hangs(), Script::new().exit(0)])
        };
        let first = play_loop(&steps, exe_req(None)).await.unwrap();
        let l = loop_of(&first).unwrap();
        eventually_async("the second attempt", Duration::from_secs(60), || {
            let st = l.snapshot();
            st.sessions.len() == 2
                && journal(&w.s)
                    .get(&st.sessions[1])
                    .ok()
                    .flatten()
                    .is_some_and(|r| r.is_live())
        })
        .await;
        // What another process finds: the loop by the first attempt's id, its live attempt.
        let fl = foreign_loop(&journal(&w.s), &first).unwrap().unwrap();
        assert_eq!(fl.attempts.len(), 2);
        assert_eq!(
            fl.live().map(|r| r.id.clone()),
            Some(l.snapshot().sessions[1].clone())
        );
        assert!(!fl.over());
        // Its stop, without this process's registry.
        loops().lock().unwrap().retain(|_, v| !Arc::ptr_eq(v, &l));
        session_stop(&w.s, first.clone(), StopModeDto::Force)
            .await
            .unwrap();
        assert!(fl.dir.join(LOOP_STOP_FILE).exists());
        let st = tokio::time::timeout(Duration::from_secs(60), l.done())
            .await
            .unwrap();
        assert_eq!(st.sessions.len(), 2);
        assert_eq!(st.attempts.last().unwrap().outcome, Outcome::StoppedByUser);
        assert!(
            foreign_loop(&journal(&w.s), &first)
                .unwrap()
                .unwrap()
                .over()
        );
    }

    /// §10.6 through M4 contracts C2: a probe runs in a throwaway clone of the game's prefix,
    /// never in the prefix itself, and the clone goes whatever happened. Here
    /// `library::probe_plan` refuses (no renderer in this world's store), so the probe does not
    /// run (the launch then goes on as planned) and the clone is discarded. A probe that runs is
    /// `learned::probe_game`'s run (WP-4.1's tests) and WP-4.9's real-Wine proof.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_a_probe_runs_in_a_throwaway_clone_that_goes() {
        let pw = product_world().await;
        let s = &pw.w.s;
        let req = product_req(&pw.exe);
        let job = crate::services::prefix::template_build(s, pw.rt.spec.artifact.id.clone(), false)
            .await
            .unwrap();
        s.jobs.wait(job.job).await.unwrap();
        let template = wtm_runtime::template::template_id(&pw.rt.spec.artifact);
        let tdir = wtm_runtime::template::template_dir(&s.root.data, &template);
        let mut report = wtm_prefix::template::read_report(&tdir).unwrap().unwrap();
        report.ready = true;
        wtm_prefix::template::write_report(&tdir, &report).unwrap();
        // The program's own prefix, made by a run of it.
        let steps = ProductSteps {
            s,
            shims: test_shims(s),
            gate: GatePolicy::default(),
        };
        let id = compose(&steps, &req).await.unwrap();
        let r = tokio::time::timeout(Duration::from_secs(60), session_wait(s, id.clone()))
            .await
            .unwrap()
            .unwrap();
        let prefix = journal(s).get(&id).unwrap().unwrap().prefix;
        let drained = pw.sup.drain().await.unwrap();
        assert!(drained.is_clean(), "{drained:?}");
        let _ = r;
        let case = wtm_plan::probe::ProbeCase {
            key: wtm_plan::probe::ProbeKey {
                renderer: RendererId::new("dxmt-0.80").unwrap(),
                vulkan_driver: None,
                api: wtm_model::GfxApi::D3d11,
                bitness: wtm_model::Bitness::X64,
                artifacts: wtm_model::Digest([0; 32]),
                macos_build: "25G0".into(),
            },
            canary: wtm_model::CanaryId::new("probe-d3d11tri-dxmt-0.80").unwrap(),
            app: "d3d11tri.exe".into(),
            args: Vec::new(),
        };
        let probes = || -> Vec<String> {
            std::fs::read_dir(s.root.data.join("prefixes"))
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("s-probe-"))
                .collect()
        };
        assert!(probes().is_empty());
        // The probe's plan for a program the planner cannot route on D3D11 here (no renderer in
        // the store): it fails after the clone was made, which must still go.
        let e = run_probe(s, &req, case, &prefix).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported, "{e:?}");
        assert!(
            probes().is_empty(),
            "the clone was discarded: {:?}",
            probes()
        );
        assert!(s.root.data.join("prefixes").join(prefix.as_str()).is_dir());
        let drained = pw.sup.drain().await.unwrap();
        assert!(drained.is_clean(), "{drained:?}");
        let _ = &pw.w.dir;
    }

    /// A8: the runtime of a `RuntimeNotInstalled` is found behind a `CoreError`, whether the
    /// planner's error came as itself or inside `wtm_plan::Error`.
    #[test]
    fn a_runtime_not_installed_is_found_behind_the_error() {
        let id = wtm_model::ArtifactId::new("runtime/dappermint-11.0").unwrap();
        let e = CoreError::from(wtm_model::PlanError::RuntimeNotInstalled(id.clone()));
        assert_eq!(runtime_not_installed(&e), Some(id.clone()));
        let e = CoreError::from(wtm_plan::Error::Plan(
            wtm_model::PlanError::RuntimeNotInstalled(id.clone()),
        ));
        assert_eq!(runtime_not_installed(&e), Some(id.clone()));
        let e = CoreError::internal("planning failed").with_source(wtm_plan::Error::Plan(
            wtm_model::PlanError::RuntimeNotInstalled(id.clone()),
        ));
        assert_eq!(runtime_not_installed(&e), Some(id.clone()));
        let e = CoreError::from(wtm_model::PlanError::ArtifactMissing(id));
        assert_eq!(runtime_not_installed(&e), None);
        assert_eq!(runtime_not_installed(&CoreError::internal("x")), None);
    }

    /// A refused launch names each rejected renderer and why in its detail, whether the
    /// planner's error came as itself or inside `wtm_plan::Error`; kind and message stay.
    #[test]
    fn a_no_viable_renderer_names_each_rejection() {
        let err = wtm_model::PlanError::NoViableRenderer {
            api: wtm_model::GfxApi::OpenGl,
            rejected: vec![
                wtm_model::Rejection {
                    renderer: wtm_model::RendererId::new("winemetalgl-3.9.0").unwrap(),
                    reason: wtm_model::RejectReason::NotInstalled {
                        artifact: wtm_model::ArtifactId::new("renderer/winemetalgl-3.9.0").unwrap(),
                    },
                },
                wtm_model::Rejection {
                    renderer: wtm_model::RendererId::new("apple-gl").unwrap(),
                    reason: wtm_model::RejectReason::ValidationFailed { canary: None },
                },
            ],
        };
        let want = Some("rejected: winemetalgl-3.9.0=not_installed, apple-gl=validation_failed");
        for (i, e) in [
            CoreError::from(err.clone()),
            CoreError::from(wtm_plan::Error::Plan(err.clone())),
        ]
        .into_iter()
        .enumerate()
        {
            let e = with_rejections(e);
            assert_eq!(e.detail.as_deref(), want, "case {i}");
            assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported, "case {i}");
            assert_eq!(
                e.message, "no viable renderer for opengl: 2 candidates rejected",
                "case {i}"
            );
        }
        let e = with_rejections(
            CoreError::internal("x").with_source(wtm_plan::Error::Plan(err.clone())),
        );
        assert_eq!(e.detail.as_deref(), want);
        assert_eq!(e.kind, wtm_model::ErrorKind::Internal);
    }

    /// `with_rejections` leaves every other error, an empty rejection list and an existing
    /// detail alone, and keeps the source, so the A8 retry still sees through it.
    #[test]
    fn with_rejections_leaves_other_errors_alone() {
        let id = wtm_model::ArtifactId::new("runtime/dappermint-11.0").unwrap();
        let rni = with_rejections(CoreError::from(wtm_model::PlanError::RuntimeNotInstalled(
            id.clone(),
        )));
        assert_eq!(rni.detail, None);
        assert_eq!(runtime_not_installed(&rni), Some(id));
        assert_eq!(with_rejections(CoreError::internal("x")).detail, None);
        let empty = wtm_model::PlanError::NoViableRenderer {
            api: wtm_model::GfxApi::D3d11,
            rejected: Vec::new(),
        };
        assert_eq!(with_rejections(CoreError::from(empty)).detail, None);
        let nvr = wtm_model::PlanError::NoViableRenderer {
            api: wtm_model::GfxApi::OpenGl,
            rejected: vec![wtm_model::Rejection {
                renderer: wtm_model::RendererId::new("apple-gl").unwrap(),
                reason: wtm_model::RejectReason::Experimental,
            }],
        };
        let kept = with_rejections(CoreError::from(nvr).with_detail("d"));
        assert_eq!(kept.detail.as_deref(), Some("d"));
    }

    /// A launch the planner refuses names its rejections in the error's detail at the play
    /// loop's plan step (`start_attempt`), not only their count. The refusal is an exhausted
    /// cursor: every step of the product world's chain already tried (`wtm-plan`'s planner
    /// raises `NoViableRenderer` with the selection's rejections). No forced renderer refuses
    /// there: a forced head keeps the default fallbacks behind it.
    #[tokio::test]
    async fn a_refused_launch_names_its_rejections() {
        let pw = product_world().await;
        let s = &pw.w.s;
        let steps = ProductSteps {
            s,
            shims: test_shims(s),
            gate: GatePolicy::default(),
        };
        let req = product_req(&pw.exe);
        let planned = steps.plan(&req, &None).await.unwrap().plan;
        assert!(!planned.rejected.is_empty(), "{planned:?}");
        let cursor = wtm_model::FallbackCursor {
            attempts: planned
                .chain
                .iter()
                .enumerate()
                .map(|(i, c)| wtm_model::Attempt {
                    chosen: u8::try_from(i).unwrap(),
                    renderer: c.renderer.clone(),
                    outcome: Outcome::CleanExit { code: 1 },
                })
                .collect(),
            avx_retried: false,
        };
        let mark = AttemptMark {
            index: 1,
            play: None,
        };
        let e = match start_attempt(&steps, &req, cursor, mark).await {
            Ok(a) => panic!("the launch was not refused: {:?}", a.plan),
            Err(e) => e,
        };
        assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported, "{e:?}");
        assert!(e.message.starts_with("no viable renderer for "), "{e:?}");
        let want: Vec<String> = planned
            .rejected
            .iter()
            .map(|r| format!("{}={}", r.renderer.as_str(), r.reason.key()))
            .collect();
        assert_eq!(
            e.detail.as_deref(),
            Some(format!("rejected: {}", want.join(", ")).as_str()),
            "{e:?}"
        );
        let drained = pw.sup.drain().await.unwrap();
        assert!(drained.is_clean(), "{drained:?}");
        let _ = &pw.w.dir;
    }

    /// Polls `f` until it holds (bounded).
    async fn eventually_async(what: &str, within: Duration, mut f: impl FnMut() -> bool) {
        let t0 = std::time::Instant::now();
        while !f() {
            assert!(t0.elapsed() < within, "{what}: not within {within:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// A `PrefixProcesses` over the world's supervisor whose graceful rung takes its whole time
    /// (5 s, a window that does not close) and records when each rung started. With `refuse`,
    /// every rung is refused as `Busy` instead (a host that refuses a stop while the session
    /// ends, as `wtm-supervisor` did for a session its drain had dropped and not yet journaled,
    /// before `Inner::finishing`), after it has the session killed in the background
    /// (`Refuse::WhileEnding`) or not at all (`Refuse::Always`).
    struct SlowGraceful {
        inner: Arc<dyn PrefixProcesses>,
        t0: std::time::Instant,
        rungs: Mutex<Vec<(StopMode, Duration)>>,
        refuse: Option<Refuse>,
    }

    #[derive(Clone, Copy)]
    enum Refuse {
        WhileEnding,
        Always,
    }

    #[async_trait]
    impl wtm_model::WineExec for SlowGraceful {
        async fn run_tool(
            &self,
            prefix: &wtm_model::PrefixHandle,
            tool: wtm_model::WineTool,
            deadline: Duration,
        ) -> Result<wtm_model::ToolOutput, CoreError> {
            self.inner.run_tool(prefix, tool, deadline).await
        }
    }

    #[async_trait]
    impl PrefixProcesses for SlowGraceful {
        async fn attach(
            &self,
            prefix: &InstalledPrefix,
            runtime: &InstalledRuntime,
        ) -> Result<wtm_model::PrefixHandle, CoreError> {
            self.inner.attach(prefix, runtime).await
        }
        async fn ensure_server(
            &self,
            prefix: &PrefixId,
            linger: Linger,
        ) -> Result<wtm_model::PrefixHandle, CoreError> {
            self.inner.ensure_server(prefix, linger).await
        }
        async fn spawn(
            &self,
            spec: wtm_model::ProcessSpec,
            io: &SessionIo,
        ) -> Result<wtm_model::StartedProcess, CoreError> {
            self.inner.spawn(spec, io).await
        }
        async fn reg_import(
            &self,
            prefix: &PrefixId,
            ops: &[wtm_model::PrefixOp],
        ) -> Result<(), CoreError> {
            self.inner.reg_import(prefix, ops).await
        }
        async fn stop(
            &self,
            prefix: &PrefixId,
            target: StopTarget,
            mode: StopMode,
        ) -> Result<(), CoreError> {
            self.rungs.lock().unwrap().push((mode, self.t0.elapsed()));
            if let Some(refuse) = self.refuse {
                if matches!(refuse, Refuse::WhileEnding) {
                    let (inner, prefix) = (self.inner.clone(), prefix.clone());
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        let _ = inner.stop(&prefix, target, StopMode::Kill).await;
                    });
                }
                return Err(CoreError::busy(
                    "session runs with no process watching it (its host died)",
                ));
            }
            if mode == StopMode::Graceful {
                tokio::time::sleep(Duration::from_secs(5)).await;
                return Ok(());
            }
            self.inner.stop(prefix, target, mode).await
        }
    }

    /// Q9's first real run (WP-4.5, int/m4): the ladder's next rung came in the moment the
    /// supervisor's drain had dropped the session and not yet journaled its end, and was refused
    /// as `Busy`. A refused rung of a session that then ends is a stop done; one that does not end
    /// is still the refusal, after [`ENDING_GRACE`]. (`wtm-supervisor` answers `Ok` in that window
    /// now, `Inner::finishing`; the fake keeps the refusal, for any host that still refuses.)
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_stop_refused_while_the_session_ends_is_done() {
        let w = world().await;
        let j = journal(&w.s);
        for refuse in [Refuse::WhileEnding, Refuse::Always] {
            let steps = ScriptSteps {
                w: &w,
                script: Script::hangs(),
                deadlines: deadlines(30_000),
            };
            let id = compose(&steps, &exe_req(None)).await.unwrap();
            let pp = SlowGraceful {
                inner: w.s.prefix_processes().unwrap(),
                t0: std::time::Instant::now(),
                rungs: Mutex::new(Vec::new()),
                refuse: Some(refuse),
            };
            let r = ladder(&pp, &j, &w.prefix.meta.id, &id, StopModeDto::Graceful).await;
            assert_eq!(pp.rungs.lock().unwrap().len(), 1, "one rung, then the wait");
            match refuse {
                Refuse::WhileEnding => {
                    r.unwrap();
                    assert!(ended(&j, &id), "the journal shows the end");
                }
                Refuse::Always => {
                    assert_eq!(r.unwrap_err().kind, wtm_model::ErrorKind::Busy);
                    assert!(
                        pp.t0.elapsed() >= ENDING_GRACE,
                        "the refusal after the grace"
                    );
                    assert!(!ended(&j, &id), "still running");
                    ladder(
                        &*w.s.prefix_processes().unwrap(),
                        &j,
                        &w.prefix.meta.id,
                        &id,
                        StopModeDto::Force,
                    )
                    .await
                    .unwrap();
                }
            }
            tokio::time::timeout(Duration::from_secs(30), session_wait(&w.s, id))
                .await
                .unwrap()
                .unwrap();
        }
    }

    /// WP-4.2 task 11 (§7.5): the graceful rung gets 5 s once. The supervisor's rung already
    /// waited them for the processes, so SIGTERM follows at once, not after 5 more seconds.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_stop_waits_the_graceful_rung_once() {
        let w = world().await;
        let steps = ScriptSteps {
            w: &w,
            script: Script::hangs(),
            deadlines: deadlines(30_000),
        };
        let id = compose(&steps, &exe_req(None)).await.unwrap();
        let pp = SlowGraceful {
            inner: w.s.prefix_processes().unwrap(),
            t0: std::time::Instant::now(),
            rungs: Mutex::new(Vec::new()),
            refuse: None,
        };
        ladder(
            &pp,
            &journal(&w.s),
            &w.prefix.meta.id,
            &id,
            StopModeDto::Graceful,
        )
        .await
        .unwrap();
        let rungs = pp.rungs.lock().unwrap().clone();
        assert_eq!(rungs[0].0, StopMode::Graceful, "{rungs:?}");
        assert_eq!(rungs[1].0, StopMode::Terminate, "{rungs:?}");
        assert!(
            rungs[1].1 < Duration::from_millis(6_500),
            "SIGTERM after {:?}: the graceful rung was waited for twice",
            rungs[1].1
        );
        let r = tokio::time::timeout(Duration::from_secs(30), session_wait(&w.s, id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.outcome, Outcome::StoppedByUser);
    }

    /// D9 on a real (fake-Wine) run: the frame series from its `hud.csv`, and the session's
    /// native-feel view from its `plan.json`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_frames_and_native_feel_of_a_run() {
        let w = world().await;
        let steps = ScriptSteps {
            w: &w,
            script: Script::new().hud(240).exit(0),
            deadlines: deadlines(30_000),
        };
        let id = compose(&steps, &exe_req(None)).await.unwrap();
        let r = tokio::time::timeout(Duration::from_secs(60), session_wait(&w.s, id.clone()))
            .await
            .unwrap()
            .unwrap();
        let hud = r.metrics.hud_frames.expect("the HUD's frames");
        let series = session_frames(&w.s, id.clone(), 4).await.unwrap();
        assert_eq!(series.session, id);
        assert_eq!(series.frames, hud);
        assert!(
            !series.points.is_empty() && series.points.len() <= 4,
            "{series:?}"
        );
        assert_eq!(series.steady_from, None, "no Game Mode, no steady state");
        assert!(series.points.iter().all(|p| p.frame_milli >= 8_330));
        let e = session_frames(
            &w.s,
            SessionId::new("01JC0000000000000000000009").unwrap(),
            4,
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
        let listed = sessions_list(&w.s).await.unwrap();
        let view = listed.iter().find(|v| v.id == id).unwrap();
        let nf = view.native_feel.as_ref().expect("the plan's native feel");
        assert_eq!(
            (nf.retina, nf.log_pixels, nf.option_is_alt),
            (false, 96, true)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_run_timeout_walks_the_stop_ladder() {
        let w = world().await;
        let steps = ScriptSteps {
            w: &w,
            script: Script::hangs(),
            deadlines: deadlines(30_000),
        };
        let id = compose(&steps, &exe_req(Some(1))).await.unwrap();
        let r = tokio::time::timeout(Duration::from_secs(60), session_wait(&w.s, id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.outcome, Outcome::StoppedByUser);
        assert!(r.elapsed.0 >= 1000, "{:?}", r.elapsed);
    }

    /// WP-1.10: the core's start-up step (`Core::start`, the app's first `subscribe`) closes a
    /// journal row whose owner and leader died (§7.6 "wintomac crash mid-session"), and the
    /// snapshot lists the live sessions, not the closed one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_core_start_closes_orphaned_rows_and_the_snapshot_lists_live_sessions() {
        let w = world().await;
        let steps = ScriptSteps {
            w: &w,
            script: Script::new().print("alive").hang(),
            deadlines: deadlines(30_000),
        };
        let live = compose(&steps, &exe_req(None)).await.unwrap();
        let dead = {
            let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
            let pid = i32::try_from(c.id()).unwrap();
            c.wait().unwrap();
            pid
        };
        // The dead owner's pid was reused: a live process holds it now, started later than the
        // row says. The start-up gate must still see the owner as dead (pid and start time).
        let mut reused = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let mut rec = journal(&w.s).get(&live).unwrap().unwrap();
        rec.id = SessionId::new("01JC00000000000000000000A1").unwrap();
        rec.owner = wtm_supervisor::journal::Owner {
            pid: i32::try_from(reused.id()).unwrap(),
            start_time: 1,
        };
        assert!(!rec.owner.is_alive());
        rec.leader = Some(wtm_model::ProcRef {
            pid: dead,
            start_time: 1,
        });
        rec.wineserver = None;
        journal(&w.s).put(&rec).unwrap();
        let snap =
            crate::services::system::subscribe(&w.s, Arc::new(|_e: wtm_model::CoreEvent| {}))
                .await
                .unwrap();
        let report = crate::services::system::startup(&w.s).await;
        let _ = reused.kill();
        let _ = reused.wait();
        assert_eq!(
            report.sessions.orphaned,
            std::slice::from_ref(&rec.id),
            "{report:?}"
        );
        assert!(report.sessions.adopted.is_empty() && report.errors.is_empty());
        let closed = journal(&w.s).get(&rec.id).unwrap().unwrap();
        assert!(!closed.is_live());
        assert_eq!(closed.outcome.map(|o| o.outcome), Some(Outcome::Orphaned));
        assert_eq!(
            snap.sessions
                .iter()
                .map(|v| v.id.clone())
                .collect::<Vec<_>>(),
            std::slice::from_ref(&live)
        );
        session_stop(&w.s, live.clone(), StopModeDto::Force)
            .await
            .unwrap();
        let r = session_wait(&w.s, live).await.unwrap();
        assert_eq!(r.outcome, Outcome::StoppedByUser);
    }

    /// `game remove` deletes the game's shim, so a running game stays in the library.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_running_game_is_not_removed() {
        use crate::services::library::{game_add_local, game_remove};
        let w = world().await;
        let exe = w.dir.path().join("scanfix.exe");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wtm-pe/tests/fixtures/scanfix/scanfix.exe"),
            &exe,
        )
        .unwrap();
        let g = game_add_local(
            &w.s,
            crate::api::AddLocalGame {
                exe: exe.display().to_string(),
                title: Some("Scan Fix".into()),
            },
        )
        .await
        .unwrap();
        let steps = ScriptSteps {
            w: &w,
            script: Script::new().print("alive").hang(),
            deadlines: deadlines(30_000),
        };
        let live = compose(&steps, &exe_req(None)).await.unwrap();
        // A row of the game, on the running session's processes.
        let mut rec = journal(&w.s).get(&live).unwrap().unwrap();
        rec.id = SessionId::new("01JC00000000000000000000A2").unwrap();
        rec.game = Some(g.id.clone());
        journal(&w.s).put(&rec).unwrap();
        let e = game_remove(&w.s, g.id.clone(), false).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Conflict, "{e:?}");
        assert!(e.message.contains("Scan Fix"), "{e:?}");

        rec.state = SessionState::Exited {
            outcome: Outcome::StoppedByUser,
        };
        journal(&w.s).put(&rec).unwrap();
        let job = game_remove(&w.s, g.id.clone(), false).await.unwrap();
        w.s.jobs.wait(job.job).await.unwrap();

        session_stop(&w.s, live.clone(), StopModeDto::Force)
            .await
            .unwrap();
        let r = session_wait(&w.s, live).await.unwrap();
        assert_eq!(r.outcome, Outcome::StoppedByUser);
    }

    /// The bundle goes for whoever runs on it: a Steam title of the same slug, or a `run --exe`
    /// of a program with that stem (another game id, or none), holds the game in the library
    /// until it ends. The journal's bundle decides, on any runtime; another slug's does not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_session_on_the_games_shim_stops_its_removal() {
        use crate::services::library::{game_add_local, game_remove};
        let w = world().await;
        let exe = w.dir.path().join("scanfix.exe");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wtm-pe/tests/fixtures/scanfix/scanfix.exe"),
            &exe,
        )
        .unwrap();
        let g = game_add_local(
            &w.s,
            crate::api::AddLocalGame {
                exe: exe.display().to_string(),
                title: Some("Scan Fix".into()),
            },
        )
        .await
        .unwrap();
        let bundle = w.s.root.data.join("shims/scan-fix-abcdef12.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        let steps = ScriptSteps {
            w: &w,
            script: Script::new().print("alive").hang(),
            deadlines: deadlines(30_000),
        };
        let live = compose(&steps, &exe_req(None)).await.unwrap();
        // Rows on the running session's processes.
        let mut rec = journal(&w.s).get(&live).unwrap().unwrap();
        rec.id = SessionId::new("01JC00000000000000000000A3").unwrap();
        rec.title = "Other".into();
        rec.launch_model = LaunchModel::DirectShim {
            bundle: fixtures::path(&bundle),
        };
        for game in [None, Some(GameId::steam(4242))] {
            rec.game = game;
            journal(&w.s).put(&rec).unwrap();
            let e = game_remove(&w.s, g.id.clone(), false).await.unwrap_err();
            assert_eq!(e.kind, wtm_model::ErrorKind::Conflict, "{e:?}");
            assert!(e.message.contains("Other is running"), "{e:?}");
            assert!(bundle.exists());
        }

        // Another game's bundle does not hold this one.
        rec.launch_model = LaunchModel::DirectShim {
            bundle: fixtures::path(w.s.root.data.join("shims/scan-fix-2-abcdef12.app")),
        };
        journal(&w.s).put(&rec).unwrap();
        let job = game_remove(&w.s, g.id.clone(), false).await.unwrap();
        w.s.jobs.wait(job.job).await.unwrap();
        assert!(!bundle.exists());

        session_stop(&w.s, live.clone(), StopModeDto::Force)
            .await
            .unwrap();
        let r = session_wait(&w.s, live).await.unwrap();
        assert_eq!(r.outcome, Outcome::StoppedByUser);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_are_listed_stopped_and_tailed() {
        let w = world().await;
        let steps = ScriptSteps {
            w: &w,
            script: Script::new().print("tail-me").hang(),
            deadlines: deadlines(30_000),
        };
        let id = compose(&steps, &exe_req(None)).await.unwrap();
        let list = sessions_list(&w.s).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);
        assert_eq!(list[0].title, "fake");
        assert_eq!(list[0].state.key(), "waiting_window");
        assert_eq!(list[0].prefix.as_ref(), Some(&w.prefix.meta.id));
        let lines = Arc::new(Mutex::new(Vec::new()));
        let l2 = lines.clone();
        let tail = tokio::spawn({
            let s_id = id.clone();
            let root = w.s.root.clone();
            let seams = w.s.seams.clone();
            async move {
                let bus = EventBus::new();
                let s = Services {
                    jobs: JobManager::new(bus.clone()),
                    bus,
                    root,
                    seams,
                };
                session_log_tail(
                    &s,
                    s_id,
                    Arc::new(move |l: LogLine| l2.lock().unwrap().push(l)),
                )
                .await
            }
        });
        let start = std::time::Instant::now();
        while !lines.lock().unwrap().iter().any(|l| l.text == "tail-me") {
            assert!(start.elapsed() < Duration::from_secs(10), "no tail line");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        session_stop(&w.s, id.clone(), StopModeDto::Force)
            .await
            .unwrap();
        let r = session_wait(&w.s, id.clone()).await.unwrap();
        assert_eq!(r.outcome, Outcome::StoppedByUser);
        tokio::time::timeout(Duration::from_secs(10), tail)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let list = sessions_list(&w.s).await.unwrap();
        assert_eq!(list[0].state.key(), "exited");
        // A live row whose owner and leader are both gone (nobody re-adopted it yet) is waited
        // out as `orphaned` (§7.6), not polled forever.
        let dead = {
            let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
            let pid = i32::try_from(c.id()).unwrap();
            c.wait().unwrap();
            pid
        };
        let mut rec = journal(&w.s).get(&id).unwrap().unwrap();
        rec.id = SessionId::new("01JC0000000000000000000008").unwrap();
        rec.state = SessionState::Running {
            game_mode: wtm_model::GameModeState::NotEligible,
        };
        rec.outcome = None;
        rec.owner = wtm_supervisor::journal::Owner {
            pid: dead,
            start_time: 1,
        };
        rec.leader = Some(wtm_model::ProcRef {
            pid: dead,
            start_time: 1,
        });
        journal(&w.s).put(&rec).unwrap();
        let r = tokio::time::timeout(Duration::from_secs(10), session_wait(&w.s, rec.id.clone()))
            .await
            .expect("an orphaned row ends the wait")
            .unwrap();
        assert_eq!(r.outcome, Outcome::Orphaned);
        // Stopping an ended session is a no-op; an unknown one is NotFound.
        session_stop(&w.s, id, StopModeDto::Graceful).await.unwrap();
        let e = session_stop(
            &w.s,
            SessionId::new("01JC0000000000000000000009").unwrap(),
            StopModeDto::Force,
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
    }

    /// Where [`readopt_helper_host`] builds its world: the parent test's root.
    const READOPT_ROOT_ENV: &str = "WTM_CORE_READOPT_ROOT";

    /// The helper of `the_app_s_core_takes_a_session_over_and_reports_its_stop`: run as a separate
    /// process (this test binary re-executes itself), it starts a session in the world at
    /// [`READOPT_ROOT_ENV`] and waits to be `kill -9`ed. Without its env it does nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn readopt_helper_host() {
        let Some(root) = std::env::var_os(READOPT_ROOT_ENV) else {
            return;
        };
        let root = PathBuf::from(root);
        let rt = fixtures::sikarugir(&root.join("data"));
        let prefix = world_prefix(&root, &rt);
        let s = world_services(&root, &rt, &prefix).await;
        let mut plan = plan_for(
            &prefix.meta.id,
            EnvSet::new(),
            rt.spec.artifact.clone(),
            Script::new().print("alive").hang().program(),
        );
        plan.game = None;
        plan.deadlines = deadlines(30_000);
        let id = start_planned(&s, &exe_req(None), &plan).await.unwrap();
        std::fs::write(root.join("helper-started.tmp"), id.as_str()).unwrap();
        std::fs::rename(root.join("helper-started.tmp"), root.join("helper-started")).unwrap();
        tokio::time::sleep(Duration::from_secs(120)).await;
        panic!("the helper was not killed");
    }

    /// Review of fix/m3-app-quit, BUG 2 on the product's path: the app's core (`Core::new` over a
    /// supervisor) takes over, at its first `subscribe`, a session whose host was `kill -9`ed and
    /// whose game still runs. The snapshot lists it live, and a Stop from the UI reaches that
    /// subscription as `stopping`, `exited` and the outcome (the core's ladder through
    /// `PrefixProcesses::stop`). A driver that got the bus only after its start-up recovery would
    /// report this session to nobody, and the page would keep "Stop / Running".
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_app_s_core_takes_a_session_over_and_reports_its_stop() {
        use crate::api::CoreApi;
        let w = world().await;
        let root = w.dir.path().to_path_buf();
        let mut helper = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "services::sessions::tests::readopt_helper_host",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(READOPT_ROOT_ENV, &root)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let marker = root.join("helper-started");
        let t = std::time::Instant::now();
        while !marker.is_file() {
            assert!(
                helper.try_wait().unwrap().is_none(),
                "the helper ended before its session started"
            );
            assert!(t.elapsed() < Duration::from_secs(60), "no helper session");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let id = SessionId::new(std::fs::read_to_string(&marker).unwrap().trim()).unwrap();
        // kill -9 of the host: the game keeps running (its own process group).
        assert!(SystemOs.signal(
            i32::try_from(helper.id()).unwrap(),
            wtm_supervisor::os::Sig::Kill
        ));
        helper.wait().unwrap();
        let rec = journal(&w.s).get(&id).unwrap().unwrap();
        assert!(rec.is_live() && !rec.owner.is_alive(), "{rec:?}");
        let leader = rec.leader.expect("a leader").pid;
        assert!(SystemOs.process(leader).unwrap().is_some_and(|p| !p.zombie));

        // The app's core, as `CoreConfig::app` builds it: one supervisor in both slots.
        let sup = world_supervisor(&root, &w.rt, &w.prefix).await;
        let core = crate::Core::new(
            crate::CoreConfig::at(&root.join("data")).with_seams(
                Seams::new()
                    .with_launch_driver(Arc::new(sup.clone()))
                    .with_prefix_processes(Arc::new(sup)),
            ),
        );
        let seen = Arc::new(Mutex::new(Vec::<wtm_model::CoreEvent>::new()));
        let seen2 = seen.clone();
        let snap = core
            .subscribe(Arc::new(move |e: wtm_model::CoreEvent| {
                seen2.lock().unwrap().push(e);
            }))
            .await
            .unwrap();
        assert!(
            snap.sessions.iter().any(|v| v.id == id),
            "the snapshot lists the session it took over: {:?}",
            snap.sessions
        );
        let adopted = journal(&w.s).get(&id).unwrap().unwrap();
        assert!(adopted.is_live() && adopted.owner.is_alive(), "re-adopted");

        core.session_stop(id.clone(), StopModeDto::Graceful)
            .await
            .unwrap();
        let of_session = |events: &[wtm_model::CoreEvent]| -> Vec<String> {
            events
                .iter()
                .filter_map(|e| match e {
                    wtm_model::CoreEvent::Session(wtm_model::SessionEvent::State {
                        session,
                        state,
                        ..
                    }) if *session == id => Some(format!("state:{}", state.key())),
                    wtm_model::CoreEvent::Session(wtm_model::SessionEvent::Exited {
                        session,
                        outcome,
                    }) if *session == id => Some(format!("exited:{outcome:?}")),
                    _ => None,
                })
                .collect()
        };
        let t = std::time::Instant::now();
        loop {
            let got = of_session(&seen.lock().unwrap());
            if got.iter().any(|e| e.starts_with("exited:")) {
                assert!(
                    got.ends_with(&[
                        "state:stopping".to_owned(),
                        "state:exited".to_owned(),
                        "exited:StoppedByUser".to_owned(),
                    ]),
                    "{got:?}"
                );
                break;
            }
            assert!(
                t.elapsed() < Duration::from_secs(60),
                "the UI never heard it end: {got:?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!SystemOs.process(leader).unwrap().is_some_and(|p| !p.zombie));
    }
}
