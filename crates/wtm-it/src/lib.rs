//! wtm-it: the shared harness for the Wine integration (T3), native-feel (T3f) and chaos (T2)
//! tests (ARCHITECTURE §19, MILESTONES WP-0.4 task 8).
//!
//! Owner: Team Quality (WP-0.4 in M0; WP-1.7 runs `cargo xtask it` on it from M1). Tests live in
//! `tests/<domain>_*.rs`, one owner per domain prefix; every Wine case goes through
//! [`WineCase`], which enforces the harness rules of §19:
//!
//! - **Before the case:** free memory ≥ 20 % (else the case is skipped with the reason);
//!   fullscreen cases also need an attended-lite window (unlocked screen) and take
//!   `$DEV/gui.lock`; every case takes `$DEV/wine.lock` (re-entrant under
//!   `cargo xtask with-lock wine`), so one Wine process tree runs per machine across worktrees.
//!   The nextest `wine` profile's test group (`max-threads = 1`) serialises cases inside a run,
//!   and two cases on two threads of one test binary also run one after the other. A fresh Wine
//!   lock does not prove a quiet machine (R27: a case killed by a nextest timeout leaves its Wine
//!   tree behind a dead owner): the case then waits up to 30 s for no Wine process under the
//!   lock's directory and otherwise gives the locks back and fails ([`CaseError::Lock`]).
//! - **Skips fail by default.** A skipped case would pass under nextest having run nothing, so
//!   [`skipped`] panics unless `WTM_IT_ALLOW_SKIP=1` (an explicit opt-in, e.g. on a busy machine
//!   while iterating); acceptance gates never set it.
//! - **Sharing the lock with what the case runs.** The case is the lock's *shareable* holder
//!   (`locks::acquire_shareable`): a `DirectWineExec` in the same process re-enters it instead of
//!   waiting for it, whichever policy it has (`LockPolicy::FromEnv` under `WineCase::start`,
//!   [`WineCase::lock_policy`], or simply [`WineCase::direct_exec`]). If such an exec finds
//!   processes that outlive SIGKILL it asks the case to keep the lock, and the case does. A child
//!   process (a
//!   `wintomac` CLI the case starts) re-enters it through [`WineCase::lock_env`], which hands it
//!   `WINTOMAC_DEV_WINE_LOCK` and `WINTOMAC_DEV_WINE_LOCK_HELD`. Inside one process the lock is
//!   shared with every `DirectWineExec` while a case holds it, so run cases one per process
//!   (nextest, as `cargo xtask it` does) or one at a time.
//! - **During:** a per-case directory `$DEV/it/<run>/<case>`; `focus=` is probed and recorded.
//! - **After:** [`WineCase::finish`] runs `wineserver -k` in every prefix registered with
//!   [`WineCase::wine_prefix`] or by a [`WineCase::direct_exec`] (its `register`/`attach`), then
//!   sweeps those prefixes, the runtime roots, any recorded pid and every pid such an exec
//!   spawned: any leak is killed and fails the case. The locks are released only once the sweep has
//!   passed (leaks killed and confirmed gone); if something outlives SIGKILL they stay held and
//!   turn stale when the test process exits. A case that panics does the same on drop.
#![forbid(unsafe_code)]

pub use wtm_testkit as testkit;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_model::{FocusState, InstalledPrefix, InstalledRuntime, UserSession};
use wtm_testkit::direct::{self, CaseLink, DirectWineExec, LockPolicy};
use wtm_testkit::expectations::{self, ExpectationsFile};
use wtm_testkit::host;
use wtm_testkit::leaks::{self, LeakError, LeakReport, LeakSweep};
use wtm_testkit::locks::{self, AcquireOptions, LockGuard, LockKind, LockPath, SystemHost};

/// How long the post-case sweep waits for processes to exit after `wineserver -k`.
pub const SWEEP_SETTLE: Duration = Duration::from_secs(10);
/// Deadline of each `wineserver -k` the harness runs.
pub const WINESERVER_KILL_DEADLINE: Duration = Duration::from_secs(15);
/// How long [`open_window_server`] waits for this process's WindowServer connection, and
/// [`warm_window_probe`] for each of its two calls.
pub const WINDOW_SERVER_BOUND: Duration = Duration::from_secs(120);

/// The opt-in that lets [`skipped`] pass instead of failing.
pub const ALLOW_SKIP_ENV: &str = "WTM_IT_ALLOW_SKIP";

/// What a case does with [`CaseError::Skip`]: `Err(CaseError::Skip(why)) => return
/// wtm_it::skipped(&why)`. A skip **fails** the test (it ran nothing, so a gate must not go
/// green) unless `WTM_IT_ALLOW_SKIP=1`, in which case it prints `skipped: <why>` and returns.
#[track_caller]
pub fn skipped(why: &str) {
    if std::env::var_os(ALLOW_SKIP_ENV).is_some_and(|v| v == "1") {
        eprintln!("skipped: {why}");
    } else {
        panic!(
            "skipped: {why} (a skipped case ran nothing; set {ALLOW_SKIP_ENV}=1 to allow skips)"
        );
    }
}

/// Why a case did not run or failed in the harness.
#[derive(Debug, thiserror::Error)]
pub enum CaseError {
    /// The case must not run now (low memory, no attended window, test app not built). The test
    /// hands it to [`skipped`], which fails it unless skips are allowed.
    #[error("skipped: {0}")]
    Skip(String),
    #[error("lock: {0}")]
    Lock(String),
    #[error("{0}")]
    Io(String),
    /// Processes were left behind (they have been killed and are gone; the locks are released).
    #[error("leak: {0}")]
    Leak(LeakReport),
    /// Processes were left behind and some outlived SIGKILL: the locks stay held until this test
    /// process exits (then they are stale and the next case reclaims them).
    #[error("leak: {leaked}; still alive after SIGKILL: {survivors}; locks kept: {kept:?}")]
    Unkillable {
        leaked: LeakReport,
        survivors: LeakReport,
        kept: Vec<PathBuf>,
    },
    /// The sweep or a `wineserver -k` could not do its job (a probe failed, `-k` hung).
    #[error("sweep: {0}")]
    Sweep(String),
    /// The case refused to start a `wintomac` CLI: it would have run on a data root that is not
    /// a scratch root (see [`cli_home_from`]). Never a skip: `WTM_IT_ALLOW_SKIP` does not pass it.
    #[error("refused: {0}")]
    Refused(String),
}

/// The variable the `wintomac` CLI takes its data root from (ARCHITECTURE §5).
pub const CLI_HOME_ENV: &str = "WINTOMAC_HOME";

