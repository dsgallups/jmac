//! `DirectWineExec`: a deadline-bounded `std::process` implementation of `WineExec` and a minimal
//! `PrefixProcesses` (MILESTONES WP-0.4 task 4). Runtime, Graphics and Steam use it until the
//! supervisor (WP-1.5) lands.
//!
//! - **Environment** comes only from `PrefixEnv` (built from the prefix, the runtime and its
//!   resolved requirements) composed with the user session; children start with `env_clear()`.
//!   Every exec goes through `GuardedExec`, so the SIP guard applies.
//! - **Children** run in their own process group with stdin `/dev/null` and stdout/stderr
//!   appended to a log file (never a pipe). Every wait has a deadline; at the deadline the group
//!   gets SIGKILL.
//! - **The wineserver** is started explicitly (`wineserver -f -p<linger>`, stderr to
//!   `<logs>/wineserver-<prefix>.log`) before the first `spawn`, as §7.2 prescribes; tools run
//!   through `bin/wine`, which starts one itself if needed. A wineserver already serving the
//!   prefix (one that `bin/wine` started and that still lingers) is adopted rather than
//!   duplicated: Wine finds it the way `wineserver -k` does, through the owner of the
//!   `<server dir>/lock` record lock ([`existing_server`]), and a duplicate that loses that race
//!   (it exits with status 2) is replaced by the winner.
//! - **Runtimes**: [`DirectWineExec::new`] binds a default runtime ([`DirectWineExec::register`]);
//!   `PrefixProcesses::attach` binds a prefix to any runtime, so one host serves several.
//! - **The dev Wine lock**: with [`LockPolicy::FromEnv`] (the default) and
//!   `WINTOMAC_DEV_WINE_LOCK` set, it takes that lock before its first Wine process and releases
//!   it in [`DirectWineExec::drain`] only after `wineserver -k` and a clean leak sweep, as the
//!   product does (§7.2); if a leaked process outlives SIGKILL the lock is kept (it turns stale
//!   when this process exits). Both policies take the lock with
//!   [`locks::acquire_or_join`], so inside a `wtm_it::WineCase` (which holds the same lock as a
//!   shareable holder) they re-enter the case's lock instead of waiting for it; a joined lock that
//!   must be kept makes the case keep it too. `WINTOMAC_DEV_WINE_LOCK_HELD` re-entrancy is
//!   honoured (`cargo xtask with-lock wine -- …`). A fresh (not re-entrant) acquisition then
//!   waits for no Wine process under the lock's directory (R27, `leaks::quiet_under`) and
//!   otherwise gives the lock back and fails `Busy`.
//! - **Case link**: with [`DirectWineExec::with_case_link`] (what `WineCase::direct_exec` sets)
//!   every prefix it registers or attaches and every pid it spawns is reported to the case, whose
//!   `finish()` runs `wineserver -k` in those prefixes and sweeps them and the pids.
//! - **Ready probes**: `None`, `LogLine` (the log file), `Registry` (`reg query` through
//!   `run_tool`). `Window` needs CGWindowList (`wtm-sys::windows`, WP-1.4) and is `Unsupported`.
//! - **Launch models**: `Plain` (`bin/wine <exe>`), `DirectShim`/`SpawnEmbedded` (the bundle's
//!   executable, the loader clone). `LaunchServicesStub` and the hand-offs are `Unsupported`.
//! - **Stop**: `Graceful` = `taskkill /im` per program then a 5 s wait; `Terminate` = SIGTERM to
//!   each process group; `Kill` = SIGKILL, plus `wineserver -k` for `StopTarget::All`.
//!   It starts no sessions, so `StopTarget::Session` is `NotFound`.

use crate::fixtures;
use crate::leaks::{LeakReport, LeakSweep};
use crate::locks::{self, AcquireOptions, LockGuard, LockKind, LockPath, SystemHost};
use crate::proc;
use crate::registry::{self, check_value, parse_query_value, render_reg_file};
use async_trait::async_trait;
use nix::sys::signal::Signal;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use wtm_model::*;

/// A prefix a `DirectWineExec` registered, as its [`CaseLink`] reports it.
#[derive(Debug, Clone)]
pub struct LinkedPrefix {
    pub prefix: InstalledPrefix,
    pub runtime: InstalledRuntime,
    pub session: UserSession,
}

#[derive(Debug, Default)]
struct LinkState {
    prefixes: Vec<LinkedPrefix>,
    pids: Vec<u32>,
}

/// What a `DirectWineExec` reports to the `wtm_it::WineCase` it runs in: the prefixes it serves
/// and the pids it spawned, so the case's sweep covers them even when the exec was never drained.
/// Cheap to clone; clones share state.
#[derive(Debug, Clone, Default)]
pub struct CaseLink(Arc<Mutex<LinkState>>);

impl CaseLink {
    pub fn new() -> CaseLink {
        CaseLink::default()
    }

    fn state(&self) -> MutexGuard<'_, LinkState> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Every prefix reported so far (one entry per `WINEPREFIX`).
    pub fn prefixes(&self) -> Vec<LinkedPrefix> {
        self.state().prefixes.clone()
    }

    /// Every pid reported so far.
    pub fn pids(&self) -> Vec<u32> {
        self.state().pids.clone()
    }

    fn add_prefix(&self, p: LinkedPrefix) {
        let mut st = self.state();
        st.prefixes.retain(|q| q.prefix.pfx != p.prefix.pfx);
        st.prefixes.push(p);
    }

    fn add_pid(&self, pid: u32) {
        self.state().pids.push(pid);
    }
}

/// Which dev Wine lock `DirectWineExec` takes. Either lock is re-entered when a shareable
/// holder in this process (a `wtm_it::WineCase`) already holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockPolicy {
    /// `$WINTOMAC_DEV_WINE_LOCK` when set (like the product), else none.
    FromEnv,
    /// This lock directory (tests use a temp path; `WineCase::lock_policy()` names the case's).
    At(PathBuf),
    /// No lock (only for fake Wine in a test that holds its own lock).
    None,
}

