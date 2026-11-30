//! `wintomac bench run <game-id>|--suite no-account [--runs 3] | compare <baseline>`.
//!
//! Owner: WP-4.4 (Team Quality). Keys: `docs/design/interfaces/cli.md` "bench".

use super::{CmdResult, Done, abs_path, job_result};
use crate::cli::BenchCmd;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::{BenchRequest, BenchTargetDto};
use wintomac_core::model::CoreError;

pub(crate) async fn run(c: BenchCmd, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match c {
        BenchCmd::Run(a) => {
            let target = match (a.game, a.suite) {
                (Some(g), _) => BenchTargetDto::Game(g),
                (None, Some(s)) => BenchTargetDto::Suite(s),
                (None, None) => return Err(CoreError::invalid_input("Name a game or --suite")),
            };
            let req = BenchRequest {
                target,
                runs: a.runs,
            };
            let x = job_result!(core, core.bench_run(req), Bench);
            r.kv("target", x.target.as_str())
                .kv("runs", x.runs)
                .kv("focus", x.focus.key());
            for (i, c) in x.cases.iter().enumerate() {
                r.kv(format!("case[{i}].id"), c.id.as_str())
                    .kv(format!("case[{i}].fps_median"), c.fps_median)
                    .kv(format!("case[{i}].fps_p1_low"), c.fps_p1_low)
                    .kv(format!("case[{i}].cache"), c.cache.key())
                    .opt(
                        format!("case[{i}].stutter_per_min_milli"),
                        c.stutter_per_min_milli,
                    )
                    .opt(format!("case[{i}].frames"), c.frames)
                    .opt(
                        format!("case[{i}].renderer"),
                        c.renderer.as_ref().map(|x| x.to_string()),
                    )
                    .opt(format!("case[{i}].results"), c.results.clone())
                    .opt(format!("case[{i}].own_fps_milli"), c.own_fps_milli)
                    .opt(format!("case[{i}].fps_capped_at_hz"), c.fps_capped_at_hz);
            }
        }
        BenchCmd::Compare { baseline } => {
            let x = core.bench_compare(abs_path(&baseline)?).await?;
            r.kv("baseline", x.baseline.as_str())
                .kv("regressions", x.regressions());
            for (i, c) in x.cases.iter().enumerate() {
                r.kv(format!("case[{i}].id"), c.id.as_str())
                    .kv(format!("case[{i}].fps_median"), c.fps_median)
                    .kv(
                        format!("case[{i}].baseline_fps_median"),
                        c.baseline_fps_median,
                    )
                    .kv(
                        format!("case[{i}].verdict"),
                        if c.regressed { "regressed" } else { "ok" },
                    )
                    .kv(format!("case[{i}].cache"), c.cache.key())
                    .opt(
                        format!("case[{i}].renderer"),
                        c.renderer.as_ref().map(|x| x.to_string()),
                    )
                    .opt(
                        format!("case[{i}].stutter_per_min_milli"),
                        c.stutter_per_min_milli,
                    )
                    .opt(
                        format!("case[{i}].baseline_stutter_per_min_milli"),
                        c.baseline_stutter_per_min_milli,
                    )
                    .opt(format!("case[{i}].own_fps_milli"), c.own_fps_milli)
                    .opt(
                        format!("case[{i}].baseline_own_fps_milli"),
                        c.baseline_own_fps_milli,
                    )
                    .opt(format!("case[{i}].fps_capped_at_hz"), c.fps_capped_at_hz)
                    .opt(
                        format!("case[{i}].baseline_fps_capped_at_hz"),
                        c.baseline_fps_capped_at_hz,
                    );
            }
            let ok = x.regressions() == 0;
            return Ok(Done::ok_if(r, ok));
        }
    }
    Ok(Done::ok(r))
}
