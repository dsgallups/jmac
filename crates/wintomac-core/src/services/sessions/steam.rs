//! The Steam side of the composer (ARCHITECTURE §7.4 step 4, §9.6, §11.2, §12.2 steps 9–10,
//! §12.3; MILESTONES WP-3.2 tasks 1–3 and 6).
//!
//! - [`gate`]: the Steam gate of a plan with `steam.gate`, **before** step 3, because the Steam
//!   prefix is the client host's to provision (`prefix::ensure_for_launch` refuses to create a
//!   `steam-…` prefix). A client that is not ready ends the launch as a session with outcome
//!   `SteamNotReady` (`wtm_supervisor::steam::record_not_ready`), nothing spawned.
//! - The gate's `SteamClientHost` is `services::steam::client_host` (WP-3.1's lazy host, or the
//!   injected `Seams.steam_client`): an absent client is provisioned first, as job
//!   `SteamProvisionClient`, which [`gate_policy`] keeps out of the gate's 60 s. It runs on the
//!   gate's token, so a gate that gives up stops what its start ran: a Windows client never
//!   outlives a launch it did not get ready for (hard rule 6). A speculative warm takes
//!   `manage::warm_host`, which never provisions.
//! - [`ClientShimProcs`]: `PrefixProcesses` that start the Windows client (`steam.exe`,
//!   Steam-class, `Plain`) through its non-game shim `shims/steam-client-<rt8>.app` (§11.2: "so
//!   the Dock never says wine"), written by `wtm_shim::ensure` with `ShimTarget::steam_client()`.
//! - [`slot`]: the launch slot of the shared Steam prefix (one launch until its first window,
//!   `wtm_supervisor::steam::LaunchSlot`), so each launch's registry deltas, which reconcile
//!   applies through `PrefixProcesses::reg_import` (`OnlineRegExe`, §9.3) while the client's
//!   server runs, are the ones its process reads at start.
//! - [`reroute_after_drm`]: after a session in a Steam title's own prefix ended `SteamNotReady`
//!   (a DRM signature), `wtm_plan::advance` says `RerouteToSteam`; the library records the learned
//!   route (`library::reroute_to_steam`), so this and every later launch plans into the Steam
//!   prefix (contract-changes WP-3.9 item 4). [`move_rerouted_saves`] then runs `MigrateSaves`,
//!   past the gate of the first launch there (contract-changes WP-3.3 item 2).
//! - `-applaunch` (§12.2 step 10): the hand-off `steam.exe -applaunch <id>` starts the game with
//!   the **client's** environment, so the per-game renderer env (`WINEDLLPATH_*`,
//!   `WINEDLLOVERRIDES`, …) does not reach it: only prefix-state strategies (`PrefixLink`) and
//!   registry values apply. Decided (WP-3.2): documented, not worked around by restarting the
//!   client with a game's env (a client restart per launch, and every CEF process would run with
//!   the game's overrides); the launch raises `Notice { ApplaunchNoGameMode }`. The session is
//!   tracked by process class (`wtm_supervisor::steam`): it outlives the hand-off, and its outcome
//!   says when the game ended, not how: the game's exit code and log are the client's.
//!
//! Owner: WP-3.2 (Team Supervisor).

use super::{
    AttemptMark, LaunchRequest, journal, mark_planned, new_session_dir, slug, store_runtime,
    write_attempt_marks,
};
use crate::services::Services;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use wtm_model::{
    AppliedState, CancellationToken, CoreError, CoreEvent, DrivePolicy, DrivePolicyPref, ErrorKind,
    InstalledPrefix, InstalledRuntime, JobCx, LaunchModel, LaunchPlan, Linger, Notice, NoticeCode,
    NoticeLevel, OverlayManifest, PrefixHandle, PrefixId, PrefixIdKind, PrefixMeta, PrefixOp,
    PrefixProcesses, PrefixRole, ProcClass, ProcRef, ProcessSpec, ProgressSink, SessionId,
    SessionIo, StartedProcess, SteamClientState, StopMode, StopTarget, ToolOutput, UnixPath,
    UserDirPolicy, WineExec, WineTool, async_trait,
};
use wtm_shim::{ShimTarget, ShimWriter};
use wtm_supervisor::steam::{GatePolicy, GateVerdict, LaunchSlot, NotReady};