/// Deadlines and knobs.
#[derive(Debug, Clone)]
pub struct DirectOptions {
    /// How long an explicitly started wineserver may take to come up.
    pub server_start: Duration,
    /// Deadline of `wineserver -k`.
    pub kill_deadline: Duration,
    /// The graceful stop rung (§7.5: 5 s).
    pub graceful: Duration,
    /// The SIGTERM rung (§7.5: 3 s).
    pub terminate: Duration,
    /// How long the drain waits for the prefix to empty before it kills what is left.
    pub drain_settle: Duration,
    /// A winetricks script for `WineTool::Winetricks`; without one it is `Unsupported`.
    pub winetricks: Option<PathBuf>,
    /// How long a fresh Wine lock waits for the machine to go quiet (R27; 30 s).
    pub quiet_wait: Duration,
}

impl Default for DirectOptions {
    fn default() -> DirectOptions {
        DirectOptions {
            server_start: Duration::from_secs(10),
            kill_deadline: Duration::from_secs(15),
            graceful: Duration::from_secs(5),
            terminate: Duration::from_secs(3),
            drain_settle: Duration::from_secs(5),
            winetricks: None,
            quiet_wait: crate::leaks::QUIET_WAIT,
        }
    }
}

struct Registered {
    prefix: InstalledPrefix,
    runtime: InstalledRuntime,
    env: PrefixEnv,
}

/// A wineserver this host started (`child`) or adopted (`child: None`: it was already serving
/// the prefix, e.g. started by `bin/wine` during a `run_tool`, and is still lingering).
struct ServerChild {
    child: Option<Child>,
    pid: u32,
    start_time: u64,
}

/// Picks the spawned processes a stop applies to.
type Selector = Box<dyn Fn(&Spawned) -> bool + Send + Sync>;

struct Spawned {
    child: Child,
    prefix: PrefixId,
    program: String,
    class: ProcClass,
}

#[derive(Default)]
struct Inner {
    prefixes: BTreeMap<PrefixId, Registered>,
    servers: BTreeMap<PrefixId, ServerChild>,
    procs: Vec<Spawned>,
    /// Prefixes in which a Wine process ran (drained with `wineserver -k`).
    touched: BTreeSet<PrefixId>,
    lock: Option<LockGuard>,
    log_seq: u64,
}

/// See the module docs.
pub struct DirectWineExec {
    /// The runtime [`DirectWineExec::register`] binds (`attach` takes its own).
    runtime: Option<InstalledRuntime>,
    session: UserSession,
    logs: PathBuf,
    lock_policy: LockPolicy,
    opts: DirectOptions,
    link: Option<CaseLink>,
    inner: Arc<Mutex<Inner>>,
}

impl std::fmt::Debug for DirectWineExec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectWineExec")
            .field(
                "runtime",
                &self
                    .runtime
                    .as_ref()
                    .map(|r| r.spec.artifact.id.to_string()),
            )
            .field("logs", &self.logs)
            .field("lock_policy", &self.lock_policy)
            .finish_non_exhaustive()
    }
}

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn io_err(what: &str, path: &Path, e: std::io::Error) -> CoreError {
    CoreError::internal(format!("{what} {}: {e}", path.display()))
}

/// The executable of a `DirectShim`/`SpawnEmbedded` bundle: `Contents/Info.plist`'s
/// `CFBundleExecutable` (the loader clone). A bundle without one (a test's hand-made bundle) gets
/// the first file of `Contents/MacOS` that is not a shared library, regular files before links,
/// in name order. Never the directory's first entry: a product shim's `Contents/MacOS` also holds
/// `ntdll.so` (a link to the runtime's), which APFS's hash order can list first
/// (contract-changes "WP-1.4" item 4).
pub fn bundle_executable(bundle: &Path) -> Result<PathBuf, CoreError> {
    let macos = bundle.join("Contents/MacOS");
    let info = bundle.join("Contents/Info.plist");
    if info.is_file() {
        let named = plist::Value::from_file(&info)
            .map_err(|e| CoreError::integrity(format!("{}: {e}", info.display())))?
            .as_dictionary()
            .and_then(|d| d.get("CFBundleExecutable"))
            .and_then(plist::Value::as_string)
            .map(str::to_owned);
        if let Some(name) = named {
            let exe = macos.join(&name);
            if name.contains('/') || !exe.is_file() {
                return Err(CoreError::not_found(format!(
                    "{}: CFBundleExecutable {name} is not a file in {}",
                    info.display(),
                    macos.display()
                )));
            }
            return Ok(exe);
        }
    }
    let is_library = |p: &Path| {
        p.extension()
            .is_some_and(|x| x == "so" || x == "dylib" || x.to_string_lossy().starts_with("so."))
    };
    let mut files: Vec<(bool, PathBuf)> = std::fs::read_dir(&macos)
        .map_err(|e| io_err("read", &macos, e))?
        .flatten()
        .map(|e| (e.file_type().is_ok_and(|t| t.is_symlink()), e.path()))
        .filter(|(_, p)| p.is_file() && !is_library(p))
        .collect();
    files.sort();
    files
        .into_iter()
        .next()
        .map(|(_, p)| p)
        .ok_or_else(|| CoreError::not_found(format!("no executable in {}", macos.display())))
}

fn open_log(path: &Path) -> Result<std::fs::File, CoreError> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| io_err("mkdir", p, e))?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| io_err("open", path, e))
}

/// A command for `exec`: cleared environment, `exec.env()` only, stdin `/dev/null`, stdout and
/// stderr appended to `log`, own process group.
fn command(exec: &GuardedExec, log: &Path) -> Result<Command, CoreError> {
    let out = open_log(log)?;
    let err = out.try_clone().map_err(|e| io_err("dup", log, e))?;
    let mut cmd = Command::new(exec.program().as_path());
    cmd.args(exec.args())
        .env_clear()
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .process_group(0);
    for kv in exec.env().to_envp() {
        if let Some((k, v)) = kv.split_once('=') {
            cmd.env(k, v);
        }
    }
    if let Some(cwd) = exec.cwd() {
        cmd.current_dir(cwd.as_path());
    }
    Ok(cmd)
}

