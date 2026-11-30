//! The display step of a launch and a warm (ARCHITECTURE §7.2 "Displays"; fix/m45-display-change).
//!
//! Wine's display state in a live wineserver does not follow a change of the macOS main
//! display: a game started on such a server opens as a 1024x768 window and lists no monitors or
//! resolutions (2026-11-28, the main display unplugged while the Steam client's server ran).
//! Only a new server repairs it. The supervisor tells which servers these are
//! (`PrefixProcesses::server_displays`, measured from the displays read before the server was
//! spawned) and never ends one for it; this step decides, before the Steam gate and the prefix
//! step of every launch and before the prefix step of a warm:
//!
//! - **A prefix in use is left.** A live session row, a program running there that no row shows
//!   (a tool another process runs, a game started from Valve's own window), a launch in the
//!   Steam prefix's slot or on its way to it: nothing is stopped, and the next launch or warm
//!   after it looks again. Until then a second game started there runs on the old server.
//! - **A game's own prefix** (and `run --exe`'s): the idle server is ended
//!   ([`refresh_game_prefix`], the way a Play ends a warm server for a probe it owes), and the
//!   launch's or the warm's own next step starts a new one. About a second, and nothing is said.
//! - **The Steam prefix**, at a launch only (`steam::manage::client_display_step`): a signed-in
//!   idle client is stopped with one notice (`steamRestartForDisplays`) and the unchanged gate
//!   starts it again; a server no client runs on is just ended; a client that is starting or
//!   waits for a login is never stopped. A change during the client's start-up inside this very
//!   launch is caught by a second round after the gate ([`MAX_ROUNDS`]). A warm (a page view, a
//!   hover) runs the same step under the same lock (`steam::manage::client_display_warm`) and
//!   never restarts the client: it says in the log that the next Play will. It does end a server
//!   no client runs on (the client quit and its `-p30` server lingers), because its own gate is
//!   about to start the client there, and it waits for a restart under way before that gate.
//!
//! [`display_step`] is the whole decision, pure. Nothing here fails a launch: a step that cannot
//! tell, or cannot end the server, leaves the launch to go on as it did before this step
//! existed.

use super::prefix_live;
use super::steam::is_steam_plan;
use crate::services::Services;
use crate::services::steam::manage;
use wtm_model::{CoreError, DisplaysSinceStart, LaunchPlan, PrefixId, ServerDisplayState};

/// How often one launch runs the step and the gate: once, and once more when the server the
/// gate brought up (or joined) is already stale. A third change is left for the next Play.
pub(crate) const MAX_ROUNDS: u32 = 2;

/// The Steam prefix's side of [`DisplayFacts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SteamSide {
    /// A process of the client runs in the prefix.
    pub client_runs: bool,
    /// The client is signed in (`SteamClientState::Ready`).
    pub ready: bool,
    /// The launch has a Steam gate, which starts a stopped client again.
    pub gate: bool,
    /// A warm asks, not a launch: it never stops a client.
    pub warm: bool,
    /// A launch holds the prefix's launch slot.
    pub launching: bool,
    /// Another launch of this process is past its display step and has not returned.
    pub other_launch_past_step: bool,
}

/// What [`display_step`] decides from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DisplayFacts {
    pub since_start: DisplaysSinceStart,
    /// A session row is live in the prefix (the journal; one that cannot be read counts).
    pub session_live: bool,
    /// A program runs in the prefix that no session row shows.
    pub in_use: bool,
    /// `None`: a game's own prefix.
    pub steam: Option<SteamSide>,
}

/// Why a changed server is left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    SessionLive,
    ProgramRuns,
    Launching,
    OtherLaunch,
    ClientNotReady,
    /// A warm asked: the client is a Play's to restart.
    Warm,
    NoGate,
    /// Another stop of the client held the stop lock for the whole wait.
    OtherStop,
    StopFailed,
}

