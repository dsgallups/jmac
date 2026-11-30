//! `wintomac replay <plan.json>`: re-plan from the recorded inputs; exit 1 on a difference.
//!
//! Owner: WP-4.4 (Team Quality). Keys: `docs/design/interfaces/cli.md` "replay".

use super::{CmdResult, Done, abs_path};
use crate::cli::ReplayArgs;
use crate::output::Report;
use wintomac_core::CoreApi;

pub(crate) async fn run(a: ReplayArgs, core: &dyn CoreApi) -> CmdResult {
    let x = core.replay(abs_path(&a.plan)?).await?;
    let mut r = Report::new();
    r.kv("plan", x.plan.as_str())
        .kv("inputs_hash", x.inputs_hash.as_str())
        .kv("matches", x.matches);
    for (i, d) in x.diffs.iter().enumerate() {
        r.kv(format!("diff[{i}]"), d.as_str());
    }
    Ok(Done::ok_if(r, x.matches))
}
