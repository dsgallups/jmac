//! `cargo xtask with-lock gui|wine [--timeout SECS] [--max-wait SECS] -- <cmd…>`: holds a dev lock
//! for the lifetime of a command (ARCHITECTURE §19). Owner: Core (WP-0.1).
//!
//! - Waits at most `--max-wait` seconds (30 min by default) for the lock, polling every 5 s and
//!   reclaiming a lock left by an earlier boot or a dead pid; then fails and names the owner.
//! - **Wine lock, R27:** a released or reclaimed lock does not prove a quiet machine. After taking
//!   `wine` (not re-entrantly) it waits up to 30 s for no Wine process under the lock's directory
//!   (`$DEV`; a killed test can leave an orphaned Wine tree behind a dead owner); if one stays, it
//!   releases the lock again and fails (exit 1), naming the processes and `--allow-leftover-wine`.
//! - **`--allow-leftover-wine`** (finding 25): the explicit way to run the command that ends such
//!   leftovers (`wintomac steam client stop` after an app left Valve's client running) under the
//!   lock. It still waits for the lock as usual; once it holds it, it checks once (no wait), names
//!   the Wine processes already running on stderr and takes the lock anyway. Those processes are
//!   not ours: the sweep before release neither waits for nor kills them (a lock holder only ends
//!   what it started), and if any outlive the command they are named again on stderr, so the next
//!   holder's quiet check refuses as before. Ignored for `gui` and for a re-entrant hold.
//! - Exports `WINTOMAC_DEV_<KIND>_LOCK_HELD=<our pid>` so nested users of the same lock (a CLI
//!   with `WINTOMAC_DEV_WINE_LOCK`, a nested `with-lock`) do not wait for us.
//! - Runs the command in **its own process group** and stays alive until that group is empty, so
//!   the lock covers everything the command started there. SIGINT, SIGTERM and SIGHUP are
//!   forwarded to the whole group (a Ctrl-C from the terminal or a `kill -INT` of `with-lock`).
//! - `--timeout` bounds the command (30 min by default, hard rule 6): SIGTERM to the group, then
//!   SIGKILL 10 s later; exit 124. When the command itself exits, anything it left in its group is
//!   ended the same way (SIGTERM, SIGKILL after 3 s).
//! - **Before releasing `wine`:** Wine processes under `$DEV` (they started while we held the lock,
//!   possibly in their own process groups, like `DirectWineExec`'s) get up to 10 s to exit (a
//!   wineserver's linger), then are killed (SIGTERM, SIGKILL) and confirmed gone. The lock is
//!   released only once the group is empty and no Wine process is left under `$DEV`; otherwise it
//!   is kept (it turns stale when `with-lock` exits, and the next holder's quiet check refuses to
//!   run beside the survivors), and a zero exit status becomes 1. Processes found at the start
//!   under `--allow-leftover-wine` are left out of this sweep.
//! - Exit status: the command's (128 + N when killed by signal N); 124 on timeout; 126/127 when
//!   it cannot be started; 1 when the lock could not be taken, the machine was not quiet, or the
//!   lock had to be kept.

use anyhow::{Context, Result};
use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use wtm_testkit::leaks::{self, LeakError, LeakReport, LeakSweep};
use wtm_testkit::locks::{
    AcquireOptions, Host as _, LockError, LockKind, LockPath, POLL_INTERVAL, SystemHost, acquire,
};

/// Grace between SIGTERM and SIGKILL when `--timeout` fires.
const KILL_GRACE: Duration = Duration::from_secs(10);
/// Grace between SIGTERM and SIGKILL for what the command left in its group after it exited.
const LEFTOVER_GRACE: Duration = Duration::from_secs(3);
/// How long a SIGKILLed group may take to disappear.
const GROUP_GONE: Duration = Duration::from_secs(10);
/// How long Wine processes under `$DEV` may take to exit on their own after the command (a
/// wineserver lingers for `-p<linger>` seconds) before they are killed.
const WINE_SETTLE: Duration = Duration::from_secs(10);
/// The default `--timeout`: every child is bounded (hard rule 6); the same bound as a lock wait.
pub const DEFAULT_TIMEOUT_S: u64 = 30 * 60;
/// Exit status when `--timeout` fires (as `timeout(1)`).
const EXIT_TIMEOUT: u8 = 124;
/// The flag that takes the Wine lock beside an earlier holder's leftovers.
const ALLOW_LEFTOVER_FLAG: &str = "--allow-leftover-wine";