impl Why {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Why::SessionLive => "a session runs in the prefix",
            Why::ProgramRuns => "a program runs in the prefix",
            Why::Launching => "a launch holds the prefix's launch slot",
            Why::OtherLaunch => "another launch is on its way to the prefix",
            Why::ClientNotReady => "the Steam client is starting or waits for a sign-in",
            Why::Warm => "a warm never restarts the Steam client: the next Play does",
            Why::NoGate => "this launch has no Steam gate to start the client again",
            Why::OtherStop => "another stop of the Steam client is still under way",
            Why::StopFailed => "the server could not be ended",
        }
    }

    /// Whether the launch's own gate may end the reason: a client that was starting is signed
    /// in after it, so the step looks again. Every other reason outlasts this launch.
    pub(crate) fn passes_with_the_gate(self) -> bool {
        self == Why::ClientNotReady
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplayStep {
    /// The server is fine, or nothing can be told.
    Keep,
    /// End the idle server; whatever needs one next starts a new one.
    EndServer,
    /// Stop the signed-in idle Steam client; the gate starts it again.
    RestartClient,
    Defer(Why),
}

/// The decision (see the module docs).
pub(crate) fn display_step(f: DisplayFacts) -> DisplayStep {
    match f.since_start {
        DisplaysSinceStart::Changed => {}
        // `Unknown`: no reading (no window-server session, a server nobody could record).
        // Left, like a server that is fine; to treat it as stale is this one arm.
        DisplaysSinceStart::Same | DisplaysSinceStart::Unknown => return DisplayStep::Keep,
    }
    if f.session_live {
        return DisplayStep::Defer(Why::SessionLive);
    }
    if f.in_use {
        return DisplayStep::Defer(Why::ProgramRuns);
    }
    let Some(steam) = f.steam else {
        return DisplayStep::EndServer;
    };
    if steam.launching {
        return DisplayStep::Defer(Why::Launching);
    }
    if steam.other_launch_past_step {
        return DisplayStep::Defer(Why::OtherLaunch);
    }
    match (steam.client_runs, steam.ready) {
        // The client quit or crashed and its server lingers: no client to stop or to tell of.
        (false, _) => DisplayStep::EndServer,
        // A login window, or a client still starting, is never stopped (the idle stop's rule).
        (true, false) => DisplayStep::Defer(Why::ClientNotReady),
        // A sign-in attempt and half a minute, with a notice, are not a page view's to spend.
        (true, true) if steam.warm => DisplayStep::Defer(Why::Warm),
        (true, true) if steam.gate => DisplayStep::RestartClient,
        (true, true) => DisplayStep::Defer(Why::NoGate),
    }
}

/// What the step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplayRefresh {
    /// No server, a server that is fine, or nothing could be told.
    Fresh,
    /// The stale server is gone (and, in the Steam prefix, its client).
    Replaced,
    Deferred(Why),
}

/// The step for a prefix that is not the Steam prefix: an idle server that lived across a change
/// of the main display is ended, under the prefix lock and with the journal read again as the
/// last thing before the stop (`sessions::end_warm_server`'s protocol, and its cross-process
/// gap). Never an error: a failure is logged and the caller goes on.
#[tracing::instrument(name = "display_step", skip_all, fields(prefix_id = %prefix))]
pub(crate) async fn refresh_game_prefix(s: &Services, prefix: &PrefixId) -> DisplayRefresh {
    match game_prefix_step(s, prefix).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "the display step could not finish: the launch goes on with the server there is");
            DisplayRefresh::Deferred(Why::StopFailed)
        }
    }
}

async fn game_prefix_step(s: &Services, prefix: &PrefixId) -> Result<DisplayRefresh, CoreError> {
    let procs = s.prefix_processes()?;
    // The common case costs one query: no server, or one that is fine. A prefix this process
    // has not attached answers from the server's record alone (`NotAttached` only for a changed
    // one), so a cold CLI launch pays no prefix lock here.
    match procs.server_displays(prefix).await? {
        ServerDisplayState::NoServer => return Ok(DisplayRefresh::Fresh),
        ServerDisplayState::Serving(d) if d.since_start != DisplaysSinceStart::Changed => {
            return Ok(DisplayRefresh::Fresh);
        }
        ServerDisplayState::Serving(_) | ServerDisplayState::NotAttached => {}
    }
    // From the journal alone first: a prefix where a session runs is not even attached.
    if prefix_live(s, prefix).await? {
        return Ok(deferred(Why::SessionLive));
    }
    let Some((_prefix, _lock)) = crate::services::prefix::attach_existing(s, prefix).await? else {
        return Ok(DisplayRefresh::Fresh);
    };
    let ServerDisplayState::Serving(d) = procs.server_displays(prefix).await? else {
        return Ok(DisplayRefresh::Fresh);
    };
    // Again, with nothing between this read and the stop: the wait for the prefix lock is over.
    let facts = DisplayFacts {
        since_start: d.since_start,
        session_live: prefix_live(s, prefix).await?,
        in_use: d.in_use,
        steam: None,
    };
    match display_step(facts) {
        DisplayStep::Keep => Ok(DisplayRefresh::Fresh),
        DisplayStep::Defer(why) => Ok(deferred(why)),
        DisplayStep::EndServer | DisplayStep::RestartClient => {
            tracing::info!(
                pid = d.server.pid,
                "ending an idle wineserver that lived across a change of the main display"
            );
            manage::end_idle_server(
                s,
                procs.as_ref(),
                prefix,
                d.server,
                "the main display changed while this wineserver ran",
            )
            .await?;
            Ok(DisplayRefresh::Replaced)
        }
    }
}

