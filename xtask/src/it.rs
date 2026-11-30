//! `cargo xtask it [--fullscreen] [--network] [--timeout SECS] [-- <nextest args>]`: the Wine
//! integration tier (T3/T3f/T3n, ARCHITECTURE §19) =
//! `cargo nextest run -p wtm-it --features wine-it --profile wine`, serial (the `wine` test
//! group), each case taking `$DEV/wine.lock` itself (`wtm_it::WineCase`).
//!
//! - `--fullscreen` adds the `fullscreen` feature and holds `$DEV/gui.lock` for the whole run
//!   (exporting `WINTOMAC_DEV_GUI_LOCK_HELD`, so the cases re-enter it). Attended-lite: run it only
//!   in a window the user approved.
//! - `--network` adds the `network` feature.
//! - Every case of one run shares `$DEV/it/<run>` (`WTM_IT_RUN`, set here when unset).
//! - A skipped case fails (`wtm_it::skipped`) unless `WTM_IT_ALLOW_SKIP=1` is set by the caller.
//! - The run is bounded by `--timeout` (4 h by default; each case has nextest's 5 min bound).
//! - Exit status: nextest's (0 = every selected case passed).
//!
//! Implemented by Core in M0 (the runner is fully specified and WP-1.2/WP-1.5 accept with it).
//! Owner from M1: WP-1.7 (Quality).

use crate::util;
use anyhow::{Context, Result};
use std::process::ExitCode;
use std::time::Duration;
use wtm_testkit::locks::{
    AcquireOptions, Host as _, LockError, LockKind, LockPath, SystemHost, acquire,
};

/// The default `--timeout` of the whole run.
const DEFAULT_TIMEOUT_S: u64 = 4 * 60 * 60;

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Fullscreen / native-feel cases (attended-lite; takes $DEV/gui.lock)
    #[arg(long)]
    pub fullscreen: bool,
    /// Network cases (onboarding over the real upstream URLs)
    #[arg(long)]
    pub network: bool,
    /// Kill the run after SECS
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_TIMEOUT_S)]
    pub timeout: u64,
    /// Extra arguments passed to `cargo nextest run`
    #[arg(last = true, value_name = "NEXTEST_ARGS")]
    pub nextest_args: Vec<String>,
}

/// The `cargo nextest run` arguments for `args`.
pub fn nextest_argv(args: &Args) -> Vec<String> {
    let mut features = vec!["wine-it"];
    if args.fullscreen {
        features.push("fullscreen");
    }
    if args.network {
        features.push("network");
    }
    let mut v: Vec<String> = [
        "nextest",
        "run",
        "-p",
        "wtm-it",
        "--features",
        &features.join(","),
        "--profile",
        "wine",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    v.extend(args.nextest_args.iter().cloned());
    v
}

pub fn run(args: Args) -> Result<ExitCode> {
    let host = SystemHost::new();
    let mut cmd = util::cargo();
    cmd.args(nextest_argv(&args));
    if std::env::var_os("WTM_IT_RUN").is_none_or(|v| v.is_empty()) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        cmd.env("WTM_IT_RUN", format!("{secs}-{}", host.pid()));
    }
    let gui = if args.fullscreen {
        let path = LockPath::for_kind(LockKind::Gui, &host)?;
        let opts = AcquireOptions {
            cmd: "cargo xtask it --fullscreen".into(),
            ..AcquireOptions::default()
        };
        let guard = match acquire(&path, &opts, &host, &mut |ev| {
            eprintln!(
                "xtask it: waiting for {} (held by {}; waited {} s)",
                ev.lock.dir().display(),
                ev.owner
                    .map(|o| o.to_string())
                    .unwrap_or_else(|| "an unknown holder".into()),
                ev.waited.as_secs()
            );
        }) {
            Ok(g) => g,
            Err(e @ LockError::TimedOut { .. }) => {
                eprintln!("xtask it: {e}");
                return Ok(ExitCode::FAILURE);
            }
            Err(e) => return Err(e).context("taking the gui lock"),
        };
        cmd.env(LockKind::Gui.held_env(), host.pid().to_string());
        Some(guard)
    } else {
        None
    };
    let status = util::run_inherit(&mut cmd, Duration::from_secs(args.timeout));
    if let Some(g) = gui
        && let Err(e) = g.release()
    {
        eprintln!("xtask it: {e}");
    }
    let status = status?;
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(c) => ExitCode::from(u8::try_from(c).unwrap_or(1)),
        None => ExitCode::FAILURE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_runs_the_wine_profile_with_the_right_features() {
        let a = Args {
            fullscreen: false,
            network: false,
            timeout: 1,
            nextest_args: vec!["-E".into(), "test(prefix_)".into()],
        };
        assert_eq!(
            nextest_argv(&a).join(" "),
            "nextest run -p wtm-it --features wine-it --profile wine -E test(prefix_)"
        );
        let a = Args {
            fullscreen: true,
            network: true,
            timeout: 1,
            nextest_args: vec![],
        };
        assert_eq!(
            nextest_argv(&a).join(" "),
            "nextest run -p wtm-it --features wine-it,fullscreen,network --profile wine"
        );
    }
}