fn reap_or_kill(child: &mut Child, within: Duration) {
    if let Ok(None) = proc::wait_deadline(child, within) {
        // wait_deadline already killed and reaped it.
    }
}

fn env_err(e: impl std::fmt::Display) -> CoreError {
    CoreError::invalid_input(e.to_string())
}

/// The pid of a wineserver already serving `pfx`: the fake server's state file, else the process
/// holding the record lock on Wine's `<server dir>/lock` (`F_GETLK`, which is how
/// `wineserver -k` finds the server it kills).
pub fn existing_server(pfx: &Path) -> Option<u32> {
    if let Some(s) = crate::fakewine::StateDir::new(pfx).live_server() {
        return Some(s.pid);
    }
    let lock = crate::leaks::server_dir(pfx)?.join("lock");
    record_lock_owner(&lock)
}

/// The pid holding a write lock on the first byte of `file`, if any (`fcntl(F_GETLK)`).
fn record_lock_owner(file: &Path) -> Option<u32> {
    use nix::fcntl::{FcntlArg, fcntl};
    use nix::libc;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(file)
        .ok()?;
    let mut fl = libc::flock {
        l_start: 0,
        l_len: 1,
        l_pid: 0,
        l_type: libc::F_WRLCK,
        l_whence: libc::c_short::try_from(libc::SEEK_SET).ok()?,
    };
    fcntl(&f, FcntlArg::F_GETLK(&mut fl)).ok()?;
    if fl.l_type == libc::F_UNLCK {
        return None;
    }
    u32::try_from(fl.l_pid)
        .ok()
        .filter(|p| *p > 0 && crate::locks::pid_alive(*p))
}

/// Runs `wineserver -k` for `prefix` with the environment `PrefixEnv` gives it (the runtime's
/// `wineserver`, cleared env, own process group, output appended to `log`), bounded by
/// `deadline`. Returns its exit code, or `None` when the deadline killed it. Blocking; used by
/// `wtm_it::WineCase::finish`, which runs it for every prefix a case registered.
pub fn kill_wineserver(
    runtime: &InstalledRuntime,
    prefix: &InstalledPrefix,
    session: &UserSession,
    log: &Path,
    deadline: Duration,
) -> Result<Option<i32>, CoreError> {
    let env = PrefixEnv::new(prefix, runtime, &runtime.requires).map_err(env_err)?;
    let full = env.compose(session, &EnvSet::new()).map_err(env_err)?;
    let exec = GuardedExec::new(runtime.wineserver.clone(), vec!["-k".into()], full, None)
        .map_err(env_err)?;
    let mut cmd = command(&exec, log)?;
    let mut child = cmd
        .spawn()
        .map_err(|e| CoreError::internal(format!("spawn {}: {e}", exec.program())))?;
    let status = proc::wait_deadline(&mut child, deadline)
        .map_err(|e| CoreError::internal(format!("wait for wineserver -k: {e}")))?;
    Ok(status.map(proc::exit_code))
}

impl DirectWineExec {
    /// A host whose [`DirectWineExec::register`] binds prefixes to `runtime`; tool and server
    /// logs go under `logs`. `PrefixProcesses::attach` binds a prefix to any runtime.
    pub fn new(
        runtime: InstalledRuntime,
        session: UserSession,
        logs: impl Into<PathBuf>,
    ) -> DirectWineExec {
        let mut exec = DirectWineExec::unbound(session, logs);
        exec.runtime = Some(runtime);
        exec
    }

    /// A host with no default runtime: prefixes are made known only with
    /// `PrefixProcesses::attach` (the core's dev wiring before the supervisor lands).
    pub fn unbound(session: UserSession, logs: impl Into<PathBuf>) -> DirectWineExec {
        DirectWineExec {
            runtime: None,
            session,
            logs: logs.into(),
            lock_policy: LockPolicy::FromEnv,
            opts: DirectOptions::default(),
            link: None,
            inner: Arc::new(Mutex::new(Inner::default())),
        }
    }

    /// Reports every prefix this host serves and every pid it spawns to `link` (a
    /// `wtm_it::WineCase`, so its sweep covers them).
    pub fn with_case_link(mut self, link: CaseLink) -> DirectWineExec {
        self.link = Some(link);
        self
    }

    pub fn with_lock(mut self, policy: LockPolicy) -> DirectWineExec {
        self.lock_policy = policy;
        self
    }

    pub fn with_options(mut self, opts: DirectOptions) -> DirectWineExec {
        self.opts = opts;
        self
    }

    /// The runtime [`DirectWineExec::register`] binds, if any.
    pub fn runtime(&self) -> Option<&InstalledRuntime> {
        self.runtime.as_ref()
    }

    /// Registers a prefix bound to this host's default runtime and returns its handle (nothing
    /// starts). `PrefixProcesses::attach` is the same for any runtime.
    pub fn register(&self, prefix: InstalledPrefix) -> Result<PrefixHandle, CoreError> {
        let runtime = self.runtime.clone().ok_or_else(|| {
            CoreError::invalid_input("this DirectWineExec has no default runtime; use attach")
        })?;
        self.bind(prefix, runtime)
    }

    fn bind(
        &self,
        prefix: InstalledPrefix,
        runtime: InstalledRuntime,
    ) -> Result<PrefixHandle, CoreError> {
        let env = PrefixEnv::new(&prefix, &runtime, &runtime.requires).map_err(env_err)?;
        let handle = PrefixHandle::new(&prefix, env.clone()).map_err(env_err)?;
        if let Some(link) = &self.link {
            link.add_prefix(LinkedPrefix {
                prefix: prefix.clone(),
                runtime: runtime.clone(),
                session: self.session.clone(),
            });
        }
        lock(&self.inner).prefixes.insert(
            prefix.meta.id.clone(),
            Registered {
                prefix,
                runtime,
                env,
            },
        );
        Ok(handle)
    }

