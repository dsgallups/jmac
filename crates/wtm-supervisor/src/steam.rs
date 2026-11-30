//! Steam-aware launching (ARCHITECTURE §7.4 steps 4 and 9, §7.5 "Drain (Steam prefix)", §9.6,
//! §12.2 step 10; MILESTONES WP-3.2 task 1).
//!
//! - **The Steam gate** ([`pass_gate`]): before a launch whose plan has `steam.gate`, the Windows
//!   client must be signed in (`SteamClientHost::ensure_ready`, `ActiveUser != 0`), bounded by
//!   [`GatePolicy::timeout`] (60 s, §7.4 step 4). The gate never shows Valve's window by itself
//!   (no login is ever automated, hard rule 1): a client that needs the user's one login, is not
//!   provisioned, broken or not ready in time is a [`GateVerdict::NotReady`], which the core
//!   records as a session that ended `SteamNotReady` without spawning anything
//!   ([`record_not_ready`]): `run` prints `outcome=steam_not_ready` (exit 4, the user must act),
//!   the app shows "Sign in to Steam" from the same event, and `wtm-plan::advance` keeps the plan
//!   (it already ran in the Steam prefix).
//! - **Serialised launches** ([`LaunchSlot`]): the shared Steam prefix takes each launch's
//!   per-launch registry deltas (`RetinaMode`, `LogPixels`, the modifier keys; §9.6: the Mac
//!   driver reads them once per process), so a launch's reconcile, spawn and start-up run alone
//!   until its first window (or its end, or its `first_window` deadline). The slot is an `flock`
//!   on `<data>/locks/launch-<prefix>.lock` (`wtm_store::locks`), so it also serialises
//!   launches from several wintomac processes (the app and a CLI), and a crash never leaves it
//!   held.
//! - **The shared prefix at a session's end** (`Host::is_steam_prefix`): a session in the Steam
//!   prefix ends by process class like every session (§7.4 step 9; the client's `steam.exe`,
//!   `steamwebhelper.exe`, … are Steam-class and never hold it open), but its drain ends only the
//!   game-class processes it left ([`Inner::drain_steam_prefix`]) and its kill rung never runs
//!   `wineserver -k`: the client and its server stay, also when another process started them.
//! - **`-applaunch` sessions** ([`is_applaunch`], §12.2 step 10): `steam.exe -applaunch <id>` is a
//!   hand-off to the running client, not the game: it exits at once, and the client starts the
//!   game when it is ready (after a Cloud sync, say). So its exit says nothing, and the session is
//!   tracked by process class: it waits for the game until the plan's `first_window` deadline
//!   (`NoWindow` after it), follows the game-class processes that appear in the prefix, and ends
//!   when they are gone. The hand-off's image is the client's, so it is never named to `taskkill`.
//! - **Wineserver liveness** ([`crate::Supervisor::server`]): the prefix's live server, tracked or
//!   found as `wineserver -k` finds it (contract-changes "WP-1.8b" item 3); `PrefixProcesses::server`
//!   answers it ("WP-3.2" item 4).
//!
//! Owner: WP-3.2 (Team Supervisor).

use crate::journal::{Owner, SessionJournal, SessionRecord, write_durable};
use crate::procs::{ExeClass, Reason};
use crate::supervisor::{DrainReport, Host, Inner, Supervisor, io_err, unix};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_model::*;

/// How the gate waits (§7.4 step 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GatePolicy {
    /// How long the client may take to be signed in (60 s).
    pub timeout: Duration,
    /// After [`GatePolicy::timeout`]: how long a cancelled client start gets to stop by itself
    /// (the client host stops what it started on cancellation) before the gate gives up on it.
    pub cancel_grace: Duration,
}

impl Default for GatePolicy {
    fn default() -> GatePolicy {
        GatePolicy {
            timeout: Duration::from_secs(60),
            cancel_grace: Duration::from_secs(45),
        }
    }
}

/// What the gate found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateVerdict {
    /// The client is signed in; the launch goes on.
    Ready { waited: Duration },
    /// The launch cannot start: `SteamNotReady` (the reason is the user's next step).
    NotReady {
        waited: Duration,
        /// The client's state as its host reports it after the attempt.
        state: SteamClientState,
        reason: String,
    },
}