/// The data roots a `wintomac` CLI started by a case must never run on: the debug default
/// `$HOME/Library/Application Support/wintomac-dev/home` (the signed-in dev root, also
/// `$WINTOMAC_DEV/home` when that is set, and `<dev>/home` for the case's own dev dir) and the
/// production root `$HOME/Library/Application Support/jmac` (and `…/wintomac`, its name before
/// the rename to jmac, WP-4.5.10).
fn forbidden_roots(env: &dyn Fn(&str) -> Option<OsString>, dev: Option<&Path>) -> Vec<PathBuf> {
    let var = |k: &str| env(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut roots = Vec::new();
    if let Some(home) = var("HOME") {
        let support = home.join("Library/Application Support");
        roots.push(support.join("wintomac-dev/home"));
        roots.push(support.join("jmac"));
        roots.push(support.join(concat!("win", "tomac")));
    }
    if let Some(d) = var("WINTOMAC_DEV") {
        roots.push(d.join("home"));
    }
    if let Some(d) = dev {
        roots.push(d.join("home"));
    }
    roots
}

/// `p` with `.` and `..` folded lexically, then with its longest existing ancestor resolved
/// through the filesystem (symlinks), so `$DEV/it/../home` and a link to `$DEV/home` both
/// resolve to `$DEV/home` whether or not the rest exists yet.
fn resolve_path(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut lexical = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            other => lexical.push(other.as_os_str()),
        }
    }
    let mut rest = Vec::new();
    let mut base = lexical.as_path();
    loop {
        if let Ok(real) = std::fs::canonicalize(base) {
            let mut out = real;
            out.extend(rest.iter().rev());
            return out;
        }
        match (base.file_name(), base.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_owned());
                base = parent;
            }
            _ => return lexical,
        }
    }
}

/// Checks the data root a `wintomac` CLI started by a case would use (`home`, normally the test
/// process's `$WINTOMAC_HOME`): it must be set, absolute, and must not be or lie inside one of
/// the [`forbidden_roots`] (the signed-in `$DEV/home` above all: a debug CLI with no
/// `WINTOMAC_HOME` runs there and migrates its `state.sqlite`, as a canary case did on
/// 2026-11-09). `dev` is the case's dev dir, if any. Returns the root to pass to the child.
pub fn cli_home_from(
    env: &dyn Fn(&str) -> Option<OsString>,
    dev: Option<&Path>,
) -> Result<PathBuf, CaseError> {
    let hint = "export WINTOMAC_HOME to a scratch root under \"$DEV/it/\" (and adopt the \
                artifacts there with `wintomac artifacts import-local \"$DEV/downloads\"`)";
    let Some(home) = env(CLI_HOME_ENV).filter(|v| !v.is_empty()) else {
        return Err(CaseError::Refused(format!(
            "{CLI_HOME_ENV} is unset, so the wintomac CLI would run on its default data root \
             (a debug build: the signed-in $DEV/home); {hint}"
        )));
    };
    let home = PathBuf::from(home);
    if home.starts_with("~") || !home.is_absolute() {
        return Err(CaseError::Refused(format!(
            "{CLI_HOME_ENV}={} is not an absolute path; {hint}",
            home.display()
        )));
    }
    let resolved = resolve_path(&home);
    for root in forbidden_roots(env, dev) {
        let root = resolve_path(&root);
        if resolved.starts_with(&root) {
            return Err(CaseError::Refused(format!(
                "{CLI_HOME_ENV}={} resolves to {} (inside {}), a root no test may run on; {hint}",
                home.display(),
                resolved.display(),
                root.display()
            )));
        }
    }
    Ok(home)
}

/// [`cli_home_from`] on the test process's environment, with no case dev dir: what a case that
/// starts the CLI checks before it takes any lock.
pub fn cli_home() -> Result<PathBuf, CaseError> {
    cli_home_from(&|k| std::env::var_os(k), None)
}

/// Options for one case.
#[derive(Debug, Clone)]
pub struct CaseOptions {
    /// A T3f case: needs an attended-lite window and `$DEV/gui.lock`.
    pub fullscreen: bool,
    /// The memory floor (§19: 20 %).
    pub min_free_percent: u8,
    pub sweep_settle: Duration,
    /// Keep `$DEV/it/<run>/<case>` after a clean finish (it is always kept after a failure).
    pub keep_dir: bool,
    /// How long a fresh Wine lock waits for the machine to go quiet (R27; 30 s).
    pub quiet_wait: Duration,
}

impl Default for CaseOptions {
    fn default() -> CaseOptions {
        CaseOptions {
            fullscreen: false,
            min_free_percent: host::MIN_FREE_PERCENT,
            sweep_settle: SWEEP_SETTLE,
            keep_dir: std::env::var_os("WTM_IT_KEEP").is_some(),
            quiet_wait: leaks::QUIET_WAIT,
        }
    }
}

/// What a finished case reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseReport {
    pub name: String,
    pub dir: PathBuf,
    /// `focus=` (§19).
    pub focus: FocusState,
    pub free_memory_percent: u8,
    pub sweep: LeakReport,
}

/// A prefix whose wineserver the harness ends after the case.
struct WinePrefix {
    prefix: InstalledPrefix,
    runtime: InstalledRuntime,
    session: UserSession,
}

/// One Wine case: locks, run dir, focus, and the leak sweep that decides whether it passed.
pub struct WineCase {
    name: String,
    /// The dev dir the case runs under (`$DEV`).
    dev: PathBuf,
    dir: PathBuf,
    opts: CaseOptions,
    focus: FocusState,
    free: u8,
    sweep: LeakSweep,
    prefixes: Vec<WinePrefix>,
    /// What the case's `direct_exec()`s registered and spawned.
    link: CaseLink,
    wine_lock: PathBuf,
    wine: Option<LockGuard>,
    gui: Option<LockGuard>,
    finished: bool,
}

impl std::fmt::Debug for WineCase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WineCase")
            .field("name", &self.name)
            .field("dir", &self.dir)
            .field("focus", &self.focus)
            .finish_non_exhaustive()
    }
}

/// The run id: `$WTM_IT_RUN` (set by `cargo xtask it`), else `<unix secs>-<pid>`.
pub fn run_id() -> String {
    std::env::var("WTM_IT_RUN")
        .ok()
        .filter(|v| !v.is_empty() && !v.contains('/'))
        .unwrap_or_else(|| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{secs}-{}", std::process::id())
        })
}