    /// The handle of a registered prefix.
    pub fn handle(&self, id: &PrefixId) -> Result<PrefixHandle, CoreError> {
        let st = lock(&self.inner);
        let r = st
            .prefixes
            .get(id)
            .ok_or_else(|| CoreError::not_found(format!("no prefix {id}")))?;
        PrefixHandle::new(&r.prefix, r.env.clone()).map_err(env_err)
    }

    fn registered_env(&self, id: &PrefixId) -> Result<(InstalledPrefix, PrefixEnv), CoreError> {
        let st = lock(&self.inner);
        let r = st
            .prefixes
            .get(id)
            .ok_or_else(|| CoreError::not_found(format!("no prefix {id}")))?;
        Ok((r.prefix.clone(), r.env.clone()))
    }

    /// The runtime a registered prefix is bound to.
    fn runtime_of(&self, id: &PrefixId) -> Result<InstalledRuntime, CoreError> {
        lock(&self.inner)
            .prefixes
            .get(id)
            .map(|r| r.runtime.clone())
            .ok_or_else(|| CoreError::not_found(format!("no prefix {id}")))
    }

    /// `<runtime>/bin/wine` for a registered prefix.
    fn wine(&self, id: &PrefixId) -> Result<UnixPath, CoreError> {
        let rt = self.runtime_of(id)?;
        fixtures::unix_path(&rt.bin_dir().as_path().join("wine"))
    }

    fn next_log(&self, label: &str) -> PathBuf {
        let mut st = lock(&self.inner);
        st.log_seq += 1;
        let safe: String = label
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        self.logs.join(format!(
            "{:04}-{}-{safe}.log",
            st.log_seq,
            std::process::id()
        ))
    }

    fn lock_path(&self) -> Result<Option<LockPath>, CoreError> {
        let host = SystemHost::new();
        match &self.lock_policy {
            LockPolicy::None => Ok(None),
            LockPolicy::At(p) => LockPath::new("wine", p.clone())
                .map(Some)
                .map_err(|e| CoreError::invalid_input(e.to_string())),
            LockPolicy::FromEnv => match std::env::var_os(LockKind::Wine.path_env()) {
                Some(v) if !v.is_empty() => LockPath::for_kind(LockKind::Wine, &host)
                    .map(Some)
                    .map_err(|e| CoreError::invalid_input(e.to_string())),
                _ => Ok(None),
            },
        }
    }

    /// Takes the dev Wine lock (once) before the first Wine process.
    async fn ensure_lock(&self) -> Result<(), CoreError> {
        if lock(&self.inner).lock.is_some() {
            return Ok(());
        }
        let Some(path) = self.lock_path()? else {
            return Ok(());
        };
        let guard = tokio::task::spawn_blocking(move || {
            let opts = AcquireOptions {
                cmd: format!("wtm-testkit DirectWineExec (pid {})", std::process::id()),
                ..AcquireOptions::default()
            };
            locks::acquire_or_join(&path, &opts, &SystemHost::new(), &mut |w| {
                eprintln!(
                    "DirectWineExec: waiting for {} (held by {})",
                    w.lock.dir().display(),
                    w.owner
                        .map(|o| o.to_string())
                        .unwrap_or_else(|| "an unknown holder".into())
                );
            })
        })
        .await
        .map_err(|e| CoreError::internal(format!("lock task: {e}")))?
        .map_err(|e| CoreError::busy(e.to_string()))?;
        // R27: a free (or reclaimed) lock does not prove a quiet machine; the outermost holder
        // checks, a re-entrant one leaves that to it.
        let guard = if guard.is_reentrant() {
            guard
        } else {
            let wait = self.opts.quiet_wait;
            tokio::task::spawn_blocking(move || {
                let quiet = crate::leaks::wine_lock_scope(guard.path())
                    .map_or(Ok(()), |scope| crate::leaks::quiet_under(&scope, wait));
                match quiet {
                    Ok(()) => Ok(guard),
                    Err(why) => {
                        let _ = guard.release();
                        Err(CoreError::busy(format!(
                            "{why}; released the Wine lock again"
                        )))
                    }
                }
            })
            .await
            .map_err(|e| CoreError::internal(format!("quiet-check task: {e}")))??
        };
        let mut st = lock(&self.inner);
        if st.lock.is_none() {
            st.lock = Some(guard);
        }
        Ok(())
    }

    /// Whether the dev Wine lock is held by this host.
    pub fn holds_lock(&self) -> bool {
        lock(&self.inner).lock.is_some()
    }

    /// `run_tool` with extra environment (e.g. `WINEDLLOVERRIDES` with `mscoree,mshtml=d` for a
    /// template's `wineboot -i`, §9.1). `extra` may not change the prefix-locked keys.
    pub async fn run_tool_with_env(
        &self,
        prefix: &PrefixHandle,
        tool: WineTool,
        deadline: Duration,
        extra: &EnvSet,
    ) -> Result<ToolOutput, CoreError> {
        let (_, env) = self.registered_env(prefix.id())?;
        if &env != prefix.env() {
            return Err(CoreError::invalid_input(format!(
                "handle for {} does not match its environment",
                prefix.id()
            )));
        }
        let mut full = env.compose(&self.session, extra).map_err(env_err)?;
        let (program, args) = match &tool {
            WineTool::Winetricks(verbs) => {
                let script = self.opts.winetricks.clone().ok_or_else(|| {
                    CoreError::unsupported("winetricks: no pinned winetricks script configured")
                })?;
                full.set("WINE", self.wine(prefix.id())?.as_str(), EnvSource::Plan)
                    .map_err(env_err)?;
                let mut a = vec!["-q".to_owned()];
                a.extend(verbs.iter().cloned());
                (fixtures::unix_path(&script)?, a)
            }
            other => (self.wine(prefix.id())?, other.argv()),
        };
        let exec = GuardedExec::new(program, args, full, None).map_err(env_err)?;
        self.ensure_lock().await?;
        lock(&self.inner).touched.insert(prefix.id().clone());
        let log = self.next_log(&tool.label());
        let mut cmd = command(&exec, &log)?;
        let started = Instant::now();
        let r = tokio::task::spawn_blocking(
            move || -> std::io::Result<Option<std::process::ExitStatus>> {
                let mut child = cmd.spawn()?;
                proc::wait_deadline(&mut child, deadline)
            },
        )
        .await
        .map_err(|e| CoreError::internal(format!("tool task: {e}")))?
        .map_err(|e| CoreError::internal(format!("spawn {}: {e}", exec.program())))?;
        let elapsed = Millis::from(started.elapsed());
        let log = fixtures::unix_path(&log)?;
        Ok(match r {
            Some(status) => ToolOutput {
                code: proc::exit_code(status),
                log,
                elapsed,
                timed_out: false,
            },
            None => ToolOutput {
                code: -1,
                log,
                elapsed,
                timed_out: true,
            },
        })
    }