impl GateVerdict {
    pub fn is_ready(&self) -> bool {
        matches!(self, GateVerdict::Ready { .. })
    }

    pub fn waited(&self) -> Duration {
        match self {
            GateVerdict::Ready { waited } | GateVerdict::NotReady { waited, .. } => *waited,
        }
    }
}

/// Whether a client host's error means "not ready" (the launch ends `SteamNotReady`, the user
/// acts) rather than a failure of wintomac itself.
fn not_ready_kind(k: ErrorKind) -> bool {
    matches!(
        k,
        // Valve's login is needed; not ready within its own bound; no Steam prefix yet; not
        // provisioned (`conflict`); another operation holds the client; the client failed twice
        // or is broken (`internal`: "try `steam client repair`").
        ErrorKind::NeedsUserAction
            | ErrorKind::Timeout
            | ErrorKind::NotFound
            | ErrorKind::Conflict
            | ErrorKind::Busy
            | ErrorKind::Internal
    )
}

/// The Steam gate (§7.4 step 4): a client already `Ready` passes at once; otherwise
/// `ensure_ready(show_login = false)` runs under [`GatePolicy::timeout`] and a child of
/// `cx.cancel`. Valve's window is never shown from here (the user opens it: "Sign in to Steam",
/// `steam client show`). Only a cancellation of `cx` and errors that are wintomac's own (invalid
/// input, integrity, unsupported, no space, network) are `Err`.
pub async fn pass_gate(
    host: &dyn SteamClientHost,
    policy: &GatePolicy,
    cx: &JobCx,
) -> Result<GateVerdict, CoreError> {
    cx.check_cancelled()?;
    let t0 = Instant::now();
    if host.state().await == SteamClientState::Ready {
        return Ok(GateVerdict::Ready {
            waited: t0.elapsed(),
        });
    }
    let child = JobCx::new(
        cx.cancel.child_token(),
        cx.progress.clone(),
        cx.events.clone(),
    );
    let attempt = host.ensure_ready(false, &child);
    tokio::pin!(attempt);
    let result = tokio::select! {
        r = &mut attempt => Some(r),
        () = tokio::time::sleep(policy.timeout) => None,
        () = cx.cancel.cancelled() => {
            // The child token is cancelled with its parent: let the host stop what it started.
            let _ = tokio::time::timeout(policy.cancel_grace, &mut attempt).await;
            return Err(CoreError::cancelled());
        }
    };
    let reason = match result {
        Some(Ok(())) => {
            return Ok(GateVerdict::Ready {
                waited: t0.elapsed(),
            });
        }
        Some(Err(e)) if e.is_cancellation() && cx.cancel.is_cancelled() => return Err(e),
        Some(Err(e)) if not_ready_kind(e.kind) => e.message,
        Some(Err(e)) => return Err(e),
        None => {
            child.cancel.cancel();
            // A start that got there as the timer fired stays good: the client is signed in.
            if let Ok(Ok(())) = tokio::time::timeout(policy.cancel_grace, &mut attempt).await {
                return Ok(GateVerdict::Ready {
                    waited: t0.elapsed(),
                });
            }
            format!(
                "the Steam client was not signed in within {} s",
                policy.timeout.as_secs()
            )
        }
    };
    let state = host.state().await;
    let reason = not_ready_reason(reason, state);
    Ok(GateVerdict::NotReady {
        waited: t0.elapsed(),
        state,
        reason,
    })
}

/// The button the sign-in step names (the Steam page's).
const SHOW_STEAM_WINDOW: &str = "Show Steam Window";

/// The gate's reason: for a client that waits at Valve's login, the step to sign in, once. The
/// Steam client host's own refusals already end with it (`wtm-steam`'s "… Open the Steam page,
/// press Show Steam Window and sign in there"), so only a reason without it gains it.
fn not_ready_reason(reason: String, state: SteamClientState) -> String {
    if state == SteamClientState::NeedsLogin && !reason.contains(SHOW_STEAM_WINDOW) {
        format!(
            "{reason}; sign in once in Valve's window: open the Steam page, press \
             {SHOW_STEAM_WINDOW} and sign in there"
        )
    } else {
        reason
    }
}

