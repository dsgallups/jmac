//! The dev lock protocol for `$DEV/gui.lock` and `$DEV/wine.lock` (ARCHITECTURE §19, MILESTONES
//! "Safety rules").
//!
//! Written by WP-0.1 as `wtm_testkit::locks`; moved here at M1 kickoff (contract-changes "WP-0.1"
//! item 3) so the product's `WINTOMAC_DEV_WINE_LOCK` holder shares it. `wtm_testkit::locks`
//! re-exports this module, and the `lock_` tests below are the conformance suite.
//!
//! - **Shape.** A lock is a directory made with `mkdir`, plus an owner file `<lock>.owner` beside
//!   it. The owner file's first line is `<pid> <kern.boottime sec> <worktree>`, the layout the
//!   transitional `wtm_lock` shell function writes, so `read -r opid oboot _ < <lock>.owner` works
//!   on our files and we read theirs. Further lines are `key=value` (`cmd=`, `started=`).
//!   Plain `mkdir "$DEV/gui.lock"` / `rmdir "$DEV/gui.lock"` users interoperate: a lock directory
//!   without an owner file is respected as held.
//! - **Waiting.** Waiters poll every 5 s for at most 30 min, then fail and name the owner.
//! - **Staleness.** A lock whose directory predates the current boot (`kern.boottime`), or whose
//!   owner pid is dead, is stale and is reclaimed. Reclaiming happens under a short-lived
//!   `<lock>.reclaim` mutex so two waiters never both delete a fresh lock. The owner file's boot
//!   field is informational: an owner file older than its directory is ignored (a leftover), and a
//!   directory from an earlier boot is caught by its mtime, so the boot field is never trusted to
//!   declare a live lock stale. This also keeps us safe with the transitional `wtm_lock`, whose
//!   `sed` records the `usec` field of `kern.boottime` instead of `sec`.
//! - **Re-entrancy across processes.** `cargo xtask with-lock` (and `wtm_it::WineCase::lock_env`)
//!   exports `WINTOMAC_DEV_<KIND>_LOCK_HELD=<pid>` to its child. A nested acquisition of the same
//!   lock whose owner file names that live pid returns a re-entrant guard instead of waiting
//!   30 min for itself.
//! - **Re-entrancy inside one process.** Setting an environment variable in-process is `unsafe`
//!   (edition 2024), so a holder cannot hand `…_HELD` to code in its own process. Instead a
//!   holder taken with [`acquire_shareable`] (a `wtm_it::WineCase`) is recorded in a
//!   process-wide table, and [`acquire_or_join`] (what `DirectWineExec` uses) re-enters it while
//!   the owner file still names that holder. Plain [`acquire`] never re-enters an in-process
//!   holder: two threads of one test binary that each take the lock still run one after the
//!   other, and two `acquire_or_join` callers with no shareable holder do too. A joined guard's
//!   [`LockGuard::keep`] (processes survived its sweep) marks the holder, which then keeps the
//!   lock instead of releasing it ([`LockGuard::keep_requested`], [`LockError::Kept`]).
//! - **Paths** come from `$HOME` (never a quoted `~`, which does not expand).
//!
//! Every clock, sleep, pid probe and environment lookup goes through [`Host`], so the tests run
//! the 30-minute bound on a paused (virtual) clock.

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often a waiter re-checks a held lock.
pub const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// How long a waiter waits before it fails and prints the owner.
pub const MAX_WAIT: Duration = Duration::from_secs(30 * 60);
/// A `<lock>.reclaim` mutex older than this is itself stale (reclaiming takes microseconds).
pub const RECLAIM_MUTEX_STALE_AFTER: Duration = Duration::from_secs(60);
/// An owner file older than its lock directory by more than this is a leftover from an earlier
/// holder (for example a plain `rmdir` that left the owner file behind) and is ignored.
const OWNER_MTIME_SLACK: Duration = Duration::from_secs(2);
/// How long `sysctl -n kern.boottime` may take before it is killed.
const SYSCTL_DEADLINE: Duration = Duration::from_secs(10);
/// How often waiters are told who holds the lock.
const WAIT_REPORT_EVERY: Duration = Duration::from_secs(60);

