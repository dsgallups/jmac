//! `wintomac game add <exe> [--title T] | install-from <installer> [--title T] [--interactive] |
//! list | scan <id> | explain <id> | remove <id> [--delete-files] | warm <id> |
//! reset-learned <id>`.
//!
//! Owner: WP-1.3b (Team Graphics B), then WP-4.1 in M4 (`reset-learned`); `install-from`'s data
//! WP-4.7 (Core wrote its handler in M4 Wave 0, contracts E7, so WP-4.7 never edits this file),
//! `warm` WP-3.2, `explain`'s `steam_route` Core (an M4 follow-up). Keys:
//! `docs/design/interfaces/cli.md` "game".

use super::{
    CmdResult, Done, abs_path, count, job_result, print_chain, print_rejections, print_scan,
    print_values,
};
use crate::cli::GameCmd;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::{AddLocalGame, GameQuery, GameSummary, InstallerOptions};

fn summary(r: &mut Report, g: &GameSummary) {
    r.kv("game", g.id.as_str())
        .kv("title", g.title.as_str())
        .kv("state", g.state.key());
}

pub(crate) async fn run(c: GameCmd, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match c {
        GameCmd::Add { exe, title } => {
            let g = core
                .game_add_local(AddLocalGame {
                    exe: abs_path(&exe)?,
                    title,
                })
                .await?;
            summary(&mut r, &g);
        }
        GameCmd::InstallFrom {
            installer,
            title,
            interactive,
        } => {
            let o = InstallerOptions { title, interactive };
            let x = job_result!(
                core,
                core.game_run_installer(abs_path(&installer)?, o),
                GameInstalled
            );
            summary(&mut r, &x.game);
            r.kv("exe", x.exe.as_str())
                .kv("prefix", x.prefix.as_str())
                .kv("installer_kind", x.installer_kind.key());
        }
        GameCmd::List => {
            let page = core.games_list(GameQuery::default()).await?;
            r.kv("count", count(page.games.len()));
            for (i, g) in page.games.iter().enumerate() {
                r.kv(format!("game[{i}].id"), g.id.as_str())
                    .kv(format!("game[{i}].title"), g.title.as_str())
                    .kv(format!("game[{i}].state"), g.state.key())
                    .kv(format!("game[{i}].rating"), g.rating.key())
                    .opt(
                        format!("game[{i}].renderer"),
                        g.renderer.as_ref().map(|x| x.to_string()),
                    );
            }
        }
        GameCmd::Scan { id } => {
            let s = job_result!(core, core.game_scan(id), Scan);
            r.kv("game", s.game.as_str());
            print_scan(&mut r, &s);
        }
        GameCmd::Explain { id } => {
            let e = core.game_explain(id.clone()).await?;
            // The page's learned route (`GameDetail.steam_route`; kickoff §11a decision 3 names
            // its key for a `game show`, which is this command).
            let steam_route = core.game_get(id).await?.steam_route;
            r.kv("game", e.game.as_str())
                .opt("prefix", e.prefix.as_ref().map(|p| p.to_string()))
                .opt("runtime", e.runtime.as_ref().map(|p| p.to_string()))
                .opt("steam_route", steam_route.then_some(true));
            print_chain(&mut r, &e.chain);
            print_values(&mut r, &e.values);
            print_rejections(&mut r, &e.rejections);
        }
        GameCmd::Remove { id, delete_files } => {
            let x = job_result!(core, core.game_remove(id.clone(), delete_files), Removal);
            r.kv("game", id.as_str())
                .kv("removed", x.removed > 0)
                .kv("deleted_files", delete_files)
                .kv("freed_bytes", x.freed.0);
        }
        GameCmd::Warm { id } => {
            core.game_warm(id.clone()).await?;
            r.kv("game", id.as_str()).kv("warm", true);
        }
        GameCmd::ResetLearned { id } => {
            core.game_reset_learned(id.clone()).await?;
            r.kv("game", id.as_str()).kv("reset", true);
        }
    }
    Ok(Done::ok(r))
}
