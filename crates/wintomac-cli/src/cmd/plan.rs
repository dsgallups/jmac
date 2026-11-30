//! `wintomac plan <game-id> | --exe <path> [--renderer <id>] [--json]`.
//!
//! Owner: WP-1.3b (Team Graphics B). Keys: `docs/design/interfaces/cli.md` "plan".

use super::{CmdResult, Done, abs_path, print_chain, print_rejections, print_values};
use crate::cli::PlanArgs;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::{PlanRequest, PlanTarget};
use wintomac_core::model::CoreError;

pub(crate) async fn run(a: PlanArgs, core: &dyn CoreApi) -> CmdResult {
    let target = match (a.game, a.exe) {
        (Some(g), _) => PlanTarget::Game(g),
        (None, Some(exe)) => PlanTarget::Exe(abs_path(&exe)?),
        (None, None) => return Err(CoreError::invalid_input("Name a game or --exe")),
    };
    let p = core
        .plan(PlanRequest {
            target,
            renderer: a.renderer,
        })
        .await?;
    let mut r = Report::new();
    r.opt("game", p.game.as_ref().map(|g| g.to_string()))
        .opt("exe", p.exe.clone())
        .opt("prefix", p.prefix.as_ref().map(|x| x.to_string()))
        .kv("runtime", p.runtime.as_str())
        .kv("lane", p.lane.as_str())
        .kv("launch_model", p.launch_model.as_str())
        .kv("sync", p.sync.key());
    print_chain(&mut r, &p.chain);
    print_values(&mut r, &p.values);
    print_rejections(&mut r, &p.rejections);
    r.kv("inputs_hash", p.inputs_hash.as_str());
    Ok(Done::ok(r))
}