fn deferred(why: Why) -> DisplayRefresh {
    tracing::info!(
        why = why.text(),
        "a wineserver that lived across a change of the main display is left for now: a game \
         started on it may open as a small window"
    );
    DisplayRefresh::Deferred(why)
}

/// The step of a launch, before its Steam gate and its prefix step.
pub(crate) async fn before_launch(
    s: &Services,
    plan: &LaunchPlan,
    pass: &mut manage::DisplayPass,
) -> DisplayRefresh {
    if is_steam_plan(plan) {
        let gate = plan.steam.as_ref().is_some_and(|st| st.gate);
        manage::client_display_step(s, &plan.prefix, gate, pass).await
    } else {
        refresh_game_prefix(s, &plan.prefix).await
    }
}

/// The step of a warm, before its prefix step and its gate. The Steam client is a Play's to
/// restart (a sign-in attempt and half a minute, with a notice, are not a page view's to
/// spend): the warm says so in the log, ends only a server no client runs on, and waits for a
/// stop of the client under way before its own gate (`manage::client_display_warm`).
pub(crate) async fn before_warm(s: &Services, plan: &LaunchPlan) -> DisplayRefresh {
    if is_steam_plan(plan) {
        manage::client_display_warm(s, &plan.prefix).await
    } else {
        refresh_game_prefix(s, &plan.prefix).await
    }
}

