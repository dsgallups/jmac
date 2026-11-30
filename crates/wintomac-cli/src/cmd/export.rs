//! `wintomac export <game-id> --mode standalone|linked [--dest <dir>] [--no-game-files]`.
//!
//! Owner: WP-5.1 (Team Export). Keys: `docs/design/interfaces/cli.md` "export".

use super::{CmdResult, Done, abs_path, job_result, ms};
use crate::cli::ExportArgs;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::ExportRequestDto;

pub(crate) async fn run(a: ExportArgs, core: &dyn CoreApi) -> CmdResult {
    let req = ExportRequestDto {
        mode: Some(a.mode.into()),
        include_game_files: !a.no_game_files,
        dest: a.dest.map(|d| abs_path(&d)).transpose()?,
        d3dmetal_this_mac: false,
    };
    let x = job_result!(core, core.export_create(a.game, req), Export);
    let mut r = Report::new();
    r.kv("game", x.game.as_str())
        .kv("mode", x.mode.key())
        .kv("bundle", x.bundle.as_str())
        .kv("size_bytes", x.size.0)
        .kv("elapsed_ms", ms(x.elapsed));
    for (i, w) in x.warnings.iter().enumerate() {
        r.kv(format!("warning[{i}]"), w.key());
    }
    Ok(Done::ok(r))
}