/// Whether a plan runs in the shared Steam prefix (Steam needs, or a `steam-…` prefix).
pub(crate) fn is_steam_plan(plan: &LaunchPlan) -> bool {
    plan.steam.is_some() || plan.prefix.kind() == PrefixIdKind::Steam
}

/// §7.4 step 4: `Ok(None)` when the launch may go on (no gate, or the client is signed in);
/// `Ok(Some(id))` when the gate stopped it: the session `id` ended `SteamNotReady`.
pub(crate) async fn gate(
    s: &Services,
    req: &LaunchRequest,
    plan: &LaunchPlan,
    policy: &GatePolicy,
    attempt: Option<AttemptMark<'_>>,
) -> Result<Option<SessionId>, CoreError> {
    if !plan.steam.as_ref().is_some_and(|st| st.gate) {
        return Ok(None);
    }
    let cx = JobCx::new(
        CancellationToken::new(),
        ProgressSink::null(),
        s.bus.clone(),
    );
    let host = crate::services::steam::client_host(s);
    let policy = gate_policy(policy, host.state().await);
    let verdict = wtm_supervisor::steam::pass_gate(&*host, &policy, &cx).await?;
    let GateVerdict::NotReady { waited, reason, .. } = verdict else {
        return Ok(None);
    };
    let dir = new_session_dir(s, &slug(req, plan))?;
    // An attempt of the self-healing loop is one here too (`outcome.json`'s `attempt`).
    if let Some(mark) = attempt {
        write_attempt_marks(&dir, mark);
    }
    let io = SessionIo {
        dir: UnixPath::new(&dir).map_err(|e| CoreError::internal(e.to_string()))?,
        events: s.bus.clone(),
        cancel: CancellationToken::new(),
    };
    let runtime = store_runtime(s, &plan.runtime).await?;
    let prefix = steam_prefix_of(s, plan, &runtime).await?;
    let (j, plan) = (journal(s), plan.clone());
    let rec = tokio::task::spawn_blocking(move || {
        wtm_supervisor::steam::record_not_ready(
            &j,
            &NotReady {
                plan: &plan,
                io: &io,
                prefix: &prefix,
                runtime: &runtime,
                waited,
                reason: &reason,
            },
        )
    })
    .await
    .map_err(|e| CoreError::internal(format!("journal task: {e}")))??;
    // Its `plan.json` is the plan as planned (nothing was reconciled).
    mark_planned(&dir);
    Ok(Some(rec.id))
}

/// What an absent client adds to the gate's timeout. Provisioning fetches the pinned build (over
/// the network on a new Mac) and then runs Wine for up to 150 s, at the first game that needs the
/// client (§12.2 step 9), and the 60 s bound of §7.4 step 4 is for a client that exists: under it
/// provisioning would be cancelled partway through every launch, and never finish.
const PROVISION_ALLOWANCE: Duration = Duration::from_secs(20 * 60);

/// The gate's bounds for a client in `state`: a client still to be provisioned gets
/// [`PROVISION_ALLOWANCE`] on top.
fn gate_policy(policy: &GatePolicy, state: SteamClientState) -> GatePolicy {
    let extra = if state == SteamClientState::Absent {
        PROVISION_ALLOWANCE
    } else {
        Duration::ZERO
    };
    GatePolicy {
        timeout: policy.timeout + extra,
        cancel_grace: policy.cancel_grace,
    }
}

/// The Steam prefix a gated-out plan names: as installed, or as the client host will create it
/// (§9.6: role `SteamClient` without an account, the catalog's `[steam_prefix]` drives).
async fn steam_prefix_of(
    s: &Services,
    plan: &LaunchPlan,
    rt: &InstalledRuntime,
) -> Result<InstalledPrefix, CoreError> {
    let dir = s.root.data.join("prefixes").join(plan.prefix.as_str());
    let d2 = dir.clone();
    let loaded = tokio::task::spawn_blocking(move || match wtm_prefix::layout::read_meta(&d2) {
        Ok(Some(_)) => wtm_prefix::layout::load(&d2).ok(),
        _ => None,
    })
    .await
    .map_err(|e| CoreError::internal(format!("prefix read task: {e}")))?;
    if let Some(p) = loaded {
        return Ok(p);
    }
    let drives = match super::catalog()?.catalog().steam.steam_prefix.drives {
        DrivePolicyPref::Open => DrivePolicy::Open,
        DrivePolicyPref::Scoped => DrivePolicy::Scoped { map: Vec::new() },
    };
    Ok(InstalledPrefix::at(
        PrefixMeta {
            schema: PrefixMeta::SCHEMA,
            id: plan.prefix.clone(),
            role: PrefixRole::SteamClient { account: None },
            runtime: plan.runtime.clone(),
            sync: plan.sync,
            template: wtm_runtime::template::template_id(&plan.runtime),
            drives,
            user_dirs: UserDirPolicy::RealDirs,
            overlay: OverlayManifest::default(),
            applied: AppliedState::default(),
            runtime_path_at_fixup: rt.root.clone(),
            profile_rev: wtm_runtime::template::TEMPLATE_REV,
        },
        UnixPath::new(&dir).map_err(|e| CoreError::internal(e.to_string()))?,
    ))
}

