//! `wintomac recipe lint [path] | explain <game-id> | share <game-id> --rating <r> |
//! hint <appid>`.
//!
//! Owner: WP-1.6 (Team Compat), then WP-4.3 in M4 (`share`, `hint`; contracts E10). Keys:
//! `docs/design/interfaces/cli.md` "recipe".

use super::{CmdResult, Done, abs_path};
use crate::cli::RecipeCmd;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::ShareRunDto;

pub(crate) async fn run(c: RecipeCmd, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match c {
        RecipeCmd::Lint { path } => {
            let path = path.map(|p| abs_path(&p)).transpose()?;
            let x = core.recipe_lint(path).await?;
            r.kv("files", x.files)
                .kv("errors", x.errors())
                .kv("warnings", x.warnings());
            for (i, p) in x.problems.iter().enumerate() {
                r.kv(format!("problem[{i}].file"), p.file.as_str())
                    .kv(format!("problem[{i}].level"), p.level.key())
                    .kv(format!("problem[{i}].message"), p.message.as_str());
            }
            let ok = x.errors() == 0;
            return Ok(Done::ok_if(r, ok));
        }
        RecipeCmd::Explain { id } => {
            let x = core.recipe_explain(id).await?;
            r.kv("game", x.game.as_str())
                .opt("recipe", x.recipe.clone())
                .opt("rev", x.rev.clone())
                .opt("engine", x.engine.clone())
                .kv("rating", x.rating.key());
            for (i, v) in x.variants.iter().enumerate() {
                r.kv(format!("variant[{i}]"), *v);
            }
            for (i, f) in x.flags.iter().enumerate() {
                r.kv(format!("flag[{i}]"), f.as_str());
            }
            for (i, l) in x.layers.iter().enumerate() {
                r.kv(format!("layer[{i}]"), l.key());
            }
        }
        RecipeCmd::Share { game, rating } => {
            let run = ShareRunDto {
                rating: rating.into(),
                fps_median_milli: None,
                fps_p1_low_milli: None,
            };
            let x = core.game_share_result(game, run).await?;
            r.kv("file", x.file.as_str()).kv("new_file", x.new_file);
            // The snippet follows the keys verbatim, after a `---` line (as a program's output
            // does): it is TOML to paste, not keys.
            let lines = std::iter::once("---".to_owned())
                .chain(x.text.lines().map(str::to_owned))
                .collect();
            r.program_output(lines);
        }
        RecipeCmd::Hint { appid } => {
            let p = core.protondb_hint(appid).await?;
            let a = core.anticheat_hint(appid).await?;
            if let Some(p) = &p {
                r.kv("protondb.tier", p.tier.key())
                    .kv("protondb.reports", p.reports)
                    .kv("protondb.snapshot", p.snapshot.as_str())
                    .opt("protondb.source", p.source.map(|s| s.key()));
            }
            if let Some(a) = &a {
                r.kv("anticheat.support", a.support.key());
            }
        }
    }
    Ok(Done::ok(r))
}
