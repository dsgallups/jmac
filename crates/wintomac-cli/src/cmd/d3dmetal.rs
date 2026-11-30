//! `wintomac d3dmetal import <dmg> | status`. D3DMetal comes only from the user's own GPTK DMG
//! (hard rule 2).
//!
//! Owner: WP-1.3a (Team Graphics A). Keys: `docs/design/interfaces/cli.md` "d3dmetal".

use super::{CmdResult, Done, abs_path, job_result};
use crate::cli::D3dMetalCmd;
use crate::output::Report;
use wintomac_core::CoreApi;

pub(crate) async fn run(c: D3dMetalCmd, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match c {
        D3dMetalCmd::Import { dmg } => {
            let x = job_result!(core, core.d3dmetal_import(abs_path(&dmg)?), D3dMetalImport);
            r.kv("imported", true)
                .kv("version", x.version.as_str())
                .kv("renderer", x.renderer.as_str());
        }
        D3dMetalCmd::Status => {
            let s = core.d3dmetal_status().await?;
            r.kv("imported", s.imported)
                .opt("version", s.version.clone())
                .opt("renderer", s.renderer.as_ref().map(|x| x.to_string()))
                .opt("candidate", s.candidate.as_ref().map(|c| c.path.clone()));
        }
    }
    Ok(Done::ok(r))
}