/// Errors of the lock protocol.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("bad lock path {path:?}: {why}")]
    BadPath { path: PathBuf, why: &'static str },
    #[error("HOME is not set, so the dev data dir cannot be found (set WINTOMAC_DEV or HOME)")]
    NoHome,
    #[error("{op} {path:?}: {source}")]
    Io {
        op: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot read kern.boottime: {0}")]
    BootTime(String),
    #[error("{0:?} exists but is not a directory; remove it by hand")]
    NotADirectory(PathBuf),
    #[error("lock {name} held for {} min by: {owner}", waited.as_secs() / 60)]
    TimedOut {
        name: String,
        lock: PathBuf,
        owner: String,
        waited: Duration,
    },
    #[error("lock {0:?} is no longer ours (its owner file changed or vanished); left it in place")]
    NotOwner(PathBuf),
    /// A process sharing this holder's lock (an `acquire_or_join` guard, e.g. a `DirectWineExec`
    /// inside a `wtm_it::WineCase`) found processes that outlived SIGKILL and asked for the lock to
    /// stay held; it was kept (stale once this process exits).
    #[error("lock {0:?} kept: a process sharing it left processes that outlived SIGKILL")]
    Kept(PathBuf),
}

impl LockError {
    fn io(op: &'static str, path: &Path, source: io::Error) -> Self {
        LockError::Io {
            op,
            path: path.to_path_buf(),
            source,
        }
    }
}

/// The two dev locks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LockKind {
    /// `$DEV/gui.lock`: held by any fullscreen run.
    Gui,
    /// `$DEV/wine.lock`: held for the life of any wineserver a dev or test command starts.
    Wine,
}

impl LockKind {
    pub const ALL: [LockKind; 2] = [LockKind::Gui, LockKind::Wine];

    /// `gui` or `wine`.
    pub fn name(self) -> &'static str {
        match self {
            LockKind::Gui => "gui",
            LockKind::Wine => "wine",
        }
    }

    pub fn parse(s: &str) -> Option<LockKind> {
        match s {
            "gui" => Some(LockKind::Gui),
            "wine" => Some(LockKind::Wine),
            _ => None,
        }
    }

    /// The variable that overrides this lock's path (`WINTOMAC_DEV_WINE_LOCK` is also what the
    /// CLI reads to hold the wine lock while its wineservers live).
    pub fn path_env(self) -> &'static str {
        match self {
            LockKind::Gui => "WINTOMAC_DEV_GUI_LOCK",
            LockKind::Wine => "WINTOMAC_DEV_WINE_LOCK",
        }
    }

    /// The variable a holder exports to its children: `<pid of the holder>`.
    pub fn held_env(self) -> &'static str {
        match self {
            LockKind::Gui => "WINTOMAC_DEV_GUI_LOCK_HELD",
            LockKind::Wine => "WINTOMAC_DEV_WINE_LOCK_HELD",
        }
    }
}

impl fmt::Display for LockKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Everything the protocol needs from the machine. [`SystemHost`] is the real one.
pub trait Host {
    /// `kern.boottime` in whole seconds since the epoch.
    fn boot_time(&self) -> Result<u64, LockError>;
    /// Whether `pid` names a live process (ours or another user's).
    fn pid_alive(&self, pid: u32) -> bool;
    /// Wall clock, used for ages and `started=`.
    fn now(&self) -> SystemTime;
    /// Waits between polls. Tests replace it with a virtual clock.
    fn sleep(&self, d: Duration);
    /// The pid written into owner files.
    fn pid(&self) -> u32;
    /// Environment lookup (re-entrancy and path resolution).
    fn env(&self, key: &str) -> Option<OsString>;
}

/// The real machine: `sysctl kern.boottime`, `kill(pid, 0)`, the system clock, `std::env`.
#[derive(Debug, Default)]
pub struct SystemHost {
    boot: OnceLock<u64>,
}

impl SystemHost {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Host for SystemHost {
    fn boot_time(&self) -> Result<u64, LockError> {
        if let Some(b) = self.boot.get() {
            return Ok(*b);
        }
        let b = read_kern_boottime()?;
        Ok(*self.boot.get_or_init(|| b))
    }

    fn pid_alive(&self, pid: u32) -> bool {
        pid_alive(pid)
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }

    fn pid(&self) -> u32 {
        std::process::id()
    }