/// The "Steam (Windows)" shim of the Steam lane's runtime (§11.2): `shims/steam-client-<rt8>
/// .app`, bundle id `…wintomac.lib.steam-client`, no Game Mode keys, kept while its marker
/// matches (a rebuild only when the runtime changes).
pub(crate) async fn client_shim(
    s: &Services,
    runtime: &wtm_model::ArtifactRef,
    shims: &ShimWriter,
) -> Result<wtm_model::ShimRef, CoreError> {
    let rt = store_runtime(s, runtime).await?;
    let writer = shims.clone();
    let ensured =
        tokio::task::spawn_blocking(move || writer.ensure(&ShimTarget::steam_client(), &rt, None))
            .await
            .map_err(|e| CoreError::internal(format!("shim task failed: {e}")))?
            .map_err(CoreError::from)?;
    Ok(ensured.shim)
}

/// The supervisor's `PrefixProcesses` with the Windows client started through its shim, for
/// whoever builds the client host (WP-3.1's `services::steam::client::build`, so `steam client
/// start` uses the shim too; contract-changes "WP-3.2" item 3). Without a shim (its runtime not
/// installed, a write that failed) the supervisor's own, as before.
pub(crate) async fn client_processes(
    s: &Services,
    runtime: &wtm_model::ArtifactRef,
) -> Result<Arc<dyn PrefixProcesses>, CoreError> {
    let pp = s.prefix_processes()?;
    Ok(match client_shim(s, runtime, &client_shims(s)).await {
        Ok(shim) => Arc::new(ClientShimProcs {
            inner: pp,
            shim: Some(shim),
        }),
        Err(e) => {
            tracing::warn!(error = %e, "the Steam client's shim: starting it plain");
            pp
        }
    })
}

/// The writer of the client's shim. Tests take their own namespace, as `ProductSteps` does: no
/// test registers a product id with LaunchServices.
fn client_shims(s: &Services) -> ShimWriter {
    let writer = ShimWriter::new(s.root.data.join("shims"));
    #[cfg(test)]
    let writer = writer
        .with_namespace("io.github.dsgallups.wintomac.test")
        .without_registration();
    writer
}

/// A plan that starts the client (`-applaunch`, §12.2 step 10) goes through its alias (§9.6),
/// whose link the client host makes for its own starts only. The prefix exists by now.
pub(crate) async fn ensure_client_alias(s: &Services, plan: &LaunchPlan) -> Result<(), CoreError> {
    if plan.program.exe.as_str() != wtm_model::STEAM_EXE_DOS {
        return Ok(());
    }
    let dir = wtm_prefix::layout::prefix_dir(&s.root.data, &plan.prefix);
    tokio::task::spawn_blocking(move || {
        let prefix = wtm_prefix::layout::load(&dir)?;
        wtm_steam::health::SteamFiles::new(prefix.pfx.as_path())
            .ensure_alias()
            .map_err(|e| CoreError::internal(format!("{}: {e}", wtm_steam::health::STEAM_ALIAS)))
    })
    .await
    .map_err(|e| CoreError::internal(format!("alias task: {e}")))?
}

/// Whether a process spec is the Windows Steam client's own start (`steam.exe`, Steam-class,
/// plain): what [`ClientShimProcs`] starts through the client's shim.
pub(crate) fn is_client_start(spec: &ProcessSpec) -> bool {
    spec.class == ProcClass::Steam
        && spec.launch_model == LaunchModel::Plain
        && wtm_supervisor::procs::file_name(spec.program.exe.as_str())
            .eq_ignore_ascii_case("steam.exe")
}

