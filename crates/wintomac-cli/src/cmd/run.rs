//! `wintomac run <game-id> | --exe <path> [--prefix <id>] [--renderer <id>] [--diagnostics]
//! [--timeout S] [-- <args>]`.
//!
//! Owner: WP-1.5 (Team Supervisor), then WP-4.2 in M4 (the attempt keys, contracts E8). Keys:
//! `docs/design/interfaces/cli.md` "run".

use super::{CmdResult, Done, abs_path, count, ms};
use crate::cli::RunArgs;
use crate::exit;
use crate::output::Report;
use wintomac_core::CoreApi;
use wintomac_core::api::{PlanTarget, RunReport, RunRequest};
use wintomac_core::model::{CoreError, Outcome};

/// The keys of a finished session (`run`, `sessions stop`; also `outcome.json`'s names). Under the
/// self-healing loop they are the last attempt's, followed by A1's measured values in
/// `outcome.json`'s order and the loop's attempts (M4 contracts A1, E8): each omitted when unset.
pub(crate) fn print_outcome(r: &mut Report, x: &RunReport) {
    r.kv("outcome", x.outcome.key());
    match &x.outcome {
        Outcome::CleanExit { code } => {
            r.kv("exit_code", *code);
        }
        Outcome::Crash { code, signature } => {
            r.kv("exit_code", *code)
                .opt("signature", signature.as_ref().map(|s| s.to_string()));
        }
        Outcome::NeedsLauncher { launcher } => {
            r.kv("launcher", launcher.as_str());
        }
        _ => {}
    }
    r.kv("focus", x.focus.key())
        .kv("game_mode", x.game_mode.key())
        .kv("elapsed_ms", ms(x.elapsed))
        .kv("spawn_ms", ms(x.spawn));
    let m = &x.metrics;
    r.opt("attempt", x.attempt)
        .opt("first_window_ms", m.first_window_ms.map(ms))
        .opt("fullscreen_ms", m.fullscreen_ms.map(ms))
        .opt("frontmost_ms", m.frontmost_ms.map(ms))
        .opt("game_mode_on_ms", m.game_mode_on_ms.map(ms))
        .opt("activation_ms", m.activation_ms.map(ms))
        .opt("hitch_ms", m.hitch_ms.map(ms))
        .opt("hud_frames", m.hud_frames)
        .opt("steady_frames", m.steady.map(|s| s.frames))
        .opt("steady_p50_milli", m.steady.map(|s| s.p50_milli))
        .opt("steady_p99_milli", m.steady.map(|s| s.p99_milli))
        .opt("audio_latency_ms", m.audio_latency_ms.map(ms))
        .opt("overlay", m.overlay.clone());
    if !x.attempts.is_empty() {
        r.kv("attempts", count(x.attempts.len()));
        for (i, a) in x.attempts.iter().enumerate() {
            r.kv(format!("attempt[{i}].renderer"), a.renderer.as_str())
                .kv(format!("attempt[{i}].outcome"), a.outcome.key());
        }
    }
    if let Some((from, to)) = x.fallback() {
        r.kv("fallback", format!("{from}->{to}"));
    }
}

/// 0 for a normal end, 4 when the user must act, 1 otherwise.
pub(crate) fn outcome_code(o: &Outcome) -> u8 {
    match o {
        Outcome::CleanExit { .. } | Outcome::StoppedByUser | Outcome::LauncherHandoff => exit::OK,
        Outcome::NeedsLauncher { .. } | Outcome::SteamNotReady => exit::NEEDS_USER,
        _ => exit::FAILURE,
    }
}

pub(crate) async fn run(a: RunArgs, core: &dyn CoreApi) -> CmdResult {
    let target = match (a.game, a.exe) {
        (Some(g), _) => PlanTarget::Game(g),
        (None, Some(exe)) => PlanTarget::Exe(abs_path(&exe)?),
        (None, None) => return Err(CoreError::invalid_input("Name a game or --exe")),
    };
    let s = core
        .run(RunRequest {
            target,
            prefix: a.prefix,
            renderer: a.renderer,
            diagnostics: a.diagnostics,
            timeout_s: a.timeout,
            args: a.args,
        })
        .await?;
    let x = core.session_wait(s.session).await?;
    let mut r = Report::new();
    r.kv("session", x.session.as_str())
        .opt("game", x.game.as_ref().map(|g| g.to_string()))
        .opt("exe", x.exe.clone())
        .opt("renderer", x.renderer.as_ref().map(|g| g.to_string()));
    print_outcome(&mut r, &x);
    r.program_output(x.program_output.clone());
    let code = outcome_code(&x.outcome);
    Ok(Done::with_code(r, code, x.note.unwrap_or_default()))
}
