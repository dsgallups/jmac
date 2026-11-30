//! `wintomac export-prepare --game <id> --emit <path>` (internal, used by linked stubs).
//!
//! Owner: WP-5.5 (Team Supervisor). Keys: `docs/design/interfaces/cli.md` "export-prepare".

use super::{CmdResult, Done, abs_path};
use crate::cli::ExportPrepareArgs;
use crate::output::Report;
use wintomac_core::CoreApi;

pub(crate) async fn run(a: ExportPrepareArgs, core: &dyn CoreApi) -> CmdResult {
    let x = core.export_prepare(a.game, abs_path(&a.emit)?).await?;
    let mut r = Report::new();
    r.kv("game", x.game.as_str())
        .kv("emitted", x.emitted.as_str())
        .kv("inputs_hash", x.inputs_hash.as_str());
    Ok(Done::ok(r))
}