    fn env(&self, key: &str) -> Option<OsString> {
        std::env::var_os(key)
    }
}

/// `kill(pid, 0)`: alive unless the kernel says there is no such process. `EPERM` (another
/// user's process) counts as alive. Pid 0 and pids beyond `i32::MAX` are never valid owners.
pub fn pid_alive(pid: u32) -> bool {
    use nix::errno::Errno;
    use nix::sys::signal::kill;
    use nix::unistd::Pid;
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    if raw <= 0 {
        return false;
    }
    !matches!(kill(Pid::from_raw(raw), None), Err(Errno::ESRCH))
}

/// Runs `/usr/sbin/sysctl -n kern.boottime` (bounded by a deadline) and parses `sec = N`.
fn read_kern_boottime() -> Result<u64, LockError> {
    let mut child = Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.boottime"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| LockError::BootTime(format!("spawn sysctl: {e}")))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > SYSCTL_DEADLINE => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(LockError::BootTime("sysctl timed out".into()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(LockError::BootTime(format!("wait sysctl: {e}"))),
        }
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        stdout
            .read_to_string(&mut out)
            .map_err(|e| LockError::BootTime(format!("read sysctl output: {e}")))?;
    }
    parse_boottime(&out).ok_or_else(|| LockError::BootTime(format!("unexpected output {out:?}")))
}

/// Parses `{ sec = 1793578287, usec = 78857 } Sun Nov  1 19:11:27 2026`.
pub fn parse_boottime(s: &str) -> Option<u64> {
    let rest = &s[s.find("sec = ")? + "sec = ".len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// The dev data dir: `$WINTOMAC_DEV`, else `$HOME/Library/Application Support/wintomac-dev`.
pub fn dev_dir(host: &dyn Host) -> Result<PathBuf, LockError> {
    if let Some(dev) = host.env("WINTOMAC_DEV").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(dev);
        validate_path(&p)?;
        return Ok(p);
    }
    let home = host
        .env("HOME")
        .filter(|v| !v.is_empty())
        .ok_or(LockError::NoHome)?;
    let p = PathBuf::from(home).join("Library/Application Support/wintomac-dev");
    validate_path(&p)?;
    Ok(p)
}

fn validate_path(p: &Path) -> Result<(), LockError> {
    let starts_with_tilde = p
        .components()
        .next()
        .is_some_and(|c| c.as_os_str().to_string_lossy().starts_with('~'));
    if starts_with_tilde {
        return Err(LockError::BadPath {
            path: p.to_path_buf(),
            why: "starts with a literal `~` (a quoted tilde does not expand); use $HOME",
        });
    }
    if !p.is_absolute() {
        return Err(LockError::BadPath {
            path: p.to_path_buf(),
            why: "must be absolute",
        });
    }
    if p.parent().is_none() {
        return Err(LockError::BadPath {
            path: p.to_path_buf(),
            why: "must not be the filesystem root",
        });
    }
    Ok(())
}

/// Where a lock lives: the `mkdir` directory, its `<dir>.owner` file and its `<dir>.reclaim`
/// mutex. `kind` decides the re-entrancy variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockPath {
    name: String,
    dir: PathBuf,
    kind: Option<LockKind>,
}

impl LockPath {
    /// A lock at an explicit directory (absolute; never under a literal `~`).
    pub fn new(name: impl Into<String>, dir: impl Into<PathBuf>) -> Result<Self, LockError> {
        let dir = dir.into();
        validate_path(&dir)?;
        Ok(LockPath {
            name: name.into(),
            dir,
            kind: None,
        })
    }