#[derive(clap::Args, Debug)]
pub struct Args {
    /// The lock: `gui` (any fullscreen run) or `wine` (any wineserver)
    #[arg(value_parser = parse_kind, value_name = "gui|wine")]
    pub lock: LockKind,
    /// Kill the command's process group after SECS (SIGTERM, SIGKILL 10 s later) and exit 124
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_TIMEOUT_S)]
    pub timeout: u64,
    /// Give up waiting for the lock after SECS
    #[arg(long, value_name = "SECS", default_value_t = 1800)]
    pub max_wait: u64,
    /// Wine lock only: take it although Wine processes left by an earlier holder still run under
    /// the lock's directory, to run the command that ends them (e.g. `wintomac steam client
    /// stop`); they are named on stderr and never waited for or killed by with-lock
    #[arg(long)]
    pub allow_leftover_wine: bool,
    /// The command to run while holding the lock
    #[arg(last = true, required = true, value_name = "CMD")]
    pub cmd: Vec<OsString>,
}

fn parse_kind(s: &str) -> Result<LockKind, String> {
    LockKind::parse(s).ok_or_else(|| format!("unknown lock {s:?}; expected `gui` or `wine`"))
}

pub fn run(args: Args) -> Result<ExitCode> {
    let host = SystemHost::new();
    let path = LockPath::for_kind(args.lock, &host)?;
    let cmdline = args
        .cmd
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    let opts = AcquireOptions {
        poll: POLL_INTERVAL,
        max_wait: Duration::from_secs(args.max_wait),
        worktree: std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        cmd: cmdline.clone(),
    };
    let guard = match acquire(&path, &opts, &host, &mut |ev| {
        let owner = ev
            .owner
            .map(|o| o.to_string())
            .unwrap_or_else(|| "an unknown holder (no owner file)".into());
        eprintln!(
            "xtask with-lock: waiting for the {} lock {} held by {owner} (waited {} s, giving up after {} s)",
            ev.lock.name(),
            ev.lock.dir().display(),
            ev.waited.as_secs(),
            args.max_wait,
        );
    }) {
        Ok(g) => g,
        Err(e @ LockError::TimedOut { .. }) => {
            eprintln!("xtask with-lock: {e}");
            return Ok(ExitCode::FAILURE);
        }
        Err(e) => return Err(e).context("taking the lock"),
    };
    // The Wine processes this lock governs: those under the directory that holds it ($DEV). A
    // re-entrant guard leaves that to its outer holder.
    let wine_scope: Option<PathBuf> = if args.lock == LockKind::Wine && !guard.is_reentrant() {
        leaks::wine_lock_scope(guard.path())
    } else {
        None
    };
    if args.allow_leftover_wine && wine_scope.is_none() {
        eprintln!(
            "xtask with-lock: {ALLOW_LEFTOVER_FLAG} ignored (only a fresh hold of the wine lock checks for leftovers)"
        );
    }
    // Wine processes that were already running when we took the lock (`--allow-leftover-wine`):
    // not ours, so never waited for or killed below.
    let mut leftovers = BTreeSet::new();
    if let Some(scope) = &wine_scope {
        let refusal = if args.allow_leftover_wine {
            match LeakSweep::new().runtime_root(scope).scan() {
                Ok(r) if r.is_clean() => None,
                Ok(r) => {
                    eprintln!(
                        "xtask with-lock: {ALLOW_LEFTOVER_FLAG}: taking the Wine lock although Wine \
                         processes are running under {}: {r}; they are not waited for or killed",
                        scope.display()
                    );
                    leftovers = r.pids();
                    None
                }
                Err(e) => Some(format!("cannot check for running Wine processes: {e}")),
            }
        } else {
            leaks::quiet_under(scope, leaks::QUIET_WAIT)
                .err()
                .map(|why| format!("{why}; to run the command that ends them under the lock anyway, pass {ALLOW_LEFTOVER_FLAG}"))
        };
        if let Some(why) = refusal {
            eprintln!("xtask with-lock: {why}; released the lock again");
            if let Err(e) = guard.release() {
                eprintln!("xtask with-lock: {e}");
            }
            return Ok(ExitCode::FAILURE);
        }
    }

    // From here on we hold the lock: never die before releasing it.
    let signal = Arc::new(AtomicUsize::new(0));
    for sig in [
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGHUP,
    ] {
        signal_hook::flag::register_usize(sig, Arc::clone(&signal), sig as usize)
            .context("installing signal handlers")?;
    }

    let mut command = Command::new(&args.cmd[0]);
    command
        .args(&args.cmd[1..])
        .env(args.lock.held_env(), host.pid().to_string())
        .process_group(0);
    let (mut code, group_empty) = match command.spawn() {
        Err(e) => {
            eprintln!("xtask with-lock: cannot run {cmdline:?}: {e}");
            let code = if e.kind() == std::io::ErrorKind::NotFound {
                127
            } else {
                126
            };
            (code, true)
        }
        Ok(mut child) => {
            let pgid = i32::try_from(child.id()).map(Pid::from_raw).ok();
            let code = supervise(&mut child, pgid, Duration::from_secs(args.timeout), &signal)?;
            let empty = pgid.is_none_or(end_group);
            if !empty {
                eprintln!(
                    "xtask with-lock: the command's process group {} survived SIGKILL",
                    child.id()
                );
            }
            (code, empty)
        }
    };

    let wine_clean = wine_scope
        .as_deref()
        .is_none_or(|scope| end_wine(scope, &leftovers));
    if group_empty && wine_clean {
        if let Err(e) = guard.release() {
            eprintln!("xtask with-lock: {e}");
        }
    } else {
        let dir = guard.keep();
        eprintln!(
            "xtask with-lock: kept the lock {} (processes outlived the command and SIGKILL); \
             it turns stale when this process exits, and the next holder waits for them",
            dir.display()
        );
        if code == 0 {
            code = 1;
        }
    }
    Ok(ExitCode::from(code))
}

