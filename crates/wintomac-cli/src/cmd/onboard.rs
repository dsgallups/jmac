//! `wintomac onboard`: "Install the game engine" (§8.3), the job the app's Install button starts:
//! the onboarding set, the template and its canaries.
//!
//! Owner: WP-3.6's job, WP-3.7's command. Keys: `docs/design/interfaces/cli.md` "onboard". T0 is
//! `elapsed_ms` against 180 000 + `download_ms` (§11.1).

use super::{CmdResult, Done, job_result, ms};
use crate::output::Report;
use wintomac_core::CoreApi;

pub(crate) async fn run(core: &dyn CoreApi) -> CmdResult {
    let x = job_result!(core, core.onboard(), Onboard);
    let mut r = Report::new();
    r.kv("installed", super::count(x.installed.len()))
        .kv("fetched_bytes", x.fetched.0)
        .kv("download_ms", ms(x.download))
        .kv("template", x.template.to_string())
        .kv("canaries_passed", x.canaries_passed)
        .kv("canaries_run", x.canaries_run)
        .kv("elapsed_ms", ms(x.elapsed));
    for (i, a) in x.installed.iter().enumerate() {
        r.kv(format!("artifact[{i}]"), a.id.as_str());
    }
    Ok(Done::ok(r))
}