    /// The standard path of `kind`: its override variable, else `<dev dir>/<kind>.lock`.
    pub fn for_kind(kind: LockKind, host: &dyn Host) -> Result<Self, LockError> {
        let dir = match host.env(kind.path_env()).filter(|v| !v.is_empty()) {
            Some(p) => PathBuf::from(p),
            None => dev_dir(host)?.join(format!("{}.lock", kind.name())),
        };
        let mut lp = LockPath::new(kind.name(), dir)?;
        lp.kind = Some(kind);
        Ok(lp)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> Option<LockKind> {
        self.kind
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `<dir>.owner`, beside the directory (the shell functions' layout).
    pub fn owner_file(&self) -> PathBuf {
        sibling(&self.dir, ".owner")
    }

    fn reclaim_dir(&self) -> PathBuf {
        sibling(&self.dir, ".reclaim")
    }
}

fn sibling(dir: &Path, suffix: &str) -> PathBuf {
    let mut s = dir.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

/// The contents of an owner file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub pid: u32,
    /// `kern.boottime` seconds of the boot the owner ran in (informational; see the module docs).
    pub boot: u64,
    pub worktree: String,
    pub cmd: Option<String>,
    /// Unix seconds when the lock was taken.
    pub started: Option<u64>,
}

impl Owner {
    /// Parses the shell layout (`<pid> <boot> <worktree…>` on line 1) plus optional
    /// `cmd=` / `started=` lines.
    pub fn parse(text: &str) -> Option<Owner> {
        let mut lines = text.lines();
        let first = lines.next()?.trim_start();
        let (pid, rest) = split_word(first)?;
        let (boot, worktree) = split_word(rest.trim_start()).unwrap_or((rest.trim(), ""));
        let mut owner = Owner {
            pid: pid.parse().ok()?,
            boot: boot.parse().ok()?,
            worktree: worktree.trim().to_string(),
            cmd: None,
            started: None,
        };
        for line in lines {
            if let Some(v) = line.strip_prefix("cmd=") {
                owner.cmd = Some(v.to_string());
            } else if let Some(v) = line.strip_prefix("started=") {
                owner.started = v.trim().parse().ok();
            }
        }
        Some(owner)
    }

    /// Renders the owner file. The first line stays shell-readable.
    pub fn render(&self) -> String {
        let mut s = format!("{} {} {}\n", self.pid, self.boot, one_line(&self.worktree));
        if let Some(cmd) = &self.cmd {
            s.push_str(&format!("cmd={}\n", one_line(cmd)));
        }
        if let Some(started) = self.started {
            s.push_str(&format!("started={started}\n"));
        }
        s
    }
}

impl fmt::Display for Owner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "pid {} (boot {}", self.pid, self.boot)?;
        if !self.worktree.is_empty() {
            write!(f, ", worktree {}", self.worktree)?;
        }
        if let Some(cmd) = &self.cmd {
            write!(f, ", cmd `{cmd}`")?;
        }
        write!(f, ")")
    }
}

fn split_word(s: &str) -> Option<(&str, &str)> {
    if s.is_empty() {
        return None;
    }
    match s.find(char::is_whitespace) {
        Some(i) => Some((&s[..i], &s[i..])),
        None => Some((s, "")),
    }
}

fn one_line(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

/// Why a lock is stale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaleReason {
    /// The lock directory is older than the current boot (crash or forced reboot).
    PredatesBoot,
    /// The owner pid is dead.
    OwnerDead,
}

impl StaleReason {
    pub fn as_str(self) -> &'static str {
        match self {
            StaleReason::PredatesBoot => "predates-boot",
            StaleReason::OwnerDead => "owner-dead",
        }
    }
}

impl fmt::Display for StaleReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What [`inspect`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockState {
    Free,
    /// Held. `owner` is `None` for a plain `mkdir` holder (or one that has not written its
    /// owner file yet); such a lock is only reclaimed once it predates the boot.
    Held {
        owner: Option<Owner>,
        since: SystemTime,
    },
    Stale {
        owner: Option<Owner>,
        since: SystemTime,
        reason: StaleReason,
    },
}

impl LockState {
    pub fn label(&self) -> &'static str {
        match self {
            LockState::Free => "free",
            LockState::Held { .. } => "held",
            LockState::Stale { .. } => "stale",
        }
    }

    pub fn owner(&self) -> Option<&Owner> {
        match self {
            LockState::Free => None,
            LockState::Held { owner, .. } | LockState::Stale { owner, .. } => owner.as_ref(),
        }
    }
}

fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Reads the state of a lock without changing anything.
pub fn inspect(path: &LockPath, host: &dyn Host) -> Result<LockState, LockError> {
    let meta = match fs::symlink_metadata(path.dir()) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(LockState::Free),
        Err(e) => return Err(LockError::io("stat", path.dir(), e)),
    };
    if !meta.is_dir() {
        return Err(LockError::NotADirectory(path.dir().to_path_buf()));
    }
    let since = meta
        .modified()
        .map_err(|e| LockError::io("mtime", path.dir(), e))?;
    let boot = host.boot_time()?;
    let owner = read_owner(path, since);
    if unix_secs(since) < boot {
        return Ok(LockState::Stale {
            owner,
            since,
            reason: StaleReason::PredatesBoot,
        });
    }
    if let Some(o) = &owner
        && !host.pid_alive(o.pid)
    {
        return Ok(LockState::Stale {
            owner,
            since,
            reason: StaleReason::OwnerDead,
        });
    }
    Ok(LockState::Held { owner, since })
}

