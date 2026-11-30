//! `cargo xtask locks [--clear-stale]`: prints the state of `$DEV/gui.lock` and `$DEV/wine.lock`
//! as stable `key=value` lines and exits 0 (ARCHITECTURE §19). Owner: Core (WP-0.1).
//!
//! Keys (frozen in docs/design/interfaces/xtask.md), with `<lock>` = `gui` | `wine`:
//! `boot_time`, `<lock>.path`, `<lock>.state` (`free` | `held` | `stale` | `invalid`), and when
//! held or stale `<lock>.age_s` plus either `<lock>.owner=none` or `<lock>.owner_pid`,
//! `<lock>.owner_boot`, `<lock>.owner_worktree`, `<lock>.owner_cmd`, `<lock>.owner_started`;
//! `<lock>.stale_reason` (`predates-boot` | `owner-dead`); with
//! `--clear-stale`, `<lock>.cleared` (`yes` | `no`) for each stale lock.

use anyhow::Result;
use std::process::ExitCode;
use std::time::SystemTime;
use wtm_testkit::locks::{
    Host, LockError, LockKind, LockPath, LockState, SystemHost, clear_stale, inspect,
};

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Reclaim locks that are stale (left by an earlier boot or a dead owner)
    #[arg(long)]
    pub clear_stale: bool,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let host = SystemHost::new();
    for line in report(&host, args.clear_stale)? {
        println!("{line}");
    }
    Ok(ExitCode::SUCCESS)
}

/// The `key=value` lines for both locks.
pub fn report(host: &dyn Host, clear: bool) -> Result<Vec<String>> {
    let mut out = vec![format!("boot_time={}", host.boot_time()?)];
    for kind in LockKind::ALL {
        let path = LockPath::for_kind(kind, host)?;
        let n = kind.name();
        out.push(format!("{n}.path={}", path.dir().display()));
        let state = match inspect(&path, host) {
            Ok(s) => s,
            Err(e @ LockError::NotADirectory(_)) => {
                out.push(format!("{n}.state=invalid"));
                out.push(format!("{n}.error={e}"));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        out.extend(state_lines(n, &state, host.now()));
        if clear && matches!(state, LockState::Stale { .. }) {
            let cleared = clear_stale(&path, host)?.is_some();
            out.push(format!(
                "{n}.cleared={}",
                if cleared { "yes" } else { "no" }
            ));
        }
    }
    Ok(out)
}

fn state_lines(n: &str, state: &LockState, now: SystemTime) -> Vec<String> {
    let mut out = vec![format!("{n}.state={}", state.label())];
    let since = match state {
        LockState::Free => return out,
        LockState::Held { since, .. } | LockState::Stale { since, .. } => *since,
    };
    out.push(format!(
        "{n}.age_s={}",
        now.duration_since(since).map(|d| d.as_secs()).unwrap_or(0)
    ));
    match state.owner() {
        None => out.push(format!("{n}.owner=none")),
        Some(o) => {
            out.push(format!("{n}.owner_pid={}", o.pid));
            out.push(format!("{n}.owner_boot={}", o.boot));
            out.push(format!("{n}.owner_worktree={}", o.worktree));
            if let Some(cmd) = &o.cmd {
                out.push(format!("{n}.owner_cmd={cmd}"));
            }
            if let Some(started) = o.started {
                out.push(format!("{n}.owner_started={started}"));
            }
        }
    }
    if let LockState::Stale { reason, .. } = state {
        out.push(format!("{n}.stale_reason={reason}"));
    }
    out
}
