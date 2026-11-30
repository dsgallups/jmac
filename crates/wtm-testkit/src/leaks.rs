//! The leak sweep and its assertion (ARCHITECTURE §7.5, §19 "after each case: `wineserver -k` +
//! sweep; any leak fails the case").
//!
//! Attribution follows CC-0R1-2/CC-0R1-3: a Wine client's `WINEPREFIX` cannot be read
//! (`KERN_PROCARGS2` loses the env with the rewritten argv), and `pgrep -f` misses clients whose
//! argv is a Windows command line. So a process belongs to a prefix when
//!
//! - its pid was recorded at spawn (and it is not a zombie), or
//! - its cwd lies inside the prefix (Wine's helpers run in `drive_c/windows[/system32]`; the fake
//!   server runs in `.fake-wine`), or
//! - its cwd is the prefix's server directory `/private/tmp/.wine-<uid>/server-<dev>-<ino>`
//!   (the real wineserver).
//!
//! The machine-wide reference count is the M0-R gate: every process that maps an `ntdll.so` or is
//! a `wineserver` (`lsof -d txt`), optionally restricted to given runtime roots (§18 counts only
//! wintomac's runtimes). Every probe is a deadline-bounded `lsof`/`ps` run.

use crate::proc::{self, Captured};
use nix::sys::signal::Signal;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const PROBE_DEADLINE: Duration = Duration::from_secs(30);
/// SIGTERM, then SIGKILL after this (§7.5 step 3).
const TERM_GRACE: Duration = Duration::from_secs(2);
/// How long a SIGKILLed process may take to disappear before it counts as a survivor.
const KILL_CONFIRM: Duration = Duration::from_secs(5);

/// A sweep problem.
#[derive(Debug, thiserror::Error)]
pub enum LeakError {
    #[error("{tool} failed: {why}")]
    Probe { tool: &'static str, why: String },
    /// Processes were left behind; every one was killed and is confirmed gone.
    #[error("{0}")]
    Leaked(LeakReport),
    /// Processes were left behind and some are still alive after SIGKILL and a re-scan
    /// (`survivors`). The caller must keep the Wine lock (§19: released only after the sweep
    /// passes).
    #[error("{leaked}; still alive after SIGKILL: {survivors}")]
    Survivors {
        leaked: LeakReport,
        survivors: LeakReport,
    },
}

impl LeakError {
    /// What the sweep found, for `Leaked` and `Survivors`.
    pub fn report(&self) -> Option<&LeakReport> {
        match self {
            LeakError::Leaked(r) | LeakError::Survivors { leaked: r, .. } => Some(r),
            LeakError::Probe { .. } => None,
        }
    }

    /// True unless every leaked process is confirmed gone (a probe failure counts as unknown).
    pub fn may_have_survivors(&self) -> bool {
        !matches!(self, LeakError::Leaked(_))
    }
}

/// Why a process counts as leaked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LeakReason {
    /// A pid recorded at spawn is still alive.
    RecordedPid,
    /// Its cwd lies inside a swept prefix.
    CwdInPrefix,
    /// Its cwd is a swept prefix's wineserver directory.
    ServerDir,
    /// It maps an `ntdll.so` or is a `wineserver` (under a given runtime root, if any).
    WineImage,
}

/// One leaked process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leak {
    pub pid: u32,
    pub reason: LeakReason,
    /// The path that matched (cwd or image) and the command name.
    pub detail: String,
}

/// What a sweep found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeakReport {
    pub leaks: Vec<Leak>,
}

impl LeakReport {
    pub fn is_clean(&self) -> bool {
        self.leaks.is_empty()
    }

    pub fn pids(&self) -> BTreeSet<u32> {
        self.leaks.iter().map(|l| l.pid).collect()
    }
}

impl std::fmt::Display for LeakReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.leaks.is_empty() {
            return f.write_str("no leaked process");
        }
        write!(f, "{} leaked process(es):", self.pids().len())?;
        for l in &self.leaks {
            write!(f, " [pid {} {:?} {}]", l.pid, l.reason, l.detail)?;
        }
        Ok(())
    }
}

/// What to sweep.
#[derive(Debug, Clone, Default)]
pub struct LeakSweep {
    prefixes: Vec<PathBuf>,
    runtime_roots: Vec<PathBuf>,
    pids: Vec<u32>,
    machine_wide: bool,
}

/// `p<pid>` / `n<path>` records of `lsof -F pn`.
pub fn parse_lsof_pn(out: &str) -> Vec<(u32, String)> {
    let mut v = Vec::new();
    let mut pid = None;
    for line in out.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.trim().parse().ok();
        } else if let (Some(n), Some(p)) = (line.strip_prefix('n'), pid) {
            v.push((p, n.to_owned()));
        }
    }
    v
}