/// The owner file, if it exists, parses, and belongs to this incarnation of the directory.
fn read_owner(path: &LockPath, dir_mtime: SystemTime) -> Option<Owner> {
    let file = path.owner_file();
    let meta = fs::metadata(&file).ok()?;
    let mtime = meta.modified().ok()?;
    if mtime + OWNER_MTIME_SLACK < dir_mtime {
        return None; // left behind by an earlier holder
    }
    Owner::parse(&fs::read_to_string(&file).ok()?)
}

/// Options for [`acquire`].
#[derive(Clone, Debug)]
pub struct AcquireOptions {
    pub poll: Duration,
    pub max_wait: Duration,
    /// Recorded in the owner file (the shell functions record `$PWD`).
    pub worktree: String,
    /// Recorded in the owner file as `cmd=`.
    pub cmd: String,
}

impl Default for AcquireOptions {
    fn default() -> Self {
        AcquireOptions {
            poll: POLL_INTERVAL,
            max_wait: MAX_WAIT,
            worktree: std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            cmd: std::env::args().collect::<Vec<_>>().join(" "),
        }
    }
}

/// Reported to the waiter: on the first wait and then every minute.
#[derive(Clone, Debug)]
pub struct WaitEvent<'a> {
    pub lock: &'a LockPath,
    pub owner: Option<&'a Owner>,
    pub waited: Duration,
}

/// A held lock. Dropping it releases the lock (best effort); [`LockGuard::release`] reports
/// errors.
#[derive(Debug)]
pub struct LockGuard {
    path: LockPath,
    owner: Owner,
    reentrant: bool,
    released: bool,
    /// Recorded in the in-process table (taken with [`acquire_shareable`]).
    shared: bool,
    /// A re-entrant guard on an in-process shareable holder ([`acquire_or_join`]).
    joined: bool,
}

impl LockGuard {
    pub fn path(&self) -> &LockPath {
        &self.path
    }

    pub fn owner(&self) -> &Owner {
        &self.owner
    }

    /// True when an ancestor holds the lock and this guard releases nothing.
    pub fn is_reentrant(&self) -> bool {
        self.reentrant
    }

    /// True when [`acquire_or_join`] callers in this process re-enter this guard.
    pub fn is_shareable(&self) -> bool {
        self.shared
    }

    /// True for a re-entrant guard on a shareable holder in this process ([`acquire_or_join`]).
    pub fn is_joined(&self) -> bool {
        self.joined
    }

    /// For a shareable holder: whether a joined guard asked it to keep the lock (processes that
    /// shared it survived SIGKILL). Such a holder's [`LockGuard::release`] keeps the lock.
    pub fn keep_requested(&self) -> bool {
        self.shared && keep_requested_for(&self.path, &self.owner)
    }

    /// Releases the lock: removes the owner file, then the directory. Refuses (and leaves both)
    /// when the owner file no longer names this guard, so a reclaimed lock is never deleted. A
    /// shareable holder whose joiners asked to keep the lock keeps it ([`LockError::Kept`]).
    pub fn release(mut self) -> Result<(), LockError> {
        self.released = true;
        let keep = self.keep_requested();
        self.unshare();
        if self.reentrant {
            return Ok(());
        }
        if keep {
            return Err(LockError::Kept(self.path.dir().to_path_buf()));
        }
        release_owned(&self.path, &self.owner)
    }

    /// Gives the guard up **without** releasing the lock: the directory and owner file stay, so
    /// nobody else takes the lock while this process lives; once it exits, the lock is stale
    /// (dead owner), the next waiter reclaims it and then waits for the machine to be quiet
    /// (`leaks::quiet_under`). Used when processes survived a leak sweep's SIGKILL (§19: the lock
    /// is released only after the sweep passes). On a joined guard it marks the holder, which then
    /// keeps the lock too. Returns the lock dir.
    pub fn keep(mut self) -> PathBuf {
        self.released = true;
        if self.joined {
            request_keep(&self.path, &self.owner);
        }
        self.unshare();
        self.path.dir().to_path_buf()
    }

