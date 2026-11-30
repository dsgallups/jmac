//! `wintomac diag bundle [--game <id>]`.
//!
//! Owner: WP-1.7 (Team Quality), then WP-4.4 in M4 (the issue keys, contracts E12). Keys:
//! `docs/design/interfaces/cli.md` "diag".

use super::{CmdResult, Done, job_result};
use crate::cli::DiagCmd;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::DiagScopeDto;

pub(crate) async fn run(c: DiagCmd, core: &dyn CoreApi) -> CmdResult {
    let DiagCmd::Bundle { game } = c;
    let scope = match game {
        Some(game) => DiagScopeDto::Game { game },
        None => DiagScopeDto::All,
    };
    let x = job_result!(core, core.diag_bundle(scope), DiagBundle);
    let mut r = Report::new();
    r.kv("bundle", x.bundle.as_str())
        .kv("size_bytes", x.size.0)
        .kv("issue_title", x.issue_title.as_str())
        .kv("issue", x.issue.as_str());
    Ok(Done::ok(r))
}