/// `PrefixProcesses` that start the Windows client through its shim (see the module docs);
/// everything else is the inner implementation's. `wtm-steam` keeps spawning `Plain` (its
/// `client/run.rs`, WP-3.1's): the swap happens here, where the core composes the shim with the
/// supervisor (§3.2; contract-changes "WP-1.8b" item 4, "WP-3.2" item 3).
pub(crate) struct ClientShimProcs {
    pub(crate) inner: Arc<dyn PrefixProcesses>,
    pub(crate) shim: Option<wtm_model::ShimRef>,
}

#[async_trait]
impl WineExec for ClientShimProcs {
    async fn run_tool(
        &self,
        prefix: &PrefixHandle,
        tool: WineTool,
        deadline: Duration,
    ) -> Result<ToolOutput, CoreError> {
        self.inner.run_tool(prefix, tool, deadline).await
    }
}

#[async_trait]
impl PrefixProcesses for ClientShimProcs {
    async fn attach(
        &self,
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
    ) -> Result<PrefixHandle, CoreError> {
        self.inner.attach(prefix, runtime).await
    }

    async fn ensure_server(
        &self,
        prefix: &PrefixId,
        linger: Linger,
    ) -> Result<PrefixHandle, CoreError> {
        self.inner.ensure_server(prefix, linger).await
    }

    async fn spawn(&self, spec: ProcessSpec, io: &SessionIo) -> Result<StartedProcess, CoreError> {
        let mut spec = spec;
        if is_client_start(&spec)
            && let Some(shim) = &self.shim
            && shim.bundle.as_path().join("Contents/Info.plist").is_file()
        {
            spec.launch_model = LaunchModel::DirectShim {
                bundle: shim.bundle.clone(),
            };
        }
        self.inner.spawn(spec, io).await
    }

    async fn reg_import(&self, prefix: &PrefixId, ops: &[PrefixOp]) -> Result<(), CoreError> {
        self.inner.reg_import(prefix, ops).await
    }

    async fn stop(
        &self,
        prefix: &PrefixId,
        target: StopTarget,
        mode: StopMode,
    ) -> Result<(), CoreError> {
        self.inner.stop(prefix, target, mode).await
    }

    async fn server(&self, prefix: &PrefixId) -> Result<Option<ProcRef>, CoreError> {
        self.inner.server(prefix).await
    }

    async fn server_displays(
        &self,
        prefix: &PrefixId,
    ) -> Result<wtm_model::ServerDisplayState, CoreError> {
        self.inner.server_displays(prefix).await
    }

    async fn release_idle(&self) {
        self.inner.release_idle().await;
    }
}

/// Takes the launch slot of the shared Steam prefix for `plan` (`None` for any other prefix):
/// waits at most the previous launch's first-window deadline plus a margin.
pub(crate) async fn slot(s: &Services, plan: &LaunchPlan) -> Result<Option<LaunchSlot>, CoreError> {
    if !is_steam_plan(plan) {
        return Ok(None);
    }
    let wait = plan.deadlines.first_window.as_duration() + Duration::from_secs(30);
    LaunchSlot::acquire(&s.root.data, &plan.prefix, wait, &CancellationToken::new())
        .await
        .map(Some)
}

/// Holds `slot` until `session`'s first window (or its end, or its first-window deadline).
pub(crate) fn hold_slot(s: &Services, slot: LaunchSlot, session: &SessionId, plan: &LaunchPlan) {
    let until = plan.deadlines.first_window.as_duration() + Duration::from_secs(10);
    // Detached: the task ends (and drops the slot) by itself.
    drop(slot.release_at_first_window(journal(s), session.clone(), until));
}

/// The `-applaunch` note (§12.2 step 10): Game Mode identity is lost in this mode, and the game
/// runs with the client's environment.
pub(crate) fn applaunch_notice(s: &Services, plan: &LaunchPlan) {
    if wtm_supervisor::steam::is_applaunch(plan) {
        s.bus.emit(CoreEvent::Notice(Notice {
            level: NoticeLevel::Info,
            code: NoticeCode::ApplaunchNoGameMode,
            message: "This game starts through Steam (-applaunch): it runs without its own Dock \
                      identity and Game Mode, with the Steam client's environment"
                .into(),
        }));
    }
}