/// What a gated-out session is recorded with.
#[derive(Debug, Clone)]
pub struct NotReady<'a> {
    pub plan: &'a LaunchPlan,
    pub io: &'a SessionIo,
    /// The Steam prefix as installed, or as the client host will create it.
    pub prefix: &'a InstalledPrefix,
    pub runtime: &'a InstalledRuntime,
    pub waited: Duration,
    pub reason: &'a str,
}

/// Records a launch the gate stopped as a session that ended `SteamNotReady` with nothing
/// spawned: `plan.json`, the reason as a `--- wintomac:` line in `wine.log` (what the UI's log
/// tail shows), `outcome.json` (with the attempt index of the core's `attempt.txt`, when the
/// self-healing loop wrote one into the dir first), the journal row (`Exited`, so nothing
/// re-adopts it), and the `Starting` → `Exited` events. Returns the record (its id is the
/// session's).
pub fn record_not_ready(
    journal: &dyn SessionJournal,
    r: &NotReady<'_>,
) -> Result<SessionRecord, CoreError> {
    let dir = r.io.dir.as_path().to_path_buf();
    std::fs::create_dir_all(&dir).map_err(|e| io_err("mkdir", &dir, e))?;
    let plan_json =
        serde_json::to_vec_pretty(r.plan).map_err(|e| CoreError::internal(e.to_string()))?;
    std::fs::write(dir.join("plan.json"), plan_json)
        .map_err(|e| io_err("write", &dir.join("plan.json"), e))?;
    let log = dir.join("wine.log");
    std::fs::write(
        &log,
        format!(
            "--- wintomac: the Steam gate stopped this launch after {} ms: {}\n",
            r.waited.as_millis(),
            r.reason
        ),
    )
    .map_err(|e| io_err("write", &log, e))?;
    let id = crate::ulid::new_session_id();
    let now = crate::os::now_micros();
    let started = now.saturating_sub(u64::try_from(r.waited.as_micros()).unwrap_or(u64::MAX));
    let outcome = OutcomeRecord {
        schema: OutcomeRecord::SCHEMA,
        session: id.clone(),
        game: r.plan.game.clone(),
        prefix: r.plan.prefix.clone(),
        renderer: r.plan.chosen_choice().map(|c| c.renderer.clone()),
        plan_inputs_hash: r.plan.provenance.inputs_hash,
        outcome: Outcome::SteamNotReady,
        focus: FocusState::Cli,
        game_mode: GameModeState::NotEligible,
        elapsed_ms: Millis::from(r.waited),
        spawn_ms: Millis::ZERO,
        leaks: 0,
        // The core's marker, written before the record, as for a spawned attempt.
        attempt: crate::journal::read_attempt(&dir),
        metrics: Default::default(),
    };
    let json =
        serde_json::to_vec_pretty(&outcome).map_err(|e| CoreError::internal(e.to_string()))?;
    write_durable(&dir.join("outcome.json"), &json)
        .map_err(|e| io_err("write", &dir.join("outcome.json"), e))?;
    let record = SessionRecord {
        schema: SessionRecord::SCHEMA,
        id: id.clone(),
        state: SessionState::Exited {
            outcome: Outcome::SteamNotReady,
        },
        kind: r.plan.kind.clone(),
        game: r.plan.game.clone(),
        title: crate::session::title_of(r.plan),
        exe: r.plan.program.exe.as_str().to_owned(),
        prefix: r.plan.prefix.clone(),
        renderer: r.plan.chosen_choice().map(|c| c.renderer.clone()),
        launch_model: r.plan.launch_model.clone(),
        dir: r.io.dir.clone(),
        log: unix(&log)?,
        leader: None,
        pgid: None,
        wineserver: None,
        owner: Owner::current(),
        plan_inputs_hash: r.plan.provenance.inputs_hash,
        started_at_us: started,
        spawned_at_us: None,
        first_window_at_us: None,
        ended_at_us: Some(now),
        installed_prefix: r.prefix.clone(),
        runtime: r.runtime.clone(),
        outcome: Some(outcome),
    };
    journal
        .put(&record)
        .map_err(|e| CoreError::internal(format!("sessions journal: {e}")))?;
    for state in [
        SessionState::Starting,
        SessionState::Exited {
            outcome: Outcome::SteamNotReady,
        },
    ] {
        r.io.events.emit(CoreEvent::Session(SessionEvent::State {
            session: id.clone(),
            game: r.plan.game.clone(),
            state,
        }));
    }
    r.io.events.emit(CoreEvent::Session(SessionEvent::Exited {
        session: id,
        outcome: Outcome::SteamNotReady,
    }));
    Ok(record)
}

