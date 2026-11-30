//! `wintomac uninstall [--keep-games] [--keep-exports] [--yes]`. Without `--yes` it prints the
//! preview and exits 4 (needs user action).
//!
//! Owner: WP-6.8 (Team Export). Keys: `docs/design/interfaces/cli.md` "uninstall".

use super::{CmdResult, Done, job_result, print_preview};
use crate::cli::UninstallArgs;
use crate::exit;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::UninstallOptionsDto;

pub(crate) async fn run(a: UninstallArgs, core: &dyn CoreApi) -> CmdResult {
    let o = UninstallOptionsDto {
        keep_games: a.keep_games,
        keep_exports: a.keep_exports,
    };
    let mut r = Report::new();
    if !a.yes {
        let p = core.uninstall_preview(o).await?;
        r.kv("confirmed", false);
        print_preview(&mut r, &p);
        return Ok(Done::with_code(
            r,
            exit::NEEDS_USER,
            "jmac: nothing was removed; re-run with --yes to uninstall\n",
        ));
    }
    let x = job_result!(core, core.uninstall(o), Removal);
    r.kv("confirmed", true)
        .kv("uninstalled", true)
        .kv("removed", x.removed)
        .kv("freed_bytes", x.freed.0)
        .kv("kept_games", a.keep_games)
        .kv("kept_exports", a.keep_exports);
    Ok(Done::ok(r))
}
