//! `wintomac template build <runtime-id> [--rebuild]`.
//!
//! Owner: WP-1.2 (Team Runtime). Keys: `docs/design/interfaces/cli.md` "template".

use super::{CmdResult, Done, job_result, ms};
use crate::cli::TemplateCmd;
use crate::output::Report;
use wintomac_core::CoreApi;

pub(crate) async fn run(c: TemplateCmd, core: &dyn CoreApi) -> CmdResult {
    let TemplateCmd::Build { runtime, rebuild } = c;
    let t = job_result!(core, core.template_build(runtime, rebuild), Template);
    let mut r = Report::new();
    r.kv("template", t.template.to_string())
        .kv("runtime", t.runtime.as_str())
        .kv("ready", t.ready)
        .kv("reused", t.reused)
        .kv("canaries_passed", t.canaries_passed)
        .kv("canaries_failed", t.canaries_failed)
        .kv("elapsed_ms", ms(t.elapsed));
    Ok(Done::ok_if(r, t.ready))
}
