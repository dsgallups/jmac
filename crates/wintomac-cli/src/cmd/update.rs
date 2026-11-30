//! `wintomac update check` (never downloads a release, §24).
//!
//! Owner: WP-3.8 (Team Export). Keys: `docs/design/interfaces/cli.md` "update".

use super::{CmdResult, Done};
use crate::cli::UpdateCmd;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::model::ReleaseChannel;

pub(crate) async fn run(c: UpdateCmd, core: &dyn CoreApi) -> CmdResult {
    let UpdateCmd::Check = c;
    let latest = core.update_check().await?;
    let info = core.app_info().await?;
    let mut r = Report::new();
    r.kv("current", info.version.as_str())
        .kv("available", latest.is_some());
    if let Some(l) = latest {
        r.kv("latest", l.version.as_str())
            .kv(
                "channel",
                match l.channel {
                    ReleaseChannel::Stable => "stable",
                    ReleaseChannel::Candidate => "candidate",
                },
            )
            .kv("url", l.url.as_str())
            .kv("published", l.published.as_str());
    }
    Ok(Done::ok(r))
}