/// After a DRM outcome in a Steam title's own prefix (§7.6 "A game routed DRM-free needs
/// Steam"): when the game's last session there ended `SteamNotReady` (or with a `drm`-class
/// signature) and `wtm_plan::advance` says `RerouteToSteam`, the library records the learned
/// route to the Steam prefix (`library::reroute_to_steam`), so the launch being composed, and
/// every later one, plans there. Returns whether it rerouted. The saves move at that launch
/// ([`move_rerouted_saves`]), not here: this also runs from `session_wait`, which must not wait
/// on them, and before the gate, when the Steam prefix may not exist yet.
pub(crate) async fn reroute_after_drm(
    s: &Services,
    req: &LaunchRequest,
) -> Result<bool, CoreError> {
    let crate::api::PlanTarget::Game(id) = &req.target else {
        return Ok(false);
    };
    if id.steam_appid().is_none() {
        return Ok(false);
    }
    let data = s.root.data.clone();
    let game = id.clone();
    let last = tokio::task::spawn_blocking(move || last_drm_plan(&data, &game))
        .await
        .map_err(|e| CoreError::internal(format!("journal task: {e}")))?;
    let Some(from) = last else {
        return Ok(false);
    };
    match crate::services::library::reroute_to_steam(
        s,
        req.target.clone(),
        from,
        req.renderer.clone(),
        req.args.clone(),
        None,
        req.options(),
    )
    .await
    {
        Ok((_plan, job)) => {
            tracing::info!(game = %id, ?job, "rerouted to the Steam prefix after SteamNotReady");
            Ok(true)
        }
        // Already in the Steam prefix, a recipe or user layer that says no, or no Steam lane
        // runtime: the launch plans as it would have.
        Err(e) if matches!(e.kind, ErrorKind::Conflict | ErrorKind::NotFound) => Ok(false),
        Err(e) => Err(e),
    }
}

/// The saves of a title that [`reroute_after_drm`] moved to the Steam prefix (§7.6, §9.5): when
/// `plan` is its launch there and the title's newest ended session is still the DRM outcome in
/// its own prefix, `MigrateSaves { from, to }` runs, and this waits for it (the job waits out
/// `from`'s linger, up to `prefix::migrate_saves`'s bound). Called past the gate, so the client
/// has made the prefix. Newer files only, so running it again is harmless; a launch that never
/// got a session runs it again.
///
/// The launch goes ahead whatever happens here: the old prefix keeps its saves (§7.6). A failed
/// move is only logged, and nothing retries it after this launch's session, which then is the
/// title's newest.
pub(crate) async fn move_rerouted_saves(s: &Services, req: &LaunchRequest, plan: &LaunchPlan) {
    let crate::api::PlanTarget::Game(id) = &req.target else {
        return;
    };
    if id.steam_appid().is_none() || plan.prefix.kind() != PrefixIdKind::Steam {
        return;
    }
    let (data, game) = (s.root.data.clone(), id.clone());
    let last = tokio::task::spawn_blocking(move || last_drm_plan(&data, &game)).await;
    let Ok(Some(from)) = last else {
        return;
    };
    let to = plan.prefix.clone();
    let moved = match crate::services::prefix::migrate_saves(s, from.prefix.clone(), to).await {
        Ok(job) => s.jobs.wait(job.job).await.map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = moved {
        tracing::warn!(game = %id, from = %from.prefix, error = %e, "saves stay in the old prefix");
    }
}

/// The plan of `game`'s newest ended session when `wtm_plan::advance` reroutes it to the Steam
/// prefix (its `plan.json`), else `None`.
fn last_drm_plan(data: &Path, game: &wtm_model::GameId) -> Option<LaunchPlan> {
    let last = super::last_ended(data, game)?;
    let outcome = last.outcome.as_ref()?;
    let plan: LaunchPlan =
        serde_json::from_slice(&std::fs::read(last.dir.as_path().join("plan.json")).ok()?).ok()?;
    let catalog = super::catalog().ok()?;
    let facts = wtm_plan::OutcomeFacts {
        outcome: &outcome.outcome,
        elapsed: outcome.elapsed_ms,
        signatures: &catalog.catalog().signatures,
    };
    let advance = wtm_plan::advance(&plan, &wtm_model::FallbackCursor::default(), &facts);
    (advance == wtm_model::Advance::RerouteToSteam).then_some(plan)
}