    fn unshare(&mut self) {
        if self.shared {
            self.shared = false;
            unregister_shared(&self.path, &self.owner);
        }
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let keep = self.keep_requested();
        self.unshare();
        if !self.released && !self.reentrant && !keep {
            self.released = true;
            let _ = release_owned(&self.path, &self.owner);
        }
    }
}

/// One entry of the in-process table of shareable holders.
#[derive(Debug, Clone)]
struct SharedHolder {
    key: PathBuf,
    owner: Owner,
    /// A joined guard asked for the lock to be kept.
    keep: bool,
}

fn shared_table() -> std::sync::MutexGuard<'static, Vec<SharedHolder>> {
    static TABLE: Mutex<Vec<SharedHolder>> = Mutex::new(Vec::new());
    TABLE.lock().unwrap_or_else(|p| p.into_inner())
}

/// The table key of a lock directory: its parent canonicalised (so `/tmp/x` and
/// `/private/tmp/x` match), plus its own name.
fn shared_key(dir: &Path) -> PathBuf {
    match (dir.parent(), dir.file_name()) {
        (Some(parent), Some(name)) => fs::canonicalize(parent)
            .map(|p| p.join(name))
            .unwrap_or_else(|_| dir.to_path_buf()),
        _ => dir.to_path_buf(),
    }
}

fn same_holder(a: &Owner, b: &Owner) -> bool {
    a.pid == b.pid && a.boot == b.boot && a.started == b.started
}

fn register_shared(path: &LockPath, owner: &Owner) {
    shared_table().push(SharedHolder {
        key: shared_key(path.dir()),
        owner: owner.clone(),
        keep: false,
    });
}

fn request_keep(path: &LockPath, owner: &Owner) {
    let key = shared_key(path.dir());
    for h in shared_table()
        .iter_mut()
        .filter(|h| h.key == key && same_holder(&h.owner, owner))
    {
        h.keep = true;
    }
}

fn keep_requested_for(path: &LockPath, owner: &Owner) -> bool {
    let key = shared_key(path.dir());
    shared_table()
        .iter()
        .any(|h| h.key == key && same_holder(&h.owner, owner) && h.keep)
}

fn unregister_shared(path: &LockPath, owner: &Owner) {
    let key = shared_key(path.dir());
    let mut t = shared_table();
    if let Some(i) = t
        .iter()
        .position(|h| h.key == key && same_holder(&h.owner, owner))
    {
        t.remove(i);
    }
}

/// Whether a shareable holder in this process holds `path` (and its owner file still says so).
pub fn held_shareable_in_process(path: &LockPath, host: &dyn Host) -> bool {
    matches!(join_in_process(path, host), Ok(Some(_)))
}

/// A re-entrant guard on a shareable holder of `path` in this process, if there is one and the
/// owner file still names it (a reclaimed or released lock is never re-entered).
fn join_in_process(path: &LockPath, host: &dyn Host) -> Result<Option<LockGuard>, LockError> {
    let key = shared_key(path.dir());
    let holders: Vec<Owner> = shared_table()
        .iter()
        .filter(|h| h.key == key)
        .map(|h| h.owner.clone())
        .collect();
    if holders.is_empty() {
        return Ok(None);
    }
    match inspect(path, host)? {
        LockState::Held {
            owner: Some(owner), ..
        } if holders.iter().any(|h| same_holder(h, &owner)) => Ok(Some(LockGuard {
            path: path.clone(),
            owner,
            reentrant: true,
            released: false,
            shared: false,
            joined: true,
        })),
        _ => Ok(None),
    }
}

fn release_owned(path: &LockPath, ours: &Owner) -> Result<(), LockError> {
    let file = path.owner_file();
    let current = fs::read_to_string(&file)
        .ok()
        .and_then(|t| Owner::parse(&t));
    match current {
        Some(o) if o.pid == ours.pid && o.boot == ours.boot && o.started == ours.started => {}
        _ => return Err(LockError::NotOwner(path.dir().to_path_buf())),
    }
    match fs::remove_file(&file) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(LockError::io("remove", &file, e)),
    }
    match fs::remove_dir(path.dir()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(LockError::io("rmdir", path.dir(), e)),
    }
}

