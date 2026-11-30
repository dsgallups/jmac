//! `wintomac doctor [--leaks] [--kill-leaks] [--reindex] [--json]`.
//!
//! Owner: WP-1.7 (Team Quality), then WP-4.4 in M4 (the shim registration keys, contracts E12).
//! Keys: `docs/design/interfaces/cli.md` "doctor".

use super::{CmdResult, Done, count};
use crate::cli::DoctorArgs;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::DoctorOptions;

pub(crate) async fn run(a: DoctorArgs, core: &dyn CoreApi) -> CmdResult {
    let d = core
        .doctor(DoctorOptions {
            leaks: a.leaks,
            reindex: a.reindex,
            kill_leaks: a.kill_leaks,
        })
        .await?;
    let mut r = Report::new();
    r.kv("ok", d.ok())
        .kv("installed", d.installed)
        .kv("leaks", count(d.leaks.len()))
        .kv("staging_leftovers", d.staging_leftovers)
        .opt("reindexed", d.reindexed)
        .opt("killed", d.killed)
        .opt("shim_registrations", d.shim_registrations)
        .opt("stale_shim_registrations", d.stale_shim_registrations);
    for (i, c) in d.checks.iter().enumerate() {
        r.kv(format!("check[{i}].id"), c.id.as_str())
            .kv(format!("check[{i}].status"), c.status.key())
            .kv(format!("check[{i}].message"), c.cli_text());
    }
    for (i, l) in d.leaks.iter().enumerate() {
        r.kv(format!("leak[{i}].pid"), l.pid)
            .opt(
                format!("leak[{i}].prefix"),
                l.prefix.as_ref().map(|p| p.to_string()),
            )
            .kv(format!("leak[{i}].command"), l.command.as_str());
    }
    let ok = d.ok() && !((a.leaks || a.kill_leaks) && !d.leaks.is_empty());
    Ok(Done::ok_if(r, ok))
}