/// Whether the server that serves `prefix` now is stale (asked after the gate: a change during
/// the client's start-up).
pub(crate) async fn changed(s: &Services, prefix: &PrefixId) -> bool {
    let Ok(procs) = s.prefix_processes() else {
        return false;
    };
    match procs.server_displays(prefix).await {
        Ok(ServerDisplayState::Serving(d)) => d.since_start == DisplaysSinceStart::Changed,
        Ok(ServerDisplayState::NotAttached) => true,
        Ok(ServerDisplayState::NoServer) | Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(since_start: DisplaysSinceStart) -> DisplayFacts {
        DisplayFacts {
            since_start,
            session_live: false,
            in_use: false,
            steam: None,
        }
    }

    /// An idle signed-in client at a gated launch.
    fn idle_client() -> SteamSide {
        SteamSide {
            client_runs: true,
            ready: true,
            gate: true,
            warm: false,
            launching: false,
            other_launch_past_step: false,
        }
    }

    fn steam(side: SteamSide) -> DisplayFacts {
        DisplayFacts {
            steam: Some(side),
            ..game(DisplaysSinceStart::Changed)
        }
    }

    #[test]
    fn display_step_keeps_a_server_that_saw_no_change_or_cannot_tell() {
        for since in [DisplaysSinceStart::Same, DisplaysSinceStart::Unknown] {
            assert_eq!(display_step(game(since)), DisplayStep::Keep);
            // Whatever else is true: nothing is looked at.
            let busy = DisplayFacts {
                session_live: true,
                in_use: true,
                steam: Some(idle_client()),
                since_start: since,
            };
            assert_eq!(display_step(busy), DisplayStep::Keep);
        }
        // The twin: the same idle prefixes with a change are replaced.
        assert_ne!(
            display_step(game(DisplaysSinceStart::Changed)),
            DisplayStep::Keep
        );
        assert_ne!(display_step(steam(idle_client())), DisplayStep::Keep);
    }

    #[test]
    fn display_step_replaces_a_changed_server_in_an_idle_prefix() {
        assert_eq!(
            display_step(game(DisplaysSinceStart::Changed)),
            DisplayStep::EndServer
        );
        assert_eq!(
            display_step(steam(idle_client())),
            DisplayStep::RestartClient
        );
        // The client quit and its server lingers: ended like a game prefix's, with or without a
        // gate, whatever the state reads (a served prefix without a client reads as starting).
        for (ready, gate) in [(false, true), (false, false), (true, false)] {
            let side = SteamSide {
                client_runs: false,
                ready,
                gate,
                ..idle_client()
            };
            assert_eq!(display_step(steam(side)), DisplayStep::EndServer);
        }
    }

    #[test]
    fn display_step_defers_while_a_session_a_program_or_a_launch_uses_the_prefix() {
        let changed = game(DisplaysSinceStart::Changed);
        assert_eq!(
            display_step(DisplayFacts {
                session_live: true,
                ..changed
            }),
            DisplayStep::Defer(Why::SessionLive)
        );
        assert_eq!(
            display_step(DisplayFacts {
                in_use: true,
                ..changed
            }),
            DisplayStep::Defer(Why::ProgramRuns)
        );
        // The same in the Steam prefix, before anything about the client.
        assert_eq!(
            display_step(DisplayFacts {
                session_live: true,
                ..steam(idle_client())
            }),
            DisplayStep::Defer(Why::SessionLive)
        );
        assert_eq!(
            display_step(DisplayFacts {
                in_use: true,
                ..steam(idle_client())
            }),
            DisplayStep::Defer(Why::ProgramRuns)
        );
        assert_eq!(
            display_step(steam(SteamSide {
                launching: true,
                ..idle_client()
            })),
            DisplayStep::Defer(Why::Launching)
        );
        assert_eq!(
            display_step(steam(SteamSide {
                other_launch_past_step: true,
                ..idle_client()
            })),
            DisplayStep::Defer(Why::OtherLaunch)
        );
    }

    #[test]
    fn display_step_never_stops_a_client_that_is_starting_or_waits_for_a_login() {
        let starting = SteamSide {
            ready: false,
            ..idle_client()
        };
        assert_eq!(
            display_step(steam(starting)),
            DisplayStep::Defer(Why::ClientNotReady)
        );
        // Only this reason is worth a second look after the launch's own gate.
        assert!(Why::ClientNotReady.passes_with_the_gate());
        for why in [
            Why::SessionLive,
            Why::ProgramRuns,
            Why::Launching,
            Why::OtherLaunch,
            Why::Warm,
            Why::NoGate,
            Why::OtherStop,
            Why::StopFailed,
        ] {
            assert!(!why.passes_with_the_gate(), "{why:?}");
            assert!(!why.text().is_empty());
        }
    }

    /// A warm (a page view, a hover) never restarts a signed-in client, with or without a gate
    /// in its plan; it ends a server no client runs on, and what holds a launch off holds it off.
    #[test]
    fn display_step_at_a_warm_ends_a_clientless_server_and_never_stops_a_client() {
        for gate in [true, false] {
            let warm = SteamSide {
                warm: true,
                gate,
                ..idle_client()
            };
            assert_eq!(display_step(steam(warm)), DisplayStep::Defer(Why::Warm));
            // The twin: the same facts at a gated launch restart the client.
            let launch = SteamSide {
                warm: false,
                ..warm
            };
            assert_eq!(
                display_step(steam(launch)) == DisplayStep::RestartClient,
                gate
            );
            let starting = SteamSide {
                ready: false,
                ..warm
            };
            assert_eq!(
                display_step(steam(starting)),
                DisplayStep::Defer(Why::ClientNotReady)
            );
            let lingering = SteamSide {
                client_runs: false,
                ..warm
            };
            assert_eq!(display_step(steam(lingering)), DisplayStep::EndServer);
            let launching = SteamSide {
                client_runs: false,
                launching: true,
                ..warm
            };
            assert_eq!(
                display_step(steam(launching)),
                DisplayStep::Defer(Why::Launching)
            );
        }
        assert_eq!(
            display_step(DisplayFacts {
                since_start: DisplaysSinceStart::Same,
                ..steam(SteamSide {
                    warm: true,
                    client_runs: false,
                    ..idle_client()
                })
            }),
            DisplayStep::Keep
        );
    }

    /// A plan in the Steam prefix without a gate: stopping a running client would leave it
    /// stopped (and the notice says "restarting").
    #[test]
    fn display_step_leaves_a_signed_in_client_when_no_gate_would_start_it_again() {
        let side = SteamSide {
            gate: false,
            ..idle_client()
        };
        assert_eq!(display_step(steam(side)), DisplayStep::Defer(Why::NoGate));
    }
}