/// One launch at a time into a shared prefix, until its first window (see the module docs).
#[derive(Debug)]
pub struct LaunchSlot {
    lock: wtm_store::locks::ResourceLock,
    prefix: PrefixId,
}

/// The lock resource of a prefix's launch slot (`<data>/locks/launch-<prefix>.lock`).
pub fn slot_resource(prefix: &PrefixId) -> String {
    format!("launch-{prefix}")
}

impl LaunchSlot {
    /// Takes the slot of `prefix` under the data root `data`, waiting at most `wait` (`Busy`
    /// after it) and stopping on `cancel`.
    pub async fn acquire(
        data: &Path,
        prefix: &PrefixId,
        wait: Duration,
        cancel: &CancellationToken,
    ) -> Result<LaunchSlot, CoreError> {
        let locks = wtm_store::locks::Locks::new(wtm_store::Paths::custom(data).locks());
        let resource = slot_resource(prefix);
        let c = cancel.clone();
        let r = resource.clone();
        let lock = tokio::task::spawn_blocking(move || {
            locks.acquire(&r, wtm_store::locks::LockMode::Exclusive, wait, &|| {
                c.is_cancelled()
            })
        })
        .await
        .map_err(|e| CoreError::internal(format!("launch slot task: {e}")))?;
        match lock {
            Ok(lock) => Ok(LaunchSlot {
                lock,
                prefix: prefix.clone(),
            }),
            Err(wtm_store::StoreError::Busy { .. }) => Err(CoreError::busy(format!(
                "another launch into {prefix} has not shown its first window within {} s",
                wait.as_secs()
            ))),
            Err(wtm_store::StoreError::Cancelled) => Err(CoreError::cancelled()),
            Err(e) => Err(CoreError::internal(format!("launch slot {resource}: {e}"))),
        }
    }

    pub fn prefix(&self) -> &PrefixId {
        &self.prefix
    }

    pub fn resource(&self) -> &str {
        self.lock.resource()
    }

    /// Holds the slot until `session` shows its first window (`first_window_at_us` in the
    /// journal), ends, or `until` passes, then releases it. Returns the task (the slot is
    /// released when it ends or is aborted).
    pub fn release_at_first_window<J>(
        self,
        journal: J,
        session: SessionId,
        until: Duration,
    ) -> tokio::task::JoinHandle<SlotRelease>
    where
        J: SessionJournal + 'static,
    {
        tokio::spawn(async move {
            let why = wait_first_window(Arc::new(journal), &session, until).await;
            drop(self);
            why
        })
    }
}

/// Why a [`LaunchSlot`] was released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotRelease {
    FirstWindow,
    Ended,
    Deadline,
}

