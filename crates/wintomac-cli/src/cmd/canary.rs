//! `wintomac canary [--matrix] [--runtime <id>] [--renderer <id>] [--fullscreen] [--json]` and
//! `canary --game <id> [--renderer <id>]` (the §10.6 probe, M4 contracts E2). Exit 0 = every
//! verdict matches `tests/wine/expectations.toml` and a probe passed.
//!
//! Owner: WP-1.7 (Team Quality), then WP-4.4 in M4 (`--game` calls WP-4.1's probe). Keys:
//! `docs/design/interfaces/cli.md` "canary".

use super::{CmdResult, Done, count, job_result, ms};
use crate::cli::CanaryArgs;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::{CanaryScopeDto, ProbeVerdict};

pub(crate) async fn run(a: CanaryArgs, core: &dyn CoreApi) -> CmdResult {
    let scope = match a.game {
        Some(game) => CanaryScopeDto::Game {
            game,
            renderer: a.renderer,
        },
        None => CanaryScopeDto::Matrix {
            runtime: a.runtime,
            renderer: a.renderer,
            fullscreen: a.fullscreen,
            full: a.matrix,
        },
    };
    let x = job_result!(core, core.canaries_run(scope), Canaries);
    let mut r = Report::new();
    r.opt("runtime", x.runtime.as_ref().map(|g| g.to_string()))
        .kv("total", count(x.cases.len()))
        .kv("passed", x.passed())
        .kv("failed", x.failed())
        .kv("unexpected", x.unexpected());
    for (i, c) in x.cases.iter().enumerate() {
        r.kv(format!("case[{i}].id"), c.case.as_str())
            .opt(
                format!("case[{i}].renderer"),
                c.renderer.as_ref().map(|x| x.to_string()),
            )
            .kv(
                format!("case[{i}].verdict"),
                if c.passed { "pass" } else { "fail" },
            )
            .kv(format!("case[{i}].expected"), c.expected.key())
            .kv(format!("case[{i}].elapsed_ms"), ms(c.elapsed))
            .opt(
                format!("case[{i}].signature"),
                c.signature.as_ref().map(|s| s.to_string()),
            )
            .opt(format!("case[{i}].reason"), c.reason.clone())
            .opt(format!("case[{i}].fps"), c.fps_milli.map(fps))
            .kv(format!("case[{i}].leaks"), c.leaks);
    }
    if let Some(p) = &x.probe {
        r.kv("probe.renderer", p.renderer.as_str())
            .kv("probe.verdict", p.verdict.key());
    }
    let probe_ok = x
        .probe
        .as_ref()
        .is_none_or(|p| p.verdict == ProbeVerdict::Pass);
    Ok(Done::ok_if(r, x.unexpected() == 0 && probe_ok))
}

/// Milli-frames per second as the program printed them: `120300` → `120.3`, `120000` → `120.0`.
fn fps(milli: u32) -> String {
    let frac = format!("{:03}", milli % 1000);
    let frac = frac.trim_end_matches('0');
    format!(
        "{}.{}",
        milli / 1000,
        if frac.is_empty() { "0" } else { frac }
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn fps_prints_milli_as_the_program_did() {
        assert_eq!(super::fps(120_300), "120.3");
        assert_eq!(super::fps(120_000), "120.0");
        assert_eq!(super::fps(4_491_250), "4491.25");
        assert_eq!(super::fps(7), "0.007");
    }
}