    fn server_running(&self, id: &PrefixId) -> Option<ProcRef> {
        let mut st = lock(&self.inner);
        let pfx = st
            .prefixes
            .get(id)
            .map(|r| r.prefix.pfx.as_path().to_path_buf());
        let alive = match st.servers.get_mut(id) {
            Some(ServerChild { child: Some(c), .. }) => matches!(c.try_wait(), Ok(None)),
            Some(s) => pfx.as_deref().and_then(existing_server) == Some(s.pid),
            None => false,
        };
        if !alive {
            st.servers.remove(id);
            return None;
        }
        st.servers.get(id).map(|s| ProcRef {
            pid: i32::try_from(s.pid).unwrap_or(0),
            start_time: s.start_time,
        })
    }

    /// Records a wineserver this host did not start as the prefix's server.
    fn adopt_server(&self, id: &PrefixId, pid: u32) -> ProcRef {
        let start_time = proc::now_micros();
        let mut st = lock(&self.inner);
        st.touched.insert(id.clone());
        st.servers.insert(
            id.clone(),
            ServerChild {
                child: None,
                pid,
                start_time,
            },
        );
        ProcRef {
            pid: i32::try_from(pid).unwrap_or(0),
            start_time,
        }
    }

    async fn start_server(&self, id: &PrefixId, linger: Linger) -> Result<ProcRef, CoreError> {
        if let Some(r) = self.server_running(id) {
            return Ok(r);
        }
        let (prefix, env) = self.registered_env(id)?;
        let runtime = self.runtime_of(id)?;
        let full = env
            .compose(&self.session, &EnvSet::new())
            .map_err(env_err)?;
        let exec = GuardedExec::new(
            runtime.wineserver.clone(),
            vec!["-f".into(), linger.arg()],
            full,
            None,
        )
        .map_err(env_err)?;
        self.ensure_lock().await?;
        let pfx = prefix.pfx.as_path().to_path_buf();
        // A server already serves the prefix (bin/wine started it for a tool and it lingers):
        // adopt it; a second `wineserver -f` would exit at once with status 2.
        if let Some(other) = existing_server(&pfx) {
            return Ok(self.adopt_server(id, other));
        }
        let log = self.logs.join(format!("wineserver-{id}.log"));
        let before = std::fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
        let mut cmd = command(&exec, &log)?;
        let child = cmd
            .spawn()
            .map_err(|e| CoreError::internal(format!("spawn {}: {e}", exec.program())))?;
        let pid = child.id();
        let start_time = proc::now_micros();
        {
            let mut st = lock(&self.inner);
            st.touched.insert(id.clone());
            st.servers.insert(
                id.clone(),
                ServerChild {
                    child: Some(child),
                    pid,
                    start_time,
                },
            );
        }
        // Ready: the msync banner, the server socket with the server lock held by our pid, the
        // fake server's state file, or simply still alive after a short grace.
        let socket = crate::leaks::server_dir(&pfx).map(|d| d.join("socket"));
        let fake = crate::fakewine::StateDir::new(&pfx);
        let msync = env.sync() == SyncMode::Msync;
        let start = Instant::now();
        loop {
            if self.server_running(id).is_none() {
                // Lost a race with a server that started meanwhile: ours exits with status 2.
                if let Some(other) = existing_server(&pfx).filter(|p| *p != pid) {
                    return Ok(self.adopt_server(id, other));
                }
                let tail = std::fs::read_to_string(&log).unwrap_or_default();
                return Err(CoreError::internal(format!(
                    "the wineserver for {id} exited at start: {}",
                    tail.lines().last().unwrap_or("")
                )));
            }
            let banner = std::fs::read(&log)
                .map(|b| {
                    String::from_utf8_lossy(&b[usize::try_from(before).unwrap_or(0).min(b.len())..])
                        .contains(crate::script::MSYNC_BANNER)
                })
                .unwrap_or(false);
            let socket_up =
                socket.as_ref().is_some_and(|s| s.exists()) && existing_server(&pfx) == Some(pid);
            let fake_up = fake.live_server().is_some_and(|s| s.pid == pid);
            if banner
                || socket_up
                || fake_up
                || (!msync && start.elapsed() >= Duration::from_millis(300))
            {
                break;
            }
            if start.elapsed() >= self.opts.server_start {
                return Err(CoreError::timeout(format!(
                    "the wineserver for {id} did not come up within {:?}",
                    self.opts.server_start
                )));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(ProcRef {
            pid: i32::try_from(pid).unwrap_or(0),
            start_time,
        })
    }

    /// Runs `wineserver -k` for a prefix (bounded) and reaps its server child.
    async fn kill_server(&self, id: &PrefixId) -> Result<(), CoreError> {
        let (_, env) = self.registered_env(id)?;
        let runtime = self.runtime_of(id)?;
        let full = env
            .compose(&self.session, &EnvSet::new())
            .map_err(env_err)?;
        let exec = GuardedExec::new(runtime.wineserver.clone(), vec!["-k".into()], full, None)
            .map_err(env_err)?;
        let log = self.logs.join(format!("wineserver-{id}.log"));
        let mut cmd = command(&exec, &log)?;
        let deadline = self.opts.kill_deadline;
        let server = lock(&self.inner).servers.remove(id);
        tokio::task::spawn_blocking(move || {
            if let Ok(mut c) = cmd.spawn() {
                let _ = proc::wait_deadline(&mut c, deadline);
            }
            if let Some(c) = server.and_then(|s| s.child).as_mut() {
                reap_or_kill(c, Duration::from_secs(5));
            }
        })
        .await
        .map_err(|e| CoreError::internal(format!("wineserver -k task: {e}")))?;
        Ok(())
    }

    /// Reaps exited children; returns how many spawned processes are still running in `prefix`.
    pub fn live_processes(&self, prefix: &PrefixId) -> usize {
        let mut st = lock(&self.inner);
        st.procs
            .retain_mut(|p| matches!(p.child.try_wait(), Ok(None)));
        st.procs.iter().filter(|p| &p.prefix == prefix).count()
    }

    /// Whether a spawned process is still running (reaping it if it exited).
    pub fn is_running(&self, pid: i32) -> bool {
        let mut st = lock(&self.inner);
        st.procs
            .retain_mut(|p| matches!(p.child.try_wait(), Ok(None)));
        st.procs
            .iter()
            .any(|p| i32::try_from(p.child.id()).ok() == Some(pid))
    }

    /// The pids of the processes it started that are still running.
    pub fn spawned_pids(&self) -> Vec<u32> {
        let mut st = lock(&self.inner);
        st.procs
            .retain_mut(|p| matches!(p.child.try_wait(), Ok(None)));
        st.procs.iter().map(|p| p.child.id()).collect()
    }

    fn kill_procs(&self, select: &dyn Fn(&Spawned) -> bool, sig: Signal) -> Vec<Child> {
        let mut st = lock(&self.inner);
        let mut taken = Vec::new();
        let mut keep = Vec::new();
        for p in st.procs.drain(..) {
            if select(&p) {
                proc::kill_tree(p.child.id(), sig);
                taken.push(p.child);
            } else {
                keep.push(p);
            }
        }
        st.procs = keep;
        taken
    }

    /// Ends everything this host started: kills its processes, runs `wineserver -k` in every
    /// prefix it touched, sweeps those prefixes (killing what is left), then releases the dev Wine
    /// lock. Returns what the sweep found; an `Err` means something leaked (and was killed).
    pub async fn drain(&self) -> Result<LeakReport, CoreError> {
        let children = self.kill_procs(&|_| true, Signal::SIGKILL);
        tokio::task::spawn_blocking(move || {
            for mut c in children {
                reap_or_kill(&mut c, Duration::from_secs(5));
            }
        })
        .await
        .map_err(|e| CoreError::internal(format!("reap task: {e}")))?;
        let touched: Vec<PrefixId> = lock(&self.inner).touched.iter().cloned().collect();
        let mut sweep = LeakSweep::new();
        for id in &touched {
            self.kill_server(id).await?;
            if let Ok((prefix, _)) = self.registered_env(id) {
                sweep = sweep.prefix(prefix.pfx.as_path());
            }
        }
        let settle = self.opts.drain_settle;
        let (report, survivors) =
            tokio::task::spawn_blocking(move || -> Result<(LeakReport, LeakReport), String> {
                let r = sweep.settle(settle).map_err(|e| e.to_string())?;
                if r.is_clean() {
                    return Ok((r, LeakReport::default()));
                }
                let left = sweep.kill_and_confirm(&r).map_err(|e| e.to_string())?;
                Ok((r, left))
            })
            .await
            .map_err(|e| CoreError::internal(format!("sweep task: {e}")))?
            .map_err(CoreError::internal)?;
        let kept = {
            let mut st = lock(&self.inner);
            st.touched.clear();
            match st.lock.take() {
                // §19: the lock goes only once the sweep has passed (leaks killed and gone).
                Some(g) if survivors.is_clean() => {
                    let _ = g.release();
                    None
                }
                Some(g) => Some(kept_note(g)),
                None => None,
            }
        };
        if report.is_clean() {
            Ok(report)
        } else if survivors.is_clean() {
            Err(CoreError::internal(format!(
                "leak sweep: {report} (killed; all gone)"
            )))
        } else {
            Err(CoreError::internal(format!(
                "leak sweep: {report}; still alive after SIGKILL: {survivors}{}",
                kept.map(|note| format!("; {note}")).unwrap_or_default()
            )))
        }
    }

    fn select(&self, prefix: &PrefixId, target: &StopTarget) -> Result<Selector, CoreError> {
        let id = prefix.clone();
        Ok(match target {
            // It starts no sessions (no LaunchModelDriver), so it knows none.
            StopTarget::Session { session } => {
                return Err(CoreError::not_found(format!(
                    "no session {session} (DirectWineExec starts no sessions; stop GameClass or All)"
                )));
            }
            StopTarget::GameClass => {
                Box::new(move |p: &Spawned| p.prefix == id && p.class == ProcClass::Game)
            }
            StopTarget::All => Box::new(move |p: &Spawned| p.prefix == id),
        })
    }
}

impl Drop for DirectWineExec {
    fn drop(&mut self) {
        // Best effort: never leave a Wine tree behind a dropped host. `drain()` is the checked path.
        // Like `drain()`, the lock goes only after a sweep of the touched prefixes is clean (leaks
        // killed and confirmed gone); otherwise it is kept and turns stale when this process exits.
        let mut st = lock(&self.inner);
        for p in st.procs.iter_mut() {
            proc::kill_tree(p.child.id(), Signal::SIGKILL);
            let _ = proc::wait_deadline(&mut p.child, Duration::from_secs(2));
        }
        st.procs.clear();
        let touched: Vec<PrefixId> = std::mem::take(&mut st.touched).into_iter().collect();
        let any_touched = !touched.is_empty();
        let mut sweep = LeakSweep::new();
        for id in &touched {
            if let Some(r) = st.prefixes.get(id) {
                sweep = sweep.prefix(r.prefix.pfx.as_path());
            }
        }
        for id in touched {
            if let Some(r) = st.prefixes.get(&id)
                && let Ok(env) = r.env.compose(&self.session, &EnvSet::new())
                && let Ok(exec) =
                    GuardedExec::new(r.runtime.wineserver.clone(), vec!["-k".into()], env, None)
            {
                let log = self.logs.join(format!("wineserver-{id}.log"));
                if let Ok(mut cmd) = command(&exec, &log)
                    && let Ok(mut c) = cmd.spawn()
                {
                    let _ = proc::wait_deadline(&mut c, Duration::from_secs(10));
                }
            }
            if let Some(c) = st.servers.remove(&id).and_then(|s| s.child).as_mut() {
                let _ = proc::wait_deadline(c, Duration::from_secs(2));
            }
        }
        let Some(guard) = st.lock.take() else {
            return;
        };
        if !any_touched || sweep_clean(&sweep, self.opts.drain_settle) {
            let _ = guard.release();
        } else {
            eprintln!(
                "DirectWineExec dropped with Wine processes it could not end; {}",
                kept_note(guard)
            );
        }
    }
}

/// Keeps `g` (processes outlived SIGKILL) and says who now holds the lock: this process (until
/// it exits), the in-process case it joined (which keeps it too), or an outer holder named by
/// `WINTOMAC_DEV_WINE_LOCK_HELD` (which must not release it while these live).
fn kept_note(g: LockGuard) -> String {
    let joined = g.is_joined();
    let reentrant = g.is_reentrant();
    let dir = g.keep();
    if joined {
        format!(
            "the case holding the Wine lock {} keeps it (it turns stale when this process exits)",
            dir.display()
        )
    } else if reentrant {
        format!(
            "the Wine lock {} belongs to an outer holder (WINTOMAC_DEV_WINE_LOCK_HELD), which must \
             not release it while these live",
            dir.display()
        )
    } else {
        format!(
            "the Wine lock {} stays held until this process exits",
            dir.display()
        )
    }
}

/// The blocking sweep `Drop` runs: settle for `within`, kill what is left and confirm it is gone.
/// `false` when something survived SIGKILL or the sweep itself failed (then nobody can say the
/// prefixes are empty, so the lock must stay).
fn sweep_clean(sweep: &LeakSweep, within: Duration) -> bool {
    match sweep.settle(within) {
        Ok(r) if r.is_clean() => true,
        Ok(r) => sweep.kill_and_confirm(&r).is_ok_and(|left| left.is_clean()),
        Err(_) => false,
    }
}

#[async_trait]
impl WineExec for DirectWineExec {
    async fn run_tool(
        &self,
        prefix: &PrefixHandle,
        tool: WineTool,
        deadline: Duration,
    ) -> Result<ToolOutput, CoreError> {
        self.run_tool_with_env(prefix, tool, deadline, &EnvSet::new())
            .await
    }
}

#[async_trait]
impl PrefixProcesses for DirectWineExec {
    async fn attach(
        &self,
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
    ) -> Result<PrefixHandle, CoreError> {
        self.bind(prefix.clone(), runtime.clone())
    }

    async fn ensure_server(
        &self,
        prefix: &PrefixId,
        linger: Linger,
    ) -> Result<PrefixHandle, CoreError> {
        let handle = self.handle(prefix)?;
        self.start_server(prefix, linger).await?;
        Ok(handle)
    }

    async fn spawn(&self, spec: ProcessSpec, io: &SessionIo) -> Result<StartedProcess, CoreError> {
        if io.cancel.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        let (_, env) = self.registered_env(&spec.prefix)?;
        let full = env
            .compose(&self.session, &spec.extra_env)
            .map_err(env_err)?;
        if spec.ready == ReadyProbe::Window {
            return Err(CoreError::unsupported(
                "the Window ready probe needs CGWindowList (wtm-sys, WP-1.4); use LogLine",
            ));
        }
        let (program, mut args) = match &spec.launch_model {
            LaunchModel::Plain => (self.wine(&spec.prefix)?, Vec::new()),
            LaunchModel::DirectShim { bundle } | LaunchModel::SpawnEmbedded { bundle } => {
                let exe = bundle_executable(bundle.as_path())?;
                (fixtures::unix_path(&exe)?, Vec::new())
            }
            other => {
                return Err(CoreError::unsupported(format!(
                    "DirectWineExec cannot start launch model {}",
                    other.key()
                )));
            }
        };
        args.push(spec.program.exe.as_str().to_owned());
        args.extend(spec.program.args.iter().cloned());
        let exec =
            GuardedExec::new(program, args, full, spec.program.cwd.clone()).map_err(env_err)?;
        let server = self.start_server(&spec.prefix, Linger::GAME).await?;
        let log = spec.log.as_path().to_path_buf();
        let mut cmd = command(&exec, &log)?;
        let child = cmd
            .spawn()
            .map_err(|e| CoreError::internal(format!("spawn {}: {e}", exec.program())))?;
        let pid = child.id();
        let start_time = proc::now_micros();
        if let Some(link) = &self.link {
            link.add_pid(pid);
        }
        {
            let mut st = lock(&self.inner);
            st.touched.insert(spec.prefix.clone());
            st.procs.push(Spawned {
                child,
                prefix: spec.prefix.clone(),
                program: spec.program.exe.file_name().to_owned(),
                class: spec.class,
            });
        }
        let pid_i = i32::try_from(pid).unwrap_or(0);
        let deadline = spec.ready_deadline.as_duration();
        let started = Instant::now();
        let mut next_reg = Instant::now();
        let fail = |this: &DirectWineExec| {
            let taken = this.kill_procs(&|p| p.child.id() == pid, Signal::SIGKILL);
            for mut c in taken {
                reap_or_kill(&mut c, Duration::from_secs(5));
            }
        };
        loop {
            let ready = match &spec.ready {
                ReadyProbe::None | ReadyProbe::Window => true,
                ReadyProbe::LogLine { contains } => std::fs::read(&log)
                    .is_ok_and(|b| String::from_utf8_lossy(&b).contains(contains.as_str())),
                ReadyProbe::Registry { check } if Instant::now() >= next_reg => {
                    next_reg = Instant::now() + Duration::from_millis(500);
                    let handle = self.handle(&spec.prefix)?;
                    let query = WineTool::Reg(RegCmd::Query {
                        hive: check.hive,
                        key: check.key.clone(),
                        value: Some(check.value.clone()),
                    });
                    match self.run_tool(&handle, query, Duration::from_secs(30)).await {
                        Ok(out) if !out.timed_out => {
                            let text =
                                std::fs::read_to_string(out.log.as_path()).unwrap_or_default();
                            check_value(
                                parse_query_value(&text, &check.value).as_ref(),
                                &check.expect,
                            )
                        }
                        _ => false,
                    }
                }
                ReadyProbe::Registry { .. } => false,
            };
            if ready {
                break;
            }
            let exited = {
                let mut st = lock(&self.inner);
                st.procs
                    .iter_mut()
                    .find(|p| p.child.id() == pid)
                    .map(|p| p.child.try_wait())
            };
            match exited {
                Some(Ok(Some(status))) => {
                    return Err(CoreError::internal(format!(
                        "{} exited before it was ready (code {})",
                        spec.program.exe,
                        proc::exit_code(status)
                    )));
                }
                None => {
                    return Err(CoreError::internal(format!(
                        "{} vanished",
                        spec.program.exe
                    )));
                }
                _ => {}
            }
            if started.elapsed() >= deadline {
                fail(self);
                return Err(CoreError::timeout(format!(
                    "{} was not ready within {} ms",
                    spec.program.exe, spec.ready_deadline.0
                )));
            }
            tokio::select! {
                () = io.cancel.cancelled() => {
                    fail(self);
                    return Err(CoreError::cancelled());
                }
                () = tokio::time::sleep(Duration::from_millis(25)) => {}
            }
        }
        Ok(StartedProcess {
            pid: pid_i,
            pgid: pid_i,
            start_time,
            wineserver: server,
            log: spec.log,
        })
    }

    async fn reg_import(&self, prefix: &PrefixId, ops: &[PrefixOp]) -> Result<(), CoreError> {
        let regs = registry::registry_ops(ops).map_err(|op| {
            CoreError::invalid_input(format!("reg_import takes registry ops only, got {op:?}"))
        })?;
        let handle = self.ensure_server(prefix, Linger::GAME).await?;
        let name = format!(
            "wintomac-{}-{}.reg",
            std::process::id(),
            lock(&self.inner).log_seq
        );
        let temp = handle.pfx().as_path().join("drive_c/windows/temp");
        std::fs::create_dir_all(&temp).map_err(|e| io_err("mkdir", &temp, e))?;
        let file = temp.join(&name);
        std::fs::write(&file, render_reg_file(&regs)).map_err(|e| io_err("write", &file, e))?;
        let dos = DosPath::new(format!("C:\\windows\\temp\\{name}")).map_err(env_err)?;
        let out = self
            .run_tool(
                &handle,
                WineTool::Reg(RegCmd::Import { file: dos }),
                Duration::from_secs(60),
            )
            .await;
        let _ = std::fs::remove_file(&file);
        let out = out?;
        if out.timed_out || out.code != 0 {
            let tail = std::fs::read_to_string(out.log.as_path()).unwrap_or_default();
            return Err(CoreError::internal(format!(
                "reg import failed (code {}, timed out {}): {}",
                out.code,
                out.timed_out,
                tail.trim()
            )));
        }
        Ok(())
    }

    async fn stop(
        &self,
        prefix: &PrefixId,
        target: StopTarget,
        mode: StopMode,
    ) -> Result<(), CoreError> {
        self.handle(prefix)?;
        let select = self.select(prefix, &target)?;
        match mode {
            StopMode::Graceful => {
                let names: BTreeSet<String> = {
                    let st = lock(&self.inner);
                    st.procs
                        .iter()
                        .filter(|p| select(p))
                        .map(|p| p.program.clone())
                        .collect()
                };
                if names.is_empty() {
                    return Ok(());
                }
                let handle = self.handle(prefix)?;
                for n in names {
                    let _ = self
                        .run_tool(&handle, WineTool::Taskkill(n), self.opts.graceful)
                        .await;
                }
                let start = Instant::now();
                while start.elapsed() < self.opts.graceful {
                    let left = {
                        let mut st = lock(&self.inner);
                        st.procs
                            .retain_mut(|p| matches!(p.child.try_wait(), Ok(None)));
                        st.procs.iter().filter(|p| select(p)).count()
                    };
                    if left == 0 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            StopMode::Terminate => {
                let taken = self.kill_procs(&*select, Signal::SIGTERM);
                let grace = self.opts.terminate;
                tokio::task::spawn_blocking(move || {
                    for mut c in taken {
                        reap_or_kill(&mut c, grace);
                    }
                })
                .await
                .map_err(|e| CoreError::internal(format!("reap task: {e}")))?;
            }
            StopMode::Kill => {
                let taken = self.kill_procs(&*select, Signal::SIGKILL);
                tokio::task::spawn_blocking(move || {
                    for mut c in taken {
                        reap_or_kill(&mut c, Duration::from_secs(5));
                    }
                })
                .await
                .map_err(|e| CoreError::internal(format!("reap task: {e}")))?;
                if target == StopTarget::All {
                    self.kill_server(prefix).await?;
                }
            }
        }
        Ok(())
    }
}
