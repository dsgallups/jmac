//! `wintomac sessions | stop <session-id> [--force]`.
//!
//! Owner: WP-1.5 (Team Supervisor), then WP-4.2 in M4 (`stop` on any attempt of the loop, E8).
//! Keys: `docs/design/interfaces/cli.md` "sessions".

use super::run::print_outcome;
use super::{CmdResult, Done, count};
use crate::cli::{SessionsArgs, SessionsCmd};
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::StopModeDto;

pub(crate) async fn run(a: SessionsArgs, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match a.command {
        None => {
            let list = core.sessions_list().await?;
            r.kv("count", count(list.len()));
            for (i, s) in list.iter().enumerate() {
                r.kv(format!("session[{i}].id"), s.id.as_str())
                    .opt(
                        format!("session[{i}].game"),
                        s.game.as_ref().map(|g| g.to_string()),
                    )
                    .kv(format!("session[{i}].title"), s.title.as_str())
                    .kv(format!("session[{i}].state"), s.state.key())
                    .opt(
                        format!("session[{i}].renderer"),
                        s.renderer.as_ref().map(|x| x.to_string()),
                    );
            }
        }
        Some(SessionsCmd::Stop { session, force }) => {
            let mode = if force {
                StopModeDto::Force
            } else {
                StopModeDto::Graceful
            };
            core.session_stop(session.clone(), mode).await?;
            let x = core.session_wait(session.clone()).await?;
            r.kv("session", session.as_str())
                .kv("stopped", true)
                .kv("mode", mode.key());
            print_outcome(&mut r, &x);
        }
    }
    Ok(Done::ok(r))
}