/// Polls the journal (every 50 ms, off the async workers) until `session` has a first window,
/// has ended (or is gone), or `until` passes.
pub async fn wait_first_window<J>(
    journal: Arc<J>,
    session: &SessionId,
    until: Duration,
) -> SlotRelease
where
    J: SessionJournal + 'static,
{
    let t0 = Instant::now();
    loop {
        let (j, id) = (journal.clone(), session.clone());
        match tokio::task::spawn_blocking(move || j.get(&id)).await {
            Ok(Ok(Some(r))) if r.first_window_at_us.is_some() => return SlotRelease::FirstWindow,
            Ok(Ok(Some(r))) if !r.is_live() => return SlotRelease::Ended,
            Ok(Ok(None)) => return SlotRelease::Ended,
            _ => {}
        }
        if t0.elapsed() >= until {
            return SlotRelease::Deadline;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Whether a plan's program is the `-applaunch` hand-off (§12.2 step 10; see the module docs).
pub fn is_applaunch(plan: &LaunchPlan) -> bool {
    plan.steam
        .as_ref()
        .is_some_and(|s| s.launch == SteamLaunch::Applaunch)
}

/// Whether a plan runs a Steamworks title without the client on purpose: a game launch with no
/// `SteamNeeds` that still carries the planner's own `SteamAppId` (`EnvSource::Steam`), which
/// `wtm_plan::steam::own_prefix_appid` sets only when a recipe or the user sets
/// `needs_steam_client = false` on a title whose DRM needs the client (Red Eclipse 2). Its
/// Steamworks failure lines are expected, so they do not make the session `SteamNotReady`
/// (`classify`, `Evidence::without_client`). A DRM-free route without that variable keeps the
/// signature's `SteamNotReady` and the reroute (§7.6).
pub fn runs_without_the_client(plan: &LaunchPlan) -> bool {
    matches!(plan.kind, SessionKind::Game)
        && plan.steam.is_none()
        && plan
            .env
            .entry("SteamAppId")
            .is_some_and(|e| matches!(e.source, EnvSource::Steam))
}

impl Host {
    /// Whether this is the shared Steam prefix (§9.6): its role is `SteamClient`, or its id is a
    /// `steam-…` id. Its server is the client's: a session's end or kill rung never ends it.
    pub(crate) fn is_steam_prefix(&self) -> bool {
        matches!(self.prefix.meta.role, PrefixRole::SteamClient { .. })
            || self.id.kind() == PrefixIdKind::Steam
    }
}

impl Inner {
    /// The drain of the Steam prefix after a session (§7.5 "Drain (Steam prefix)"): only the
    /// game-class processes attributed to the prefix that no live session claims are ended
    /// (SIGTERM, SIGKILL after the sweep grace); the client, its helpers and the server stay.
    /// Waits up to `settle` for them to leave by themselves first.
    pub(crate) async fn drain_steam_prefix(
        self: &Arc<Self>,
        host: &Arc<Host>,
        settle: Duration,
    ) -> Result<DrainReport, CoreError> {
        host.reap(&*self.os);
        if self.foreign_sessions_in(&host.id).await {
            // Another wintomac process runs a session here: what is left may be its (a game it
            // followed after a hand-off); that process drains when its session ends.
            return Ok(DrainReport::default());
        }
        let scope = host.scope();
        let os = self.os.clone();
        let grace = self.cfg.timings.sweep_term_grace;
        let me = i32::try_from(std::process::id()).unwrap_or(0);
        let claimed = self.claimed_pids(&host.id);
        let ours_not_game: Vec<i32> = host
            .state()
            .procs
            .iter()
            .filter(|p| p.live() && p.class != ProcClass::Game)
            .map(|p| p.pid)
            .collect();
        let report = tokio::task::spawn_blocking(move || -> std::io::Result<DrainReport> {
            let start = Instant::now();
            loop {
                let snap = Inner::snapshot(&*os)?;
                let all = snap.attribute(&scope, me);
                let leaked: Vec<_> = all
                    .iter()
                    .filter(|a| {
                        a.class == ExeClass::Game
                            && a.reason != Reason::RuntimeOnly
                            && !claimed.contains(&a.pid)
                            && !ours_not_game.contains(&a.pid)
                            && !crate::procs::is_wineserver(&a.args)
                    })
                    .cloned()
                    .collect();
                if leaked.is_empty() || start.elapsed() >= settle {
                    let survivors = if leaked.is_empty() {
                        Vec::new()
                    } else {
                        Inner::kill_attributed(&*os, &leaked, grace)
                    };
                    return Ok(DrainReport {
                        leaked,
                        candidates: Vec::new(),
                        survivors,
                    });
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
        .await
        .map_err(|e| CoreError::internal(format!("sweep task: {e}")))?
        .map_err(|e| CoreError::internal(format!("sweep: {e}")))?;
        host.reap(&*self.os);
        if !report.leaked.is_empty() {
            tracing::warn!(prefix = %host.id, leaked = report.leaked.len(), "Steam-prefix drain ended game processes");
        }
        Ok(report)
    }
}

impl Inner {
    /// Whether another live wintomac process journaled a live session in `prefix` (read off the
    /// async workers; a task that failed counts as yes, since every caller is about to end what
    /// runs in the prefix).
    pub(crate) async fn foreign_sessions_in(self: &Arc<Self>, prefix: &PrefixId) -> bool {
        let (inner, prefix) = (self.clone(), prefix.clone());
        tokio::task::spawn_blocking(move || {
            let me = inner.owner();
            inner
                .journal
                .list()
                .unwrap_or_default()
                .into_iter()
                .any(|r| {
                    r.is_live()
                        && r.prefix == prefix
                        && r.owner != me
                        && crate::session::owner_alive(&*inner.os, &r.owner)
                })
        })
        .await
        .unwrap_or(true)
    }
}

impl Supervisor {
    /// The live wineserver of `prefix` (pid and start time): the one this supervisor tracks,
    /// else the one serving the prefix as `wineserver -k` finds it (the owner of `<server
    /// dir>/lock`; without that file, a wineserver attributed to the prefix), started by another
    /// process (a Steam client a CLI left running, the app's
    /// warm server). `None` when no server runs, or when the prefix is not attached. What
    /// `PrefixProcesses::server` answers (contract-changes "WP-1.8b" item 3, "WP-3.2" item 4).
    pub fn server(&self, prefix: &PrefixId) -> Option<ProcRef> {
        let host = self.inner.host_opt(prefix)?;
        if let Some(r) = self.inner.live_server(&host) {
            return Some(r);
        }
        let pid = self.inner.existing_server(&host)?;
        let info = self.inner.os.process(pid).ok().flatten()?;
        (!info.zombie).then_some(ProcRef {
            pid,
            start_time: info.start_time,
        })
    }

    /// Whether `prefix` is attached and is the shared Steam prefix (see the module docs).
    pub fn is_steam_prefix(&self, prefix: &PrefixId) -> bool {
        self.inner
            .host_opt(prefix)
            .is_some_and(|h| h.is_steam_prefix())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_ready_errors_are_the_users_next_step() {
        for k in [
            ErrorKind::NeedsUserAction,
            ErrorKind::Timeout,
            ErrorKind::NotFound,
            ErrorKind::Conflict,
            ErrorKind::Busy,
            ErrorKind::Internal,
        ] {
            assert!(not_ready_kind(k), "{k:?}");
        }
        for k in [
            ErrorKind::InvalidInput,
            ErrorKind::Integrity,
            ErrorKind::Unsupported,
            ErrorKind::NoSpace,
            ErrorKind::Network,
        ] {
            assert!(!not_ready_kind(k), "{k:?}");
        }
    }

    /// The sign-in step is said once: added to a reason that lacks it, never to one that gives it.
    #[test]
    fn a_needs_login_reason_gives_the_sign_in_step_once() {
        let own = "The Windows Steam app needs you to sign in once. Open the Steam page, press \
                   Show Steam Window and sign in there";
        let r = not_ready_reason(own.to_owned(), SteamClientState::NeedsLogin);
        assert_eq!(r, own);
        assert_eq!(r.matches("Show Steam Window").count(), 1);
        let r = not_ready_reason(
            "the Steam client was not signed in within 60 s".to_owned(),
            SteamClientState::NeedsLogin,
        );
        assert_eq!(
            r,
            "the Steam client was not signed in within 60 s; sign in once in Valve's window: \
             open the Steam page, press Show Steam Window and sign in there"
        );
        assert_eq!(r.matches("Show Steam Window").count(), 1);
        // Another state keeps its reason as it is.
        let r = not_ready_reason("busy".to_owned(), SteamClientState::Starting);
        assert_eq!(r, "busy");
    }

    #[test]
    fn the_slot_resource_is_a_lock_name() {
        let p = PrefixId::steam_local("67e29fb3").unwrap();
        assert_eq!(slot_resource(&p), "launch-steam-local-67e29fb3");
        assert!(
            slot_resource(&p)
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        );
    }
}