/// Takes the lock without waiting. `Ok(None)` means it is held by someone else.
pub fn try_acquire(
    path: &LockPath,
    opts: &AcquireOptions,
    host: &dyn Host,
) -> Result<Option<LockGuard>, LockError> {
    let opts = AcquireOptions {
        max_wait: Duration::ZERO,
        ..opts.clone()
    };
    match acquire(path, &opts, host, &mut |_| {}) {
        Ok(g) => Ok(Some(g)),
        Err(LockError::TimedOut { .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Takes the lock, waiting up to `opts.max_wait` (polling every `opts.poll`) and reclaiming it
/// if it is stale. `on_wait` is told who holds it on the first wait and then every minute.
pub fn acquire(
    path: &LockPath,
    opts: &AcquireOptions,
    host: &dyn Host,
    on_wait: &mut dyn FnMut(WaitEvent<'_>),
) -> Result<LockGuard, LockError> {
    if let Some(guard) = reentrant_guard(path, host)? {
        return Ok(guard);
    }
    if let Some(parent) = path.dir().parent() {
        fs::create_dir_all(parent).map_err(|e| LockError::io("mkdir -p", parent, e))?;
    }
    let mut waited = Duration::ZERO;
    let mut next_report = Duration::ZERO;
    let mut fast_retries = 0u32;
    loop {
        match fs::create_dir(path.dir()) {
            Ok(()) => return write_owner(path, opts, host),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(LockError::io("mkdir", path.dir(), e)),
        }
        let state = inspect(path, host)?;
        match &state {
            // Released between our mkdir and the look: try again at once (bounded, in case
            // something keeps recreating it).
            LockState::Free if fast_retries < 100 => {
                fast_retries += 1;
                continue;
            }
            LockState::Stale { .. } if fast_retries < 100 => {
                fast_retries += 1;
                match reclaim(path, host)? {
                    Reclaim::Reclaimed | Reclaim::NotStale => continue,
                    Reclaim::Busy => {} // another waiter is reclaiming: wait a poll
                }
            }
            _ => {}
        }
        if waited >= opts.max_wait {
            let owner = match state.owner() {
                Some(o) => o.to_string(),
                None if state == LockState::Free => "nobody (it kept vanishing)".to_string(),
                None => "an unknown holder (no owner file: a plain mkdir user)".to_string(),
            };
            return Err(LockError::TimedOut {
                name: path.name().to_string(),
                lock: path.dir().to_path_buf(),
                owner,
                waited,
            });
        }
        if waited >= next_report {
            on_wait(WaitEvent {
                lock: path,
                owner: state.owner(),
                waited,
            });
            next_report = waited + WAIT_REPORT_EVERY;
        }
        let step = opts
            .poll
            .min(opts.max_wait - waited)
            .max(Duration::from_millis(1));
        host.sleep(step);
        waited += step;
        fast_retries = 0;
    }
}

/// Like [`acquire`] (it waits for every other holder, including another thread of this
/// process), and then records the guard so that [`acquire_or_join`] callers **in this process**
/// re-enter it instead of waiting for it. A `wtm_it::WineCase` takes its locks this way, so the
/// `DirectWineExec` a case runs shares the case's Wine lock. A guard that is itself re-entrant
/// (`…_HELD` under `cargo xtask with-lock`) is recorded too.
pub fn acquire_shareable(
    path: &LockPath,
    opts: &AcquireOptions,
    host: &dyn Host,
    on_wait: &mut dyn FnMut(WaitEvent<'_>),
) -> Result<LockGuard, LockError> {
    let mut guard = acquire(path, opts, host, on_wait)?;
    register_shared(&guard.path, &guard.owner);
    guard.shared = true;
    Ok(guard)
}

/// Re-enters a holder of `path` taken with [`acquire_shareable`] in this process (while the
/// owner file still names it); otherwise behaves exactly like [`acquire`].
pub fn acquire_or_join(
    path: &LockPath,
    opts: &AcquireOptions,
    host: &dyn Host,
    on_wait: &mut dyn FnMut(WaitEvent<'_>),
) -> Result<LockGuard, LockError> {
    if let Some(guard) = join_in_process(path, host)? {
        return Ok(guard);
    }
    acquire(path, opts, host, on_wait)
}

fn reentrant_guard(path: &LockPath, host: &dyn Host) -> Result<Option<LockGuard>, LockError> {
    let Some(kind) = path.kind() else {
        return Ok(None);
    };
    let Some(holder) = host
        .env(kind.held_env())
        .and_then(|v| v.to_str().and_then(|s| s.trim().parse::<u32>().ok()))
    else {
        return Ok(None);
    };
    match inspect(path, host)? {
        LockState::Held {
            owner: Some(owner), ..
        } if owner.pid == holder => Ok(Some(LockGuard {
            path: path.clone(),
            owner,
            reentrant: true,
            released: false,
            shared: false,
            joined: false,
        })),
        _ => Ok(None),
    }
}

fn write_owner(
    path: &LockPath,
    opts: &AcquireOptions,
    host: &dyn Host,
) -> Result<LockGuard, LockError> {
    let result = (|| {
        let owner = Owner {
            pid: host.pid(),
            boot: host.boot_time()?,
            worktree: opts.worktree.clone(),
            cmd: Some(opts.cmd.clone()).filter(|c| !c.is_empty()),
            started: Some(unix_secs(host.now())),
        };
        let file = path.owner_file();
        let tmp = sibling(&file, &format!(".tmp-{}", host.pid()));
        let mut f = fs::File::create(&tmp).map_err(|e| LockError::io("create", &tmp, e))?;
        f.write_all(owner.render().as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| LockError::io("write", &tmp, e))?;
        fs::rename(&tmp, &file).map_err(|e| LockError::io("rename", &file, e))?;
        Ok(owner)
    })();
    match result {
        Ok(owner) => Ok(LockGuard {
            path: path.clone(),
            owner,
            reentrant: false,
            released: false,
            shared: false,
            joined: false,
        }),
        Err(e) => {
            // Do not leave an ownerless lock behind that only a reboot would clear.
            let _ = fs::remove_dir(path.dir());
            Err(e)
        }
    }
}

/// Outcome of a reclaim attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reclaim {
    Reclaimed,
    /// The lock was not stale (any more) when re-checked under the reclaim mutex.
    NotStale,
    /// Another process holds the reclaim mutex.
    Busy,
}

/// Removes the lock if, re-checked under the `<lock>.reclaim` mutex, it is still stale.
pub fn reclaim(path: &LockPath, host: &dyn Host) -> Result<Reclaim, LockError> {
    let mutex = path.reclaim_dir();
    let mut tried_stale_mutex = false;
    loop {
        match fs::create_dir(&mutex) {
            Ok(()) => break,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && !tried_stale_mutex => {
                tried_stale_mutex = true;
                let old = fs::metadata(&mutex)
                    .and_then(|m| m.modified())
                    .map(|t| {
                        host.now().duration_since(t).unwrap_or_default() > RECLAIM_MUTEX_STALE_AFTER
                    })
                    .unwrap_or(false);
                if !old {
                    return Ok(Reclaim::Busy);
                }
                let _ = fs::remove_dir(&mutex);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(Reclaim::Busy),
            Err(e) => return Err(LockError::io("mkdir", &mutex, e)),
        }
    }
    let result = (|| {
        if !matches!(inspect(path, host)?, LockState::Stale { .. }) {
            return Ok(Reclaim::NotStale);
        }
        let file = path.owner_file();
        match fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(LockError::io("remove", &file, e)),
        }
        match fs::remove_dir(path.dir()) {
            Ok(()) => Ok(Reclaim::Reclaimed),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Reclaim::Reclaimed),
            Err(e) => Err(LockError::io("rmdir", path.dir(), e)),
        }
    })();
    let _ = fs::remove_dir(&mutex);
    result
}

/// `cargo xtask locks --clear-stale`: reclaims the lock if it is stale. Returns the reason.
pub fn clear_stale(path: &LockPath, host: &dyn Host) -> Result<Option<StaleReason>, LockError> {
    match inspect(path, host)? {
        LockState::Stale { reason, .. } => match reclaim(path, host)? {
            Reclaim::Reclaimed => Ok(Some(reason)),
            Reclaim::NotStale | Reclaim::Busy => Ok(None),
        },
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests;
