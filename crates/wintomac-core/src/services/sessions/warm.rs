//! `game_warm` (ARCHITECTURE §11.5 items 1 and 4, §7.2 "Linger"; MILESTONES WP-3.2 task 4): the
//! speculative warm while a game's page is visible.
//!
//! The same first steps as a launch (§3.2): the shim (`wtm_shim::ensure`) and the plan
//! (`library::launch_plan`), then what makes Play cheap:
//!
//! - **A game's own prefix** (and `run --exe`'s `s-exe-<rt8>`): the prefix step (`prefix::
//!   ensure_for_launch`: created from the template when missing, `d:` where the plan expects it,
//!   the plan's ops reconciled), the server with `-p30` and the plan's exact `PrefixEnv`
//!   (`PrefixProcesses::ensure_server(…, Linger::WARM)`), and one Windows client: the shim's
//!   one-time pre-warm, or a throwaway `cmd /c exit` once the bundle has had it, because the first
//!   client of a server starts the prefix's system processes. Play then finds the prefix
//!   reconciled, the bundle pre-warmed, the server up and those processes running: T2 (≤ 0.5 s to
//!   the process). An unused server exits by itself 30 s later.
//! - **A game whose plan still owes a canary probe** (§10.6: the chosen renderer step has no
//!   verdict on this Mac yet): the shim, the plan and the prefix step only; the server stays down
//!   (no pre-warm, no client). The first Play runs that probe before its launch (`start_attempt`,
//!   `run_probe`) in a throwaway clone of this prefix, and a clone is refused `busy` while a
//!   server serves the prefix, so a warm server would make that Play skip the probe ("canary
//!   probe not run"). A probe opens a window, so a warm (a hover, a page view) never runs it
//!   itself, and a warm ends nothing to make room for it. That Play is a cold start (T3) on a
//!   reconciled prefix, once per probe key; once the verdict is recorded the next warm is the full
//!   one above (open item `warm-skips-probe`, option (c); contract-changes "M4: follow-up
//!   canary-game-needs-prefix" §2). The warm decides from its own plan (no `--renderer`), so a
//!   plan that comes to owe a probe after a full warm (the chain reordered in the UI, a CLI `run
//!   --renderer`) finds its `-p30` server: that Play's probe ends it first
//!   (`sessions::end_warm_server`), at the same cost. A probe that cannot run at all (an error
//!   rather than a verdict) stays owed, and so the warm stays cold for that game until it runs.
//! - **The shared Steam prefix** (§11.5 item 4: "the Steam client host starts the client in the
//!   background when a Steamworks game's page opens"): the Steam gate's client start
//!   (`-silent`, never Valve's window); the server is the client's (`-p30` while it runs). The
//!   prefix is not reconciled: its registry deltas are the launch's own, applied under the
//!   launch slot (`steam::slot`). A client that is not ready is `needs_user_action` with the
//!   gate's reason. A warm never provisions (`manage::warm_host`): that is a real launch's cost,
//!   not a page view's, so an absent client is simply not warmed. An owed probe does not hold the
//!   client back, and a probe never ends the client: the client's server serves the Steam prefix
//!   whenever the client runs (it stays up 10 min after the last Steamworks session, §12.2), so a
//!   probe of a Steam-prefix title runs only while no client does. With the warm on (the default)
//!   the page view has started the client, so a Steamworks title's first Play from the UI does
//!   not run the probe it owes ("canary probe not run"); the launch goes on unvalidated, and the
//!   loop's fallback still covers a renderer that fails. Proposed open item `steam-prefix-probe`.
//!
//! A warm never runs a game: nothing is journaled, and a prefix where a session is live is left
//! alone (its server is up already).
//!
//! **Displays** (§7.2 "Displays", `sessions::displays`): a warm of a game's own prefix first ends
//! an idle server there that lived across a change of the main display, so the server it leaves
//! is one a game can use. It never restarts the Steam client for that: the next Play does. In
//! the Steam prefix it ends such a server only when no client runs on it (its gate would start
//! the client there), and it waits, under the root's stop lock, for a stop of the client that is
//! under way before that gate, as a launch does.
//!
//! Owner: WP-3.2 (Team Supervisor).

use super::steam::is_steam_plan;
use super::{LaunchRequest, LaunchSteps, ProductSteps, prefix_live, prewarm};
use crate::api::PlanTarget;
use crate::services::Services;
use std::time::Duration;
use wtm_model::{CancellationToken, CoreError, GameId, JobCx, Linger, ProgressSink, WineTool};
use wtm_supervisor::steam::{GatePolicy, GateVerdict};