/// `ps -axo pid=,stat=,comm=` → pid → (stat, comm).
pub fn parse_ps(out: &str) -> BTreeMap<u32, (String, String)> {
    out.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let stat = it.next()?.to_owned();
            let comm = it.collect::<Vec<_>>().join(" ");
            Some((pid, (stat, comm)))
        })
        .collect()
}

fn run(tool: &'static str, cmd: &mut Command) -> Result<Captured, LeakError> {
    let r = proc::run_captured(cmd, PROBE_DEADLINE).map_err(|e| LeakError::Probe {
        tool,
        why: e.to_string(),
    })?;
    if r.timed_out() {
        return Err(LeakError::Probe {
            tool,
            why: "timed out".into(),
        });
    }
    Ok(r)
}

/// The live processes (zombies excluded): pid → command name.
pub fn live_processes() -> Result<BTreeMap<u32, String>, LeakError> {
    let r = run(
        "ps",
        Command::new("/bin/ps").args(["-axo", "pid=,stat=,comm="]),
    )?;
    Ok(parse_ps(&r.stdout)
        .into_iter()
        .filter(|(_, (stat, _))| !stat.starts_with('Z'))
        .map(|(pid, (_, comm))| (pid, comm))
        .collect())
}

/// Whether `pid` is alive and not a zombie.
pub fn is_live(pid: u32) -> bool {
    match live_processes() {
        Ok(m) => m.contains_key(&pid),
        Err(_) => crate::locks::pid_alive(pid),
    }
}

/// Every process's cwd, from `lsof -a -d cwd`.
pub fn cwds() -> Result<Vec<(u32, String)>, LeakError> {
    let r = run(
        "lsof",
        Command::new("/usr/sbin/lsof").args(["-w", "-n", "-P", "-a", "-d", "cwd", "-Fpn"]),
    )?;
    Ok(parse_lsof_pn(&r.stdout))
}

/// Every process image and mapped library, from `lsof -d txt`.
pub fn images() -> Result<Vec<(u32, String)>, LeakError> {
    let r = run(
        "lsof",
        Command::new("/usr/sbin/lsof").args(["-w", "-n", "-P", "-d", "txt", "-Fpn"]),
    )?;
    Ok(parse_lsof_pn(&r.stdout))
}

/// Whether an image path is Wine's (`…/ntdll.so` or `…/wineserver`).
pub fn is_wine_image(path: &str) -> bool {
    path.ends_with("/ntdll.so") || path.ends_with("/wineserver")
}

/// The M0-R machine-wide gate: how many processes map an `ntdll.so` or are a `wineserver`.
pub fn wine_process_count() -> Result<usize, LeakError> {
    Ok(images()?
        .into_iter()
        .filter(|(_, n)| is_wine_image(n))
        .map(|(p, _)| p)
        .collect::<BTreeSet<_>>()
        .len())
}

/// How long a fresh holder of the Wine lock waits for the machine to go quiet (a previous holder's
/// tree still exiting) before it gives the lock back and fails (M0-R `run.sh`: 30 s).
pub const QUIET_WAIT: Duration = Duration::from_secs(30);

/// The Wine processes a Wine lock governs: those whose image (`ntdll.so`, `wineserver`) lies under
/// the directory that holds the lock (`$DEV` for `$DEV/wine.lock`: the spike runtimes, the dev
/// data root, `$DEV/it/<run>`). `None` for a lock at the filesystem root.
pub fn wine_lock_scope(lock: &crate::locks::LockPath) -> Option<PathBuf> {
    lock.dir().parent().map(Path::to_path_buf)
}

/// R27: a released or reclaimed Wine lock does not prove a quiet machine (a test killed by a
/// nextest timeout leaves its Wine tree, in its own process groups, behind a dead owner). A fresh
/// holder calls this right after taking the lock: it waits up to `within` for no Wine process
/// under `scope` ([`wine_lock_scope`]) and otherwise returns why (the processes, never killed: a
/// lock holder only ends what it started). The caller then gives the lock back and fails.
pub fn quiet_under(scope: &Path, within: Duration) -> Result<(), String> {
    match LeakSweep::new().runtime_root(scope).settle(within) {
        Ok(r) if r.is_clean() => Ok(()),
        Ok(r) => Err(format!(
            "Wine processes are still running under {} although the Wine lock was free \
             (an earlier holder's leftovers?): {r}; end them (`wineserver -k` with their \
             WINEPREFIX, then `jmac doctor --leaks`)",
            scope.display()
        )),
        Err(e) => Err(format!("cannot check for running Wine processes: {e}")),
    }
}