/// Whether the process group `pgid` still has members.
fn group_alive(pgid: Pid) -> bool {
    !matches!(killpg(pgid, None), Err(Errno::ESRCH))
}

/// Waits up to `within` for the group to empty.
fn group_gone_within(pgid: Pid, within: Duration) -> bool {
    let start = Instant::now();
    loop {
        if !group_alive(pgid) {
            return true;
        }
        if start.elapsed() >= within {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Ends whatever the command left in its process group (SIGTERM, SIGKILL after a grace); returns
/// whether the group is empty afterwards.
fn end_group(pgid: Pid) -> bool {
    if !group_alive(pgid) {
        return true;
    }
    eprintln!(
        "xtask with-lock: the command left processes in its group {pgid}; ending them (SIGTERM, then SIGKILL)"
    );
    let _ = killpg(pgid, Signal::SIGTERM);
    if group_gone_within(pgid, LEFTOVER_GRACE) {
        return true;
    }
    let _ = killpg(pgid, Signal::SIGKILL);
    group_gone_within(pgid, GROUP_GONE)
}

/// Before the Wine lock goes: Wine processes under `scope` get [`WINE_SETTLE`] to exit, then are
/// killed and confirmed gone. `spared` (the leftovers `--allow-leftover-wine` found at the start)
/// are not ours: they are neither waited for nor killed, only named if still alive. Returns
/// whether none of ours is left.
fn end_wine(scope: &Path, spared: &BTreeSet<u32>) -> bool {
    let sweep = LeakSweep::new().runtime_root(scope);
    let ours = match settle_ours(&sweep, spared, WINE_SETTLE) {
        Ok(r) if r.is_clean() => true,
        Ok(report) => {
            eprintln!(
                "xtask with-lock: Wine processes left under {}: {report}; killing them",
                scope.display()
            );
            match kill_and_confirm_ours(&sweep, spared, &report) {
                Ok(left) if left.is_clean() => true,
                Ok(left) => {
                    eprintln!("xtask with-lock: still alive after SIGKILL: {left}");
                    false
                }
                Err(e) => {
                    eprintln!("xtask with-lock: Wine leak probe failed: {e}");
                    false
                }
            }
        }
        Err(e) => {
            eprintln!("xtask with-lock: Wine leak probe failed: {e}");
            false
        }
    };
    if !spared.is_empty()
        && let Ok(r) = sweep.scan()
    {
        let theirs = only(r, |pid| spared.contains(&pid));
        if !theirs.is_clean() {
            eprintln!(
                "xtask with-lock: Wine processes that were running before the command are still \
                 running under {} (left alone, not ours): {theirs}",
                scope.display()
            );
        }
    }
    ours
}

/// The leaks of `r` whose pid passes `keep`.
fn only(r: LeakReport, keep: impl Fn(u32) -> bool) -> LeakReport {
    LeakReport {
        leaks: r.leaks.into_iter().filter(|l| keep(l.pid)).collect(),
    }
}

/// [`LeakSweep::settle`] over the processes not in `spared`.
fn settle_ours(
    sweep: &LeakSweep,
    spared: &BTreeSet<u32>,
    within: Duration,
) -> Result<LeakReport, LeakError> {
    let start = Instant::now();
    loop {
        let r = only(sweep.scan()?, |pid| !spared.contains(&pid));
        if r.is_clean() || start.elapsed() >= within {
            return Ok(r);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// [`LeakSweep::kill_and_confirm`] that never touches `spared`: kills what `report` found, then
/// re-scans (a killed client may leave its server behind for a moment) and kills again, twice at
/// most. Returns what of ours is still there afterwards.
fn kill_and_confirm_ours(
    sweep: &LeakSweep,
    spared: &BTreeSet<u32>,
    report: &LeakReport,
) -> Result<LeakReport, LeakError> {
    let merge = |a: LeakReport, b: LeakReport| {
        let mut leaks = a.leaks;
        leaks.extend(b.leaks);
        leaks.sort_by_key(|l| (l.pid, l.reason));
        leaks.dedup_by_key(|l| l.pid);
        LeakReport { leaks }
    };
    let mut left = sweep.kill(report);
    for _ in 0..2 {
        let all = merge(left, settle_ours(sweep, spared, Duration::from_secs(2))?);
        if all.is_clean() {
            return Ok(all);
        }
        left = sweep.kill(&all);
    }
    let last = only(sweep.scan()?, |pid| !spared.contains(&pid));
    Ok(merge(left, last))
}

/// Waits for the child, forwarding SIGINT/SIGTERM/SIGHUP to its process group and enforcing the
/// timeout on the whole group.
fn supervise(
    child: &mut std::process::Child,
    pgid: Option<Pid>,
    timeout: Duration,
    signal: &AtomicUsize,
) -> Result<u8> {
    let send = |s: Signal| {
        if let Some(g) = pgid {
            let _ = killpg(g, s);
        }
    };
    let start = Instant::now();
    let mut kill_at: Option<Instant> = None;
    let mut timed_out = false;
    loop {
        if let Some(status) = child.try_wait().context("waiting for the command")? {
            if timed_out {
                eprintln!(
                    "xtask with-lock: the command was killed after its {} s timeout",
                    timeout.as_secs()
                );
                return Ok(EXIT_TIMEOUT);
            }
            return Ok(match (status.code(), status.signal()) {
                (Some(c), _) => u8::try_from(c).unwrap_or(1),
                (None, Some(sig)) => u8::try_from(128 + sig).unwrap_or(255),
                _ => 1,
            });
        }
        match signal.swap(0, Ordering::SeqCst) {
            0 => {}
            s if s == signal_hook::consts::SIGINT as usize => send(Signal::SIGINT),
            s if s == signal_hook::consts::SIGTERM as usize => send(Signal::SIGTERM),
            s if s == signal_hook::consts::SIGHUP as usize => send(Signal::SIGHUP),
            _ => {}
        }
        if !timed_out && start.elapsed() >= timeout {
            timed_out = true;
            send(Signal::SIGTERM);
            kill_at = Some(Instant::now() + KILL_GRACE);
        }
        if let Some(at) = kill_at
            && Instant::now() >= at
        {
            send(Signal::SIGKILL);
            let _ = child.kill();
            kill_at = None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