/// How long the warm's throwaway client may take (a hang is a failure, never a wait).
const CLIENT_DEADLINE: Duration = Duration::from_secs(10);

/// What a warm did (for tests and the log).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Warmed {
    /// The game's prefix is ready and its server lingers 30 s.
    Prefix,
    /// The game's prefix is ready, and its server is left down for the canary probe the first
    /// Play owes (§10.6).
    ProbeOwed,
    /// The Steam client is signed in (the shared prefix's server is the client's).
    SteamClient,
    /// A session already runs in the prefix: nothing to do.
    Busy,
}

pub(crate) async fn game_warm(s: &Services, id: GameId) -> Result<(), CoreError> {
    warm(&ProductSteps::new(s), id).await.map(|_| ())
}

pub(crate) async fn warm(steps: &ProductSteps<'_>, id: GameId) -> Result<Warmed, CoreError> {
    let s = steps.s;
    let req = LaunchRequest {
        target: PlanTarget::Game(id.clone()),
        prefix: None,
        renderer: None,
        diagnostics: false,
        args: Vec::new(),
        timeout_s: None,
    };
    let shim = steps.ensure_shim(&req).await?;
    let (c, probe) = steps.plan_owing(&req, &shim, req.options()).await?;
    let plan = &c.plan;
    if prefix_live(s, &plan.prefix).await? {
        return Ok(Warmed::Busy);
    }
    // §7.2 "Displays": an idle server of the game's own prefix that lived across a change of the
    // main display is ended before the prefix step (whose reconcile would run through it), so the
    // warm below starts a new one. A running Steam client is left to the next Play; a stale
    // server no client runs on is ended, and a stop of the client under way is waited for, before
    // the gate below starts the client.
    let refresh = super::displays::before_warm(s, plan).await;
    tracing::debug!(?refresh, "the warm's display step");
    if is_steam_plan(plan) {
        if plan.steam.as_ref().is_some_and(|st| st.gate) {
            let cx = JobCx::new(
                CancellationToken::new(),
                ProgressSink::null(),
                s.bus.clone(),
            );
            let host = crate::services::steam::manage::warm_host(s);
            let policy = GatePolicy {
                timeout: steps.gate.timeout,
                cancel_grace: steps.gate.cancel_grace,
            };
            if let GateVerdict::NotReady { reason, state, .. } =
                wtm_supervisor::steam::pass_gate(&*host, &policy, &cx).await?
            {
                // The gate's reason names the Steam page; the CLI's way stays in `detail`.
                let e = CoreError::needs_user_action(reason);
                return Err(if state == wtm_model::SteamClientState::NeedsLogin {
                    e.with_detail("`jmac steam client show` brings up Valve's window")
                } else {
                    e
                });
            }
        }
        return Ok(Warmed::SteamClient);
    }
    let d = crate::services::library::launch_drive_root(s, &req.target).await?;
    crate::services::prefix::ensure_for_launch(s, plan, Some(&d)).await?;
    if let Some(case) = probe {
        // No server, no pre-warm, no client: the first Play's probe clones this prefix, which a
        // served prefix refuses (see the module docs).
        tracing::info!(game = %id, canary = %case.canary, "the warm leaves the server down for the canary probe the first Play owes");
        return Ok(Warmed::ProbeOwed);
    }
    let pp = s.prefix_processes()?;
    // `-p30` with the plan's prefix environment: the launch finds this server and keeps it.
    let handle = pp.ensure_server(&plan.prefix, Linger::WARM).await?;
    match c.shim.as_ref().and_then(|e| e.prewarm.as_ref()) {
        Some(pw) => prewarm(s, &steps.shims, &plan.prefix, pw).await,
        None => {
            // A server alone is not T2: the first client of a new server starts the prefix's
            // system processes, about 1.1 s of a Play (measured: 1,136 ms, then 300 ms for
            // `cmd /c echo` on the same server). A throwaway client pays that here, and they stay
            // up as long as the server lingers. A failure only leaves that cost to the launch.
            if let Err(e) = pp
                .run_tool(&handle, WineTool::Cmd(vec!["exit".into()]), CLIENT_DEADLINE)
                .await
            {
                tracing::warn!("the warm's first client failed: {}", e.message);
            }
        }
    }
    Ok(Warmed::Prefix)
}