/// The wineserver directory of a prefix: `/private/tmp/.wine-<uid>/server-<dev>-<ino>`, from the
/// prefix directory's device and inode (as Wine computes it).
pub fn server_dir(pfx: &Path) -> Option<PathBuf> {
    let m = std::fs::metadata(pfx).ok()?;
    Some(PathBuf::from(format!(
        "/private/tmp/.wine-{}/server-{:x}-{:x}",
        m.uid(),
        m.dev(),
        m.ino()
    )))
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn under(path: &str, base: &Path) -> bool {
    Path::new(path).starts_with(base)
}

impl LeakSweep {
    pub fn new() -> LeakSweep {
        LeakSweep::default()
    }

    /// Sweeps processes attributed to this `WINEPREFIX` (by cwd or server dir).
    pub fn prefix(mut self, pfx: impl Into<PathBuf>) -> LeakSweep {
        self.prefixes.push(pfx.into());
        self
    }

    /// Restricts the machine-wide Wine count to images under this runtime root.
    pub fn runtime_root(mut self, root: impl Into<PathBuf>) -> LeakSweep {
        self.runtime_roots.push(root.into());
        self.machine_wide = true;
        self
    }

    /// A pid recorded at spawn.
    pub fn pid(mut self, pid: u32) -> LeakSweep {
        self.pids.push(pid);
        self
    }

    pub fn pids(mut self, pids: impl IntoIterator<Item = u32>) -> LeakSweep {
        self.pids.extend(pids);
        self
    }

    /// Also counts every Wine process on the machine (the M0-R gate).
    pub fn machine_wide(mut self, on: bool) -> LeakSweep {
        self.machine_wide = on;
        self
    }

    /// One scan.
    pub fn scan(&self) -> Result<LeakReport, LeakError> {
        let me = std::process::id();
        let live = live_processes()?;
        let mut leaks = Vec::new();
        for pid in &self.pids {
            if *pid != me
                && let Some(comm) = live.get(pid)
            {
                leaks.push(Leak {
                    pid: *pid,
                    reason: LeakReason::RecordedPid,
                    detail: comm.clone(),
                });
            }
        }
        if !self.prefixes.is_empty() {
            let bases: Vec<PathBuf> = self.prefixes.iter().map(|p| canonical(p)).collect();
            let servers: Vec<PathBuf> =
                self.prefixes.iter().filter_map(|p| server_dir(p)).collect();
            for (pid, cwd) in cwds()? {
                let Some(comm) = live.get(&pid) else {
                    continue;
                };
                if pid == me {
                    continue;
                }
                if servers.iter().any(|s| Path::new(&cwd) == s) {
                    leaks.push(Leak {
                        pid,
                        reason: LeakReason::ServerDir,
                        detail: format!("{cwd} ({comm})"),
                    });
                } else if bases.iter().any(|b| under(&cwd, b)) {
                    leaks.push(Leak {
                        pid,
                        reason: LeakReason::CwdInPrefix,
                        detail: format!("{cwd} ({comm})"),
                    });
                }
            }
        }
        if self.machine_wide {
            let roots: Vec<PathBuf> = self.runtime_roots.iter().map(|r| canonical(r)).collect();
            for (pid, img) in images()? {
                if pid == me || !is_wine_image(&img) || !live.contains_key(&pid) {
                    continue;
                }
                if !roots.is_empty() && !roots.iter().any(|r| under(&img, r)) {
                    continue;
                }
                leaks.push(Leak {
                    pid,
                    reason: LeakReason::WineImage,
                    detail: img,
                });
            }
        }
        leaks.sort_by_key(|l| (l.pid, l.reason));
        leaks.dedup_by_key(|l| l.pid);
        Ok(LeakReport { leaks })
    }

    /// Scans until clean or `within` passes (processes take a moment to exit after
    /// `wineserver -k`); returns the last report.
    pub fn settle(&self, within: Duration) -> Result<LeakReport, LeakError> {
        let start = Instant::now();
        loop {
            let r = self.scan()?;
            if r.is_clean() || start.elapsed() >= within {
                return Ok(r);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Ends leaked processes: SIGTERM, then SIGKILL after 2 s (§7.5 step 3), then waits up to
    /// 5 s for them to disappear. Returns the ones still alive (empty when all are confirmed
    /// gone; a failed `ps` probe counts every one as alive).
    pub fn kill(&self, report: &LeakReport) -> LeakReport {
        let pids = report.pids();
        if pids.is_empty() {
            return LeakReport::default();
        }
        for p in &pids {
            proc::signal(i32::try_from(*p).unwrap_or(0), Signal::SIGTERM);
        }
        let gone = |live: &BTreeMap<u32, String>| pids.iter().all(|p| !live.contains_key(p));
        let start = Instant::now();
        while start.elapsed() < TERM_GRACE {
            match live_processes() {
                Ok(live) if gone(&live) => return LeakReport::default(),
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        for p in &pids {
            proc::signal(i32::try_from(*p).unwrap_or(0), Signal::SIGKILL);
        }
        let start = Instant::now();
        loop {
            let live = live_processes().ok();
            if live.as_ref().is_some_and(gone) {
                return LeakReport::default();
            }
            if start.elapsed() >= KILL_CONFIRM {
                return LeakReport {
                    leaks: report
                        .leaks
                        .iter()
                        .filter(|l| live.as_ref().is_none_or(|m| m.contains_key(&l.pid)))
                        .cloned()
                        .collect(),
                };
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Kills what `report` found, then re-scans (a killed client may leave its server behind for
    /// a moment) and kills again, twice at most. Returns what is still there afterwards.
    pub fn kill_and_confirm(&self, report: &LeakReport) -> Result<LeakReport, LeakError> {
        let mut left = self.kill(report);
        for _ in 0..2 {
            let again = self.settle(Duration::from_secs(2))?;
            let mut all = left.leaks.clone();
            all.extend(again.leaks);
            all.sort_by_key(|l| (l.pid, l.reason));
            all.dedup_by_key(|l| l.pid);
            if all.is_empty() {
                return Ok(LeakReport::default());
            }
            left = self.kill(&LeakReport { leaks: all });
        }
        let last = self.scan()?;
        let mut all = left.leaks;
        all.extend(last.leaks);
        all.sort_by_key(|l| (l.pid, l.reason));
        all.dedup_by_key(|l| l.pid);
        Ok(LeakReport { leaks: all })
    }

    /// The assertion `cargo xtask it` runs after each case: settle for `within`; if anything is
    /// left, kill it, confirm it is gone, and fail with the report (`Leaked`), or with
    /// `Survivors` when something outlived SIGKILL.
    pub fn assert_clean(&self, within: Duration) -> Result<(), LeakError> {
        let r = self.settle(within)?;
        if r.is_clean() {
            return Ok(());
        }
        let survivors = self.kill_and_confirm(&r)?;
        if survivors.is_clean() {
            Err(LeakError::Leaked(r))
        } else {
            Err(LeakError::Survivors {
                leaked: r,
                survivors,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lsof_and_ps() {
        let lsof = "p10\nn/a/b\np11\nfcwd\nn/c d/e\n";
        assert_eq!(
            parse_lsof_pn(lsof),
            [(10, "/a/b".to_owned()), (11, "/c d/e".to_owned())]
        );
        let ps = "  1 Ss   /sbin/launchd\n 42 Z    (wine)\n";
        let m = parse_ps(ps);
        assert_eq!(m[&1].1, "/sbin/launchd");
        assert!(m[&42].0.starts_with('Z'));
        assert!(is_wine_image("/x/lib/wine/x86_64-unix/ntdll.so"));
        assert!(is_wine_image("/x/bin/wineserver"));
        assert!(!is_wine_image("/x/bin/wine"));
    }

    #[test]
    fn sweeps_by_cwd_and_recorded_pid() {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        std::fs::create_dir_all(pfx.join("drive_c/windows")).unwrap();
        let sweep = LeakSweep::new().prefix(&pfx);
        assert!(sweep.scan().unwrap().is_clean());
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .current_dir(pfx.join("drive_c/windows"))
            .spawn()
            .unwrap();
        let pid = child.id();
        let r = sweep.settle(Duration::from_millis(1)).unwrap();
        assert_eq!(r.pids(), BTreeSet::from([pid]), "{r}");
        assert_eq!(r.leaks[0].reason, LeakReason::CwdInPrefix);
        let by_pid = LeakSweep::new().pid(pid).scan().unwrap();
        assert_eq!(by_pid.leaks[0].reason, LeakReason::RecordedPid);
        let err = sweep.assert_clean(Duration::from_millis(100)).unwrap_err();
        // Killed and confirmed gone (a zombie awaiting our wait() is not alive).
        assert!(matches!(err, LeakError::Leaked(_)), "{err}");
        assert!(!err.may_have_survivors());
        assert_eq!(err.report().unwrap().pids(), BTreeSet::from([pid]));
        assert!(sweep.kill(&LeakReport::default()).is_clean());
        let _ = child.wait();
        assert!(sweep.settle(Duration::from_secs(5)).unwrap().is_clean());
        assert!(LeakSweep::new().pid(pid).scan().unwrap().is_clean());
        assert!(server_dir(&pfx).unwrap().starts_with("/private/tmp"));
    }

    #[test]
    fn machine_wide_count_runs() {
        // No assertion on the number: another worktree may be running Wine right now.
        wine_process_count().unwrap();
        let r = LeakSweep::new()
            .runtime_root("/nonexistent/runtime")
            .scan()
            .unwrap();
        assert!(r.is_clean());
    }
}