fn safe(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn take(path: LockPath, case: &str) -> Result<LockGuard, CaseError> {
    let opts = AcquireOptions {
        cmd: format!("wtm-it case {case}"),
        ..AcquireOptions::default()
    };
    locks::acquire_shareable(&path, &opts, &SystemHost::new(), &mut |w| {
        eprintln!(
            "wtm-it: {case} waits for {} (held by {})",
            w.lock.dir().display(),
            w.owner
                .map(|o| o.to_string())
                .unwrap_or_else(|| "an unknown holder".into())
        );
    })
    .map_err(|e| CaseError::Lock(e.to_string()))
}

impl WineCase {
    /// Starts a case under the dev data dir of the environment (`$WINTOMAC_DEV` or
    /// `$HOME/Library/Application Support/wintomac-dev`), with the standard lock paths
    /// (`WINTOMAC_DEV_WINE_LOCK` / `WINTOMAC_DEV_GUI_LOCK` override them).
    pub fn start(name: &str, opts: CaseOptions) -> Result<WineCase, CaseError> {
        let host = SystemHost::new();
        let dev = locks::dev_dir(&host).map_err(|e| CaseError::Io(e.to_string()))?;
        let wine = LockPath::for_kind(LockKind::Wine, &host)
            .map_err(|e| CaseError::Lock(e.to_string()))?;
        let gui =
            LockPath::for_kind(LockKind::Gui, &host).map_err(|e| CaseError::Lock(e.to_string()))?;
        WineCase::start_with(name, opts, &dev, wine, gui)
    }

    /// Starts a case under an explicit dev dir, with its locks at `<dev>/wine.lock` and
    /// `<dev>/gui.lock` (tests of the harness itself).
    pub fn start_in(name: &str, opts: CaseOptions, dev: &Path) -> Result<WineCase, CaseError> {
        let lp = |n: &str| {
            LockPath::new(n, dev.join(format!("{n}.lock")))
                .map_err(|e| CaseError::Lock(e.to_string()))
        };
        WineCase::start_with(name, opts, dev, lp("wine")?, lp("gui")?)
    }

    fn start_with(
        name: &str,
        opts: CaseOptions,
        dev: &Path,
        wine_lock: LockPath,
        gui_lock: LockPath,
    ) -> Result<WineCase, CaseError> {
        let free = host::check_memory(opts.min_free_percent)
            .map_err(|e| CaseError::Skip(e.to_string()))?;
        if opts.fullscreen {
            host::attended_lite_ready().map_err(|why| {
                CaseError::Skip(format!(
                    "fullscreen case needs an attended-lite window: {why}"
                ))
            })?;
        }
        let gui = if opts.fullscreen {
            Some(take(gui_lock, name)?)
        } else {
            None
        };
        let wine_dir = wine_lock.dir().to_path_buf();
        let wine = take(wine_lock, name)?;
        // R27: a free (or reclaimed) lock does not prove a quiet machine.
        if !wine.is_reentrant()
            && let Some(scope) = leaks::wine_lock_scope(wine.path())
            && let Err(why) = leaks::quiet_under(&scope, opts.quiet_wait)
        {
            let _ = wine.release();
            if let Some(g) = gui {
                let _ = g.release();
            }
            return Err(CaseError::Lock(format!("{why}; released the locks again")));
        }
        let wine = Some(wine);
        let dir = dev.join("it").join(run_id()).join(safe(name));
        std::fs::create_dir_all(&dir)
            .map_err(|e| CaseError::Io(format!("mkdir {}: {e}", dir.display())))?;
        Ok(WineCase {
            name: name.to_owned(),
            dev: dev.to_path_buf(),
            dir,
            focus: host::focus_state(None),
            free,
            opts,
            sweep: LeakSweep::new(),
            prefixes: Vec::new(),
            link: CaseLink::new(),
            wine_lock: wine_dir,
            wine,
            gui,
            finished: false,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// `$DEV/it/<run>/<case>`.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `focus=` as probed at the start (a test process has no app: `cli`, or `locked`).
    pub fn focus(&self) -> FocusState {
        self.focus
    }

    /// Re-probes focus for `target` (the game's pid), e.g. after a `frontmost-host` hand-off.
    pub fn probe_focus(&mut self, target: Option<i32>) -> FocusState {
        self.focus = host::focus_state(target);
        self.focus
    }

    /// The case's Wine lock as a `DirectWineExec` policy. Any policy naming the same lock
    /// re-enters the case's lock (the case is its shareable holder); this one names it exactly,
    /// also under `start_in`, where `$WINTOMAC_DEV_WINE_LOCK` may point elsewhere.
    pub fn lock_policy(&self) -> LockPolicy {
        LockPolicy::At(self.wine_lock.clone())
    }

    /// A `DirectWineExec` for `runtime` that shares the case's Wine lock, with its logs under
    /// `<case dir>/logs`, linked to the case: every prefix it registers or attaches and every pid
    /// it spawns joins the case's `wineserver -k` and sweep, even if the exec is never drained.
    /// Call `drain()` on it at the end of the case anyway.
    pub fn direct_exec(&self, runtime: InstalledRuntime, session: UserSession) -> DirectWineExec {
        DirectWineExec::new(runtime, session, self.dir.join("logs"))
            .with_lock(self.lock_policy())
            .with_case_link(self.link.clone())
    }

    /// The environment that lets a child process (a `wintomac` CLI the case starts) re-enter the
    /// case's locks instead of waiting 30 minutes for them: `WINTOMAC_DEV_<KIND>_LOCK=<lock dir>`
    /// and `WINTOMAC_DEV_<KIND>_LOCK_HELD=<owner pid>` for each lock the case holds. Pass it with
    /// `Command::envs`.
    pub fn lock_env(&self) -> Vec<(&'static str, OsString)> {
        let mut env = Vec::new();
        for (kind, guard) in [(LockKind::Wine, &self.wine), (LockKind::Gui, &self.gui)] {
            if let Some(g) = guard {
                env.push((kind.path_env(), g.path().dir().as_os_str().to_owned()));
                env.push((kind.held_env(), OsString::from(g.owner().pid.to_string())));
            }
        }
        env
    }

    /// The only way a case starts the `wintomac` CLI (`cli` is the binary): a command with
    /// `WINTOMAC_HOME` set explicitly to the case's scratch root (the test process's
    /// `$WINTOMAC_HOME`, checked by [`cli_home_from`] against this case's `<dev>/home` too) and
    /// the case's [`WineCase::lock_env`]. Refuses ([`CaseError::Refused`]) when that root is unset
    /// or resolves to the signed-in `$DEV/home` (or the production root).
    pub fn cli_command(&self, cli: &Path) -> Result<std::process::Command, CaseError> {
        self.cli_command_from(cli, &|k| std::env::var_os(k))
    }

    /// [`WineCase::cli_command`] with the environment it reads given (tests).
    pub fn cli_command_from(
        &self,
        cli: &Path,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<std::process::Command, CaseError> {
        let home = cli_home_from(env, Some(&self.dev))?;
        let mut cmd = std::process::Command::new(cli);
        cmd.env(CLI_HOME_ENV, &home).envs(self.lock_env());
        Ok(cmd)
    }

    /// Registers a prefix the case runs Wine in: after the case, [`WineCase::finish`] runs
    /// `wineserver -k` in it (the runtime's `wineserver`, env from `PrefixEnv` with `session`)
    /// and sweeps it.
    pub fn wine_prefix(
        &mut self,
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
        session: &UserSession,
    ) {
        self.sweep_prefix(prefix.pfx.as_path());
        self.prefixes.push(WinePrefix {
            prefix: prefix.clone(),
            runtime: runtime.clone(),
            session: session.clone(),
        });
    }

    /// Sweeps this `WINEPREFIX` after the case (no `wineserver -k`; see
    /// [`WineCase::wine_prefix`]).
    pub fn sweep_prefix(&mut self, pfx: impl Into<PathBuf>) {
        self.sweep = std::mem::take(&mut self.sweep).prefix(pfx);
    }

    /// Counts every process that maps this runtime's `ntdll.so` or is its `wineserver`.
    pub fn sweep_runtime(&mut self, root: impl Into<PathBuf>) {
        self.sweep = std::mem::take(&mut self.sweep).runtime_root(root);
    }

    /// A pid the case started, which must be gone afterwards.
    pub fn record_pid(&mut self, pid: u32) {
        self.sweep = std::mem::take(&mut self.sweep).pid(pid);
    }

    /// Adds what the case's `direct_exec()`s registered and spawned to the prefixes and sweep.
    fn absorb_link(&mut self) {
        for lp in self.link.prefixes() {
            if self.prefixes.iter().any(|p| p.prefix.pfx == lp.prefix.pfx) {
                continue;
            }
            self.sweep_prefix(lp.prefix.pfx.as_path());
            self.prefixes.push(WinePrefix {
                prefix: lp.prefix,
                runtime: lp.runtime,
                session: lp.session,
            });
        }
        let pids = self.link.pids();
        self.sweep = std::mem::take(&mut self.sweep).pids(pids);
    }

    /// Whether something that shared the case's Wine lock asked for it to be kept (processes it
    /// started outlived SIGKILL).
    fn keep_requested(&self) -> bool {
        self.wine.as_ref().is_some_and(LockGuard::keep_requested)
    }

    /// `wineserver -k` in every registered prefix. Returns the problems (a spawn failure or a
    /// `-k` that hit its deadline); "no server was running" is not one.
    fn kill_wineservers(&self) -> Vec<String> {
        let log = self.dir.join("logs/harness-wineserver-k.log");
        let mut problems = Vec::new();
        for p in &self.prefixes {
            match direct::kill_wineserver(
                &p.runtime,
                &p.prefix,
                &p.session,
                &log,
                WINESERVER_KILL_DEADLINE,
            ) {
                Ok(Some(_)) => {}
                Ok(None) => problems.push(format!(
                    "wineserver -k for {} hit its {:?} deadline",
                    p.prefix.pfx, WINESERVER_KILL_DEADLINE
                )),
                Err(e) => problems.push(format!("wineserver -k for {}: {e}", p.prefix.pfx)),
            }
        }
        problems
    }

    /// Releases the locks, or keeps them (returning their dirs) when processes may have
    /// survived the sweep.
    fn end_locks(&mut self, keep: bool) -> Vec<PathBuf> {
        let mut kept = Vec::new();
        for g in [self.wine.take(), self.gui.take()].into_iter().flatten() {
            if keep {
                kept.push(g.keep());
            } else {
                let _ = g.release();
            }
        }
        kept
    }

    /// Runs `wineserver -k` in every registered prefix, then the sweep: a leak is killed and
    /// fails the case. Releases the locks only once the sweep has passed or every leaked process
    /// is confirmed gone; keeps them otherwise. Removes the case dir after a clean finish unless
    /// `keep_dir`.
    pub fn finish(mut self) -> Result<CaseReport, CaseError> {
        self.finished = true;
        self.absorb_link();
        let kill_problems = self.kill_wineservers();
        let result = self.sweep.assert_clean(self.opts.sweep_settle);
        let shared_survivors = self.keep_requested();
        let keep = shared_survivors || matches!(&result, Err(e) if e.may_have_survivors());
        let kept = self.end_locks(keep);
        match result {
            Ok(()) if shared_survivors => Err(CaseError::Sweep(format!(
                "a DirectWineExec sharing the case's Wine lock left processes that outlived \
                 SIGKILL; locks kept: {kept:?}"
            ))),
            Ok(()) if kill_problems.is_empty() => {
                if !self.opts.keep_dir {
                    let _ = std::fs::remove_dir_all(&self.dir);
                }
                Ok(CaseReport {
                    name: self.name.clone(),
                    dir: self.dir.clone(),
                    focus: self.focus,
                    free_memory_percent: self.free,
                    sweep: LeakReport::default(),
                })
            }
            Ok(()) => Err(CaseError::Sweep(kill_problems.join("; "))),
            Err(LeakError::Leaked(r)) => Err(CaseError::Leak(r)),
            Err(LeakError::Survivors { leaked, survivors }) => Err(CaseError::Unkillable {
                leaked,
                survivors,
                kept,
            }),
            Err(e) => Err(CaseError::Sweep(format!("{e}; locks kept: {kept:?}"))),
        }
    }
}

impl Drop for WineCase {
    fn drop(&mut self) {
        if !self.finished {
            // A panicking case: end its wineservers and kill what it left (best effort); the
            // locks go only if nothing survived.
            self.absorb_link();
            let _ = self.kill_wineservers();
            let survived = match self.sweep.settle(Duration::from_secs(2)) {
                Ok(r) if r.is_clean() => false,
                Ok(r) => self
                    .sweep
                    .kill_and_confirm(&r)
                    .map_or(true, |left| !left.is_clean()),
                Err(_) => true,
            };
            let keep = survived || self.keep_requested();
            self.end_locks(keep);
        }
    }
}

/// The repo root (`crates/wtm-it/../..`).
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `tests/wine/expectations.toml`, the canary matrix.
pub fn expectations() -> Result<ExpectationsFile, CaseError> {
    let p = repo_root().join(expectations::OUTPUT);
    let text = std::fs::read_to_string(&p)
        .map_err(|e| CaseError::Io(format!("read {}: {e}", p.display())))?;
    ExpectationsFile::parse(&text).map_err(|e| CaseError::Io(e.to_string()))
}

/// `testapps/bin/<app>`, built by `cargo xtask testapps`.
pub fn testapp(app: &str) -> Result<PathBuf, CaseError> {
    let p = repo_root().join("testapps/bin").join(app);
    if p.is_file() {
        Ok(p)
    } else {
        Err(CaseError::Skip(format!(
            "{} is not built (run `cargo xtask testapps`)",
            p.display()
        )))
    }
}

/// Opens this test process's WindowServer connection (its first CGWindowList call) and says how
/// long that took. Call it before the first program whose window a case looks for itself
/// (`shim_bundle`); a case whose supervisor measures the window calls [`warm_window_probe`]. The
/// first call waits at most `bound` and panics past it. Later calls return the first call's time
/// at once.
///
/// A test process's first connection is slow under load, for a reason not found. Measured on
/// 2026-11-09 from the unified log (SkyLight's `server port` to `New connection` in the client):
/// 0.08-0.7 s with no other load; 2.7-25 s for `shim_bundle`'s processes at 02:06-02:08 and 33 s
/// at 03:58, while other worktrees built and ran `nextest`; 96-105 s for test processes in a
/// synthetic burst of 64 of them. It is not a queue of fresh processes: during two of the 02:06
/// waits no other non-app process connected, tccd answered WindowServer's check in 8 ms, and
/// WindowServer connected the case's own Wine processes in about 10 ms. Nor does every fresh
/// process wait: `system_profiler` connected in 13-25 ms during the third, and the wintomac CLI
/// 18 times in 10-17 ms at 02:09-02:12. Paid inside a poll, the wait hides a short program:
/// `shim_bundle`'s 02:06-02:08 failures saw neither the identity nor the window of an 8 s
/// program.
#[track_caller]
pub fn open_window_server(bound: Duration) -> Duration {
    static OPENED: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    once_bounded(&OPENED, bound, "WindowServer connection", || {
        let _ = wtm_sys::windows::all();
    })
}

/// What [`warm_window_probe`] paid, each the first call's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowProbeWarm {
    /// This process's WindowServer connection ([`open_window_server`]).
    pub connection: Duration,
    /// Its process-manager check-in: its first frontmost query (`GetFrontProcess`).
    pub check_in: Duration,
}

/// Pays this test process's first calls of a supervisor's window probes before the first
/// session: the WindowServer connection ([`open_window_server`]) and then the process-manager
/// check-in (one `wtm_sys::activation::frontmost_pid`, the stage probes' and Game Mode's
/// frontmost query). Call it before the first spawn of a case whose supervisor measures a window
/// (`first_window_ms`, the stages, `activation_ms`), in every process that runs such a session
/// (a re-executed helper too). Each call waits at most `bound` and panics past it; later calls
/// return the first times at once.
///
/// The check-in is what hid Q8b run 1's window (`native_feel_shader_cache_sik`: `clean_exit` at
/// 4.25 s, no `first_window_ms`). The unified log of that test process: SkyLight's connection
/// open in 0.48 s, then, on the window probe's thread, `CHECKIN` 2.6 s and `Registered` 4.4 s
/// into the session, about 140 ms after the leader's exit. The probe that had found the window
/// was waiting on the stage facts' frontmost query, and Phase 1 had ended at the exit. Q8a's
/// first `native_feel_hud_log_only_sik` session shows the same (`Registered` about 2 s after its
/// 4.9 s exit). A first window no longer waits for a stage fact (`wtm-supervisor`'s
/// `WindowWatch`), and the supervisor makes both calls at its first attach on a thread it does
/// not wait for; this wait keeps the stages and Game Mode's frontmost check of a case's first
/// session off a check-in still in flight.
#[track_caller]
pub fn warm_window_probe(bound: Duration) -> WindowProbeWarm {
    static CHECKED_IN: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    let connection = open_window_server(bound);
    let check_in = once_bounded(&CHECKED_IN, bound, "process-manager check-in", || {
        let _ = wtm_sys::activation::frontmost_pid();
    });
    WindowProbeWarm {
        connection,
        check_in,
    }
}

/// Runs `call` once per process on a thread of its own, waiting at most `bound` (a panic past
/// it), and keeps its time in `cell`.
#[track_caller]
fn once_bounded(
    cell: &'static std::sync::OnceLock<Duration>,
    bound: Duration,
    what: &str,
    call: fn(),
) -> Duration {
    if let Some(took) = cell.get() {
        return *took;
    }
    let t0 = std::time::Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        call();
        let _ = tx.send(());
    });
    match rx.recv_timeout(bound) {
        Ok(()) => *cell.get_or_init(|| t0.elapsed()),
        Err(_) => panic!("this test process got no {what} in {bound:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{SyncMode, ToolOutput};
    use wtm_testkit::locks::Host as _;
    use wtm_testkit::script::Script;
    use wtm_testkit::{FakeWineBins, fixtures, proc};

    fn quick() -> CaseOptions {
        CaseOptions {
            min_free_percent: 0,
            sweep_settle: Duration::from_millis(200),
            keep_dir: false,
            quiet_wait: Duration::from_secs(1),
            ..CaseOptions::default()
        }
    }

    /// An environment of `(key, value)` pairs, as `cli_home_from` reads it.
    fn env_of(pairs: &[(&str, &Path)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let map: std::collections::HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.as_os_str().to_owned()))
            .collect();
        move |k| map.get(k).cloned()
    }

    /// 2026-11-09 12:18: a canary case started the product CLI with no `WINTOMAC_HOME`, so the
    /// debug default ran it on the signed-in `$DEV/home` and migrated its `state.sqlite`. A case
    /// now refuses to start the CLI unless `WINTOMAC_HOME` names a scratch root: unset, empty,
    /// relative, `~`, the signed-in root under any spelling (trailing slash, `..`, a symlink, a
    /// subdirectory, `$WINTOMAC_DEV/home`) and the production root are all refused.
    #[test]
    fn a_cli_without_a_scratch_wintomac_home_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("u");
        let support = home.join("Library/Application Support");
        let dev = support.join("wintomac-dev");
        std::fs::create_dir_all(dev.join("home")).unwrap();
        std::fs::create_dir_all(dev.join("it")).unwrap();
        std::os::unix::fs::symlink(dev.join("home"), dev.join("it/link")).unwrap();
        let other_dev = tmp.path().join("other-dev");
        let refused = |pairs: &[(&str, &Path)], case_dev: Option<&Path>, why: &str| {
            let mut all = vec![("HOME", home.as_path())];
            all.extend_from_slice(pairs);
            match cli_home_from(&env_of(&all), case_dev) {
                Err(CaseError::Refused(m)) => assert!(m.contains(why), "{pairs:?}: {m}"),
                other => panic!("{pairs:?} must be refused, got {other:?}"),
            }
        };
        refused(&[], None, "is unset");
        refused(&[("WINTOMAC_HOME", Path::new(""))], None, "is unset");
        refused(
            &[("WINTOMAC_HOME", Path::new("it/x"))],
            None,
            "not an absolute",
        );
        refused(
            &[("WINTOMAC_HOME", Path::new("~/Library/x"))],
            None,
            "not an absolute",
        );
        let signed_in = [
            dev.join("home"),
            PathBuf::from(format!("{}/", dev.join("home").display())),
            dev.join("it/../home"),
            dev.join("./home"),
            dev.join("home/sub"),
            dev.join("it/link"),
            dev.join("it/link/not-yet"),
            support.join("jmac"),
            support.join(concat!("win", "tomac")),
        ];
        for p in &signed_in {
            refused(&[("WINTOMAC_HOME", p)], None, "a root no test may run on");
        }
        // `$WINTOMAC_DEV/home` and the case's own `<dev>/home`, wherever they are.
        refused(
            &[
                ("WINTOMAC_DEV", &other_dev),
                ("WINTOMAC_HOME", &other_dev.join("home")),
            ],
            None,
            "a root no test may run on",
        );
        refused(
            &[("WINTOMAC_HOME", &other_dev.join("home"))],
            Some(&other_dev),
            "a root no test may run on",
        );
        // A scratch root (existing or not) is what the child gets.
        for ok in [dev.join("it/wave2-int"), dev.join("it/new/run")] {
            let env = env_of(&[("HOME", &home), ("WINTOMAC_HOME", &ok)]);
            assert_eq!(cli_home_from(&env, Some(&dev)).unwrap(), ok);
        }
    }

    /// T1: the command a case builds for the CLI carries the scratch root explicitly (the child
    /// sees it, whatever the test process inherited) and the case's lock env; with the case's own
    /// `<dev>/home` it is refused before anything is spawned.
    #[test]
    fn a_case_starts_the_cli_only_on_its_scratch_root() {
        let dev = tempfile::tempdir().unwrap();
        let case = WineCase::start_in("cli home", quick(), dev.path()).unwrap();
        let env_cli = Path::new("/usr/bin/env");
        let home = Path::new("/nonexistent-home-of-the-test");
        match case.cli_command_from(
            env_cli,
            &env_of(&[("HOME", home), ("WINTOMAC_HOME", &dev.path().join("home"))]),
        ) {
            Err(CaseError::Refused(m)) => assert!(m.contains("a root no test may run on"), "{m}"),
            other => panic!("the case's own $DEV/home must be refused, got {other:?}"),
        }
        match case.cli_command_from(env_cli, &env_of(&[("HOME", home)])) {
            Err(CaseError::Refused(m)) => assert!(m.contains("is unset"), "{m}"),
            other => panic!("an unset WINTOMAC_HOME must be refused, got {other:?}"),
        }
        let scratch = dev.path().join("it/scratch-root");
        let mut cmd = case
            .cli_command_from(
                env_cli,
                &env_of(&[("HOME", home), ("WINTOMAC_HOME", &scratch)]),
            )
            .unwrap();
        let out = proc::run_captured(&mut cmd, Duration::from_secs(10)).unwrap();
        assert!(out.success(), "{}", out.stderr);
        let line = format!("WINTOMAC_HOME={}", scratch.display());
        assert!(out.stdout.lines().any(|l| l == line), "{}", out.stdout);
        let lock = format!(
            "WINTOMAC_DEV_WINE_LOCK={}",
            dev.path().join("wine.lock").display()
        );
        assert!(out.stdout.lines().any(|l| l == lock), "{}", out.stdout);
        case.finish().unwrap();
    }

    /// A process whose image is `<dir>/bin/wineserver` (a clone of the fake server), so the
    /// machine-wide Wine probe counts it, serving `<dir>/pfx`.
    fn wine_image_under(dir: &Path) -> std::process::Child {
        let bins = FakeWineBins::locate().unwrap();
        let bin = dir.join("bin/wineserver");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::copy(&bins.wineserver, &bin).unwrap();
        let pfx = dir.join("pfx");
        std::fs::create_dir_all(&pfx).unwrap();
        std::process::Command::new(&bin)
            .args(["-f", "-p60"])
            .env("WINEPREFIX", &pfx)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    /// R27: a nextest timeout kills a case but not its Wine tree (own process groups); its lock's
    /// owner is dead, so the next case reclaims the lock, and must then refuse to run beside the
    /// orphaned tree instead of starting a second one.
    #[test]
    fn a_reclaimed_lock_beside_live_wine_processes_is_refused() {
        let dev = tempfile::tempdir().unwrap();
        let mut orphan = wine_image_under(dev.path());
        let lock = dev.path().join("wine.lock");
        std::fs::create_dir(&lock).unwrap();
        let dead = {
            let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
            let pid = c.id();
            c.wait().unwrap();
            pid
        };
        let boot = SystemHost::new().boot_time().unwrap();
        std::fs::write(
            dev.path().join("wine.lock.owner"),
            format!("{dead} {boot} /killed-case\n"),
        )
        .unwrap();
        let start = std::time::Instant::now();
        while leaks::quiet_under(dev.path(), Duration::ZERO).is_ok() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "the fake server never mapped"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        match WineCase::start_in("after a killed case", quick(), dev.path()) {
            Err(CaseError::Lock(why)) => assert!(why.contains("still running"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert!(!lock.exists(), "the lock was given back, not kept");
        let _ = orphan.kill();
        let _ = orphan.wait();
        let case = WineCase::start_in("quiet again", quick(), dev.path()).unwrap();
        case.finish().unwrap();
    }

    /// A Sikarugir-shaped runtime tree whose `wine`/`wineserver` are the fake binaries, a
    /// scratch prefix for it, and a test session, all under `root`.
    struct FakeWorld {
        rt: InstalledRuntime,
        prefix: InstalledPrefix,
        session: UserSession,
    }

    impl FakeWorld {
        fn new(root: &Path) -> FakeWorld {
            let bins = FakeWineBins::locate().unwrap();
            let rt = fixtures::sikarugir(&root.join("data"));
            fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins).unwrap();
            let prefix =
                fixtures::scratch_prefix(&root.join("prefixes"), "case", &rt, SyncMode::Msync)
                    .unwrap();
            FakeWorld {
                rt,
                prefix,
                session: fixtures::test_session(root),
            }
        }
    }

    /// `run_tool`, failing (instead of hanging for 30 minutes) if the exec waits on a lock.
    async fn run_bounded(
        exec: &DirectWineExec,
        h: &wtm_model::PrefixHandle,
        script: Script,
    ) -> ToolOutput {
        use wtm_model::WineExec as _;
        tokio::time::timeout(
            Duration::from_secs(60),
            exec.run_tool(h, script.tool(), Duration::from_secs(20)),
        )
        .await
        .expect("DirectWineExec waited on the case's own Wine lock")
        .unwrap()
    }

    #[tokio::test]
    async fn a_case_and_its_direct_exec_share_the_wine_lock() {
        let dev = tempfile::tempdir().unwrap();
        let w = FakeWorld::new(dev.path());
        let mut case = WineCase::start_in("shared lock", quick(), dev.path()).unwrap();
        // The exec names the case's lock directly (not through the case's helpers).
        let exec = DirectWineExec::new(w.rt.clone(), w.session.clone(), case.dir().join("logs"))
            .with_lock(LockPolicy::At(dev.path().join("wine.lock")));
        let h = exec.register(w.prefix.clone()).unwrap();
        let out = run_bounded(&exec, &h, Script::new().exit(0)).await;
        assert_eq!(out.code, 0);
        assert!(exec.holds_lock());
        assert!(exec.drain().await.unwrap().is_clean());
        assert!(
            dev.path().join("wine.lock").is_dir(),
            "drain leaves the case's lock to the case"
        );
        case.wine_prefix(&w.prefix, &w.rt, &w.session);
        case.finish().unwrap();
        assert!(!dev.path().join("wine.lock").exists());
    }

    #[tokio::test]
    async fn finish_ends_the_wineservers_of_registered_prefixes() {
        let dev = tempfile::tempdir().unwrap();
        let w = FakeWorld::new(dev.path());
        let mut case = WineCase::start_in("no drain", quick(), dev.path()).unwrap();
        let exec = case.direct_exec(w.rt.clone(), w.session.clone());
        let h = exec.register(w.prefix.clone()).unwrap();
        // A tool that leaves a detached Wine child (and its lingering server) behind, and no
        // drain(): the harness's own `wineserver -k` must end both.
        let out = run_bounded(&exec, &h, Script::new().child(Script::hangs()).exit(0)).await;
        assert_eq!(out.code, 0);
        let st = wtm_testkit::fakewine::StateDir::new(w.prefix.pfx.as_path());
        assert!(!st.live_clients().is_empty());
        assert!(st.live_server().is_some());
        case.wine_prefix(&w.prefix, &w.rt, &w.session);
        // Ok, not Leak: `wineserver -k` ended them before the sweep looked.
        case.finish().unwrap();
        assert!(st.live_clients().is_empty());
        assert!(st.live_server().is_none());
        assert!(!dev.path().join("wine.lock").exists());
        drop(exec);
    }

    /// A case that never calls `wine_prefix()`: what its `direct_exec()` registered and spawned
    /// is still ended and swept by `finish()` (the exec is not even drained first).
    #[tokio::test]
    async fn finish_covers_what_a_direct_exec_registered_and_spawned() {
        use wtm_model::{PrefixProcesses as _, ReadyProbe};
        let dev = tempfile::tempdir().unwrap();
        let w = FakeWorld::new(dev.path());
        let case = WineCase::start_in("linked exec", quick(), dev.path()).unwrap();
        let exec = case.direct_exec(w.rt.clone(), w.session.clone());
        let h = exec.register(w.prefix.clone()).unwrap();
        let out = run_bounded(&exec, &h, Script::new().child(Script::hangs()).exit(0)).await;
        assert_eq!(out.code, 0);
        let spec = wtm_model::ProcessSpec {
            prefix: w.prefix.meta.id.clone(),
            program: Script::hangs().program(),
            extra_env: wtm_model::EnvSet::new(),
            launch_model: wtm_model::LaunchModel::Plain,
            class: wtm_model::ProcClass::Game,
            qos: wtm_model::Qos::UserInteractive,
            log: fixtures::path(case.dir().join("logs/game.log")),
            ready: ReadyProbe::None,
            ready_deadline: wtm_model::Millis::from_secs(20),
        };
        let io = wtm_testkit::contract::harnesses::session_io_in(
            case.dir(),
            &std::sync::atomic::AtomicU32::new(0),
        );
        let game = exec.spawn(spec, &io).await.unwrap();
        let st = wtm_testkit::fakewine::StateDir::new(w.prefix.pfx.as_path());
        assert!(st.live_server().is_some());
        let r = case.finish();
        assert!(
            matches!(r, Ok(_) | Err(CaseError::Leak(_))),
            "the linked prefix and pid were swept: {r:?}"
        );
        // Killed (a zombie until the exec, its parent, reaps it on drop).
        assert!(!wtm_testkit::leaks::is_live(
            u32::try_from(game.pid).unwrap()
        ));
        assert!(st.live_server().is_none());
        assert!(!dev.path().join("wine.lock").exists());
        drop(exec);
        assert!(st.live_clients().is_empty());
    }

    /// A `DirectWineExec` that joined the case's lock and kept it (its processes outlived
    /// SIGKILL) makes the case keep the lock instead of releasing it beside them.
    #[test]
    fn a_joined_keep_makes_the_case_keep_its_locks() {
        let dev = tempfile::tempdir().unwrap();
        let case = WineCase::start_in("joined keep", quick(), dev.path()).unwrap();
        let lock = LockPath::new("wine", dev.path().join("wine.lock")).unwrap();
        let joined = locks::acquire_or_join(
            &lock,
            &AcquireOptions::default(),
            &SystemHost::new(),
            &mut |_| panic!("must not wait"),
        )
        .unwrap();
        assert!(joined.is_joined());
        let _ = joined.keep();
        match case.finish() {
            Err(CaseError::Sweep(why)) => assert!(why.contains("outlived"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert!(dev.path().join("wine.lock").is_dir(), "kept");
    }

    #[test]
    fn a_skip_fails_unless_allowed() {
        let r = std::panic::catch_unwind(|| skipped("not built"));
        let allowed = std::env::var_os(ALLOW_SKIP_ENV).is_some_and(|v| v == "1");
        assert_eq!(r.is_ok(), allowed);
    }

    /// The default path a case author writes (`WineCase::start` + `DirectWineExec::new`, whose
    /// policy is `FromEnv`) under the acceptance preamble's `WINTOMAC_DEV_WINE_LOCK`, plus a CLI
    /// child that takes the lock with the standard protocol. It runs in a child process because
    /// the variable cannot be set in-process; the child has a 90 s deadline, so a lock wait on
    /// itself fails the test instead of hanging it.
    #[test]
    fn default_policy_exec_and_cli_child_share_the_case_lock_under_the_env_lock() {
        let root = tempfile::tempdir().unwrap();
        let bins = FakeWineBins::locate().unwrap();
        let exe = std::env::current_exe().unwrap();
        let r = proc::run_captured(
            std::process::Command::new(&exe)
                .args([
                    "tests::inner_default_policy_case",
                    "--exact",
                    "--ignored",
                    "--nocapture",
                ])
                .env("WTM_IT_INNER_ROOT", root.path())
                .env("WINTOMAC_DEV", root.path().join("dev"))
                .env("WINTOMAC_DEV_WINE_LOCK", root.path().join("dev/wine.lock"))
                .env("WINTOMAC_DEV_GUI_LOCK", root.path().join("dev/gui.lock"))
                .env("WTM_FAKE_WINE", &bins.wine)
                .env("WTM_FAKE_WINESERVER", &bins.wineserver)
                .env("WTM_IT_RUN", "harness-default-policy")
                .env_remove("WINTOMAC_DEV_WINE_LOCK_HELD")
                .env_remove("WINTOMAC_DEV_GUI_LOCK_HELD"),
            Duration::from_secs(90),
        )
        .unwrap();
        assert!(
            r.success() && r.stdout.contains("1 passed"),
            "timed out: {}\n{}\n{}",
            r.timed_out(),
            r.stdout,
            r.stderr
        );
        assert!(!root.path().join("dev/wine.lock").exists());
    }

    #[tokio::test]
    #[ignore = "the child half of default_policy_exec_and_cli_child_share_the_case_lock_under_the_env_lock"]
    async fn inner_default_policy_case() {
        use wtm_model::{PrefixProcesses as _, StopMode, StopTarget};
        let root = PathBuf::from(std::env::var_os("WTM_IT_INNER_ROOT").expect("run by its parent"));
        let w = FakeWorld::new(&root);
        let mut case = WineCase::start("default policy", quick()).unwrap();
        let lock = root.join("dev/wine.lock");
        assert!(lock.is_dir());
        let exec = DirectWineExec::new(w.rt.clone(), w.session.clone(), case.dir().join("logs"));
        let h = exec.register(w.prefix.clone()).unwrap();
        let out = run_bounded(&exec, &h, Script::new().exit(0)).await;
        assert_eq!(out.code, 0);
        assert!(exec.holds_lock());
        // A product CLI child the case starts takes $WINTOMAC_DEV_WINE_LOCK itself.
        let child = proc::run_captured(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "tests::inner_cli_child",
                    "--exact",
                    "--ignored",
                    "--nocapture",
                ])
                .envs(case.lock_env()),
            Duration::from_secs(60),
        )
        .unwrap();
        assert!(
            child.success() && child.stdout.contains("1 passed"),
            "{}\n{}",
            child.stdout,
            child.stderr
        );
        exec.stop(h.id(), StopTarget::All, StopMode::Kill)
            .await
            .unwrap();
        assert!(exec.drain().await.unwrap().is_clean());
        assert!(lock.is_dir(), "the case still holds the lock after drain");
        case.wine_prefix(&w.prefix, &w.rt, &w.session);
        case.finish().unwrap();
        assert!(!lock.exists());
    }

    #[test]
    #[ignore = "the CLI-child half of inner_default_policy_case"]
    fn inner_cli_child() {
        let host = SystemHost::new();
        let path = LockPath::for_kind(LockKind::Wine, &host).unwrap();
        assert!(
            path.dir().is_dir(),
            "the case holds {}",
            path.dir().display()
        );
        let opts = AcquireOptions {
            max_wait: Duration::from_secs(5),
            ..AcquireOptions::default()
        };
        let g = locks::acquire(&path, &opts, &host, &mut |_| {}).unwrap();
        assert!(g.is_reentrant(), "the CLI child re-enters the case's lock");
        g.release().unwrap();
        assert!(path.dir().is_dir(), "and leaves it to the case");
    }

    #[test]
    fn case_takes_the_wine_lock_and_releases_it_after_a_clean_sweep() {
        let dev = tempfile::tempdir().unwrap();
        let mut case = WineCase::start_in("harness smoke", quick(), dev.path()).unwrap();
        assert!(dev.path().join("wine.lock").is_dir());
        assert!(!dev.path().join("gui.lock").exists());
        assert!(case.dir().starts_with(dev.path().join("it")));
        assert!(matches!(
            case.focus(),
            FocusState::Cli | FocusState::ScreenLocked
        ));
        let pfx = case.dir().join("pfx");
        std::fs::create_dir_all(&pfx).unwrap();
        case.sweep_prefix(&pfx);
        let dir = case.dir().to_path_buf();
        let r = case.finish().unwrap();
        assert!(r.sweep.is_clean());
        assert!(!dev.path().join("wine.lock").exists());
        assert!(!dir.exists());
    }

    #[test]
    fn a_leaking_case_fails_and_its_leak_is_killed() {
        let dev = tempfile::tempdir().unwrap();
        let mut case = WineCase::start_in("leaky", quick(), dev.path()).unwrap();
        let pfx = case.dir().join("pfx/drive_c/windows");
        std::fs::create_dir_all(&pfx).unwrap();
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .current_dir(&pfx)
            .spawn()
            .unwrap();
        case.sweep_prefix(case.dir().join("pfx"));
        case.record_pid(child.id());
        match case.finish() {
            Err(CaseError::Leak(r)) => assert!(r.pids().contains(&child.id()), "{r}"),
            other => panic!("{other:?}"),
        }
        let status = child.wait().unwrap();
        assert!(!status.success());
        assert!(!dev.path().join("wine.lock").exists());
    }

    #[test]
    fn low_memory_and_locked_screens_skip() {
        let dev = tempfile::tempdir().unwrap();
        let opts = CaseOptions {
            min_free_percent: 101,
            ..CaseOptions::default()
        };
        assert!(matches!(
            WineCase::start_in("x", opts, dev.path()),
            Err(CaseError::Skip(_))
        ));
        if host::screen_locked().unwrap_or(true) {
            let opts = CaseOptions {
                fullscreen: true,
                ..quick()
            };
            assert!(matches!(
                WineCase::start_in("fs", opts, dev.path()),
                Err(CaseError::Skip(_))
            ));
            assert!(!dev.path().join("gui.lock").exists());
        }
    }

    #[test]
    fn expectations_and_testapps_resolve() {
        let e = expectations().unwrap();
        assert_eq!(e.summary.spike_rows, 34);
        assert!(e.runnable(false).count() > 0);
        assert!(matches!(
            testapp("no-such-app.exe"),
            Err(CaseError::Skip(_))
        ));
        assert_eq!(safe("a b/c"), "a-b-c");
        assert!(!run_id().is_empty());
    }
}
