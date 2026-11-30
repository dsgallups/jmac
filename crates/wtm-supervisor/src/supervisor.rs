//! The [`Supervisor`]: one PrefixHost per prefix with live processes, and the model traits on top
//! (`WineExec`, `PrefixProcesses`, `LaunchModelDriver`; ARCHITECTURE §7.2).
//!
//! - **PrefixHost.** The only component that spawns into its prefix, so every process gets the
//!   same `PrefixEnv` (the msync invariant holds by construction). Its mailbox ops (`Ensure`,
//!   `RunTool`, `Spawn`, `Reconcile`/`reg_import`) are serialised through a FIFO async lock (tokio's
//!   mutex is fair), which orders prefix mutations exactly as a mailbox would. Stop rungs and the
//!   `taskkill` of the graceful rung bypass it: a stop never waits behind a 120 s tool.
//! - **Explicit server.** Before the first client the host runs `<runtime>/bin/wineserver -f
//!   -p<linger>` with the prefix's env, which gives it the server's pid and stderr (the `msync:
//!   up and running.` banner). A server already serving the prefix is adopted (found as
//!   `wineserver -k` finds it: the owner of `<server dir>/lock`).
//! - **Monitor.** One task reaps children every 100 ms, notices a wineserver that exits (normally
//!   after its linger, or dying under live clients: the server-death sweep, §7.5), runs the
//!   log-cap watchdog (§7.7) and gives the dev Wine lock back once everything is idle and a sweep
//!   came back clean (§7.2): at once after an end it saw itself, and otherwise once nothing of
//!   ours has run for `Timings::lock_idle_grace` while the lock is held with no op in flight
//!   (`lock.rs`, fix/m3-small).
//! - **Host claims.** Each host publishes what it holds (its live processes, their groups, its
//!   server) as a `journal::HostClaim`, before an op's first spawn and whenever that set changes
//!   (the monitor compares each tick and writes only a change), and removes it once idle. That is
//!   how `doctor` tells a non-session host's processes (the Steam client, a template build) from
//!   leaks (§18).
//! - **Displays.** Each server's display topology is read before it is spawned and kept with it
//!   (`displays.rs`); the monitor reads it again every second while a server is tracked, for the
//!   server's history and one log line per change. Nothing here ends a server for it.

use crate::config::SupervisorConfig;
use crate::displays::{DisplaySource, DisplayTopology, ServerDisplayRecords, SystemDisplays};
use crate::journal::{FileJournal, HostClaim, HostClaims, Owner};
use crate::lock::{DevLock, OpGuard};
use crate::logcap::LogCaps;
use crate::os::{ChildProcess, Exit, Os, Sig, SpawnRequest, SystemOs, same_start};
use crate::procs::{Attributed, PrefixScope, Reason, Snapshot, file_name};
use crate::regfile;
use crate::session::SessionCtl;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};
use wtm_model::*;

/// A process a host started (or adopted at re-adoption).
pub(crate) struct Tracked {
    pub pid: i32,
    pub pgid: i32,
    pub start_time: u64,
    pub class: ProcClass,
    /// The Windows program's file name (`taskkill /im`).
    pub program: String,
    pub session: Option<SessionId>,
    pub child: Option<Box<dyn ChildProcess>>,
    /// `Some` once gone; the inner `None` when the status is unknown (not our child).
    pub exit: Option<Option<Exit>>,
    pub log: PathBuf,
}

impl Tracked {
    pub fn live(&self) -> bool {
        self.exit.is_none()
    }
}

/// The prefix's wineserver.
pub(crate) struct Server {
    pub pid: i32,
    pub start_time: u64,
    pub child: Option<Box<dyn ChildProcess>>,
    pub linger: Linger,
    /// The displays read before it was spawned, or at its adoption without a record
    /// (`displays.rs`); `None` when they could not be read.
    pub at_start: Option<DisplayTopology>,
    /// The other topologies read while it lived.
    pub seen: Vec<DisplayTopology>,
}

#[derive(Default)]
pub(crate) struct HostState {
    pub server: Option<Server>,
    pub procs: Vec<Tracked>,
    /// Shim bundles launched in this prefix (sweep attribution by executable).
    pub shims: Vec<PathBuf>,
    /// A Wine process ran here since the lock was last released (swept before release).
    pub touched: bool,
    /// The wineserver died while clients lived (§7.5 "Server death").
    pub server_died: bool,
    /// A planned kill (`wineserver -k`, the Kill rung) is under way: the server's exit is not a
    /// death.
    pub killing: bool,
    /// The host claim on disk (`None`: none written, or removed).
    pub claim: Option<HostClaim>,
}

/// One prefix's host.
pub(crate) struct Host {
    pub id: PrefixId,
    pub prefix: InstalledPrefix,
    pub runtime: InstalledRuntime,
    pub env: PrefixEnv,
    pub server_dir: Option<PathBuf>,
    /// The mailbox: ops run one at a time, in arrival order.
    pub ops: tokio::sync::Mutex<()>,
    pub st: Mutex<HostState>,
    /// The log-cap watchdog (a child's log is released when it exits).
    pub caps: Arc<LogCaps>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Host {
    pub fn state(&self) -> MutexGuard<'_, HostState> {
        lock(&self.st)
    }

    /// Reaps exited children (and notices gone non-children); returns whether something changed.
    pub fn reap(&self, os: &dyn Os) -> bool {
        let mut gone = Vec::new();
        {
            let mut st = self.state();
            for p in st.procs.iter_mut().filter(|p| p.live()) {
                let exited = match p.child.as_mut() {
                    Some(c) => match c.try_wait() {
                        Ok(Some(e)) => Some(Some(e)),
                        _ => None,
                    },
                    None => (!os.alive(p.pid)).then_some(None),
                };
                if let Some(e) = exited {
                    p.exit = Some(e);
                    gone.push(p.log.clone());
                }
            }
        }
        for l in &gone {
            if !l.as_os_str().is_empty() {
                self.caps.unwatch(l);
            }
        }
        !gone.is_empty()
    }

    /// The leader's exit, if it is gone.
    pub fn exit_of(&self, pid: i32) -> Option<Option<Exit>> {
        self.state()
            .procs
            .iter()
            .find(|p| p.pid == pid)
            .and_then(|p| p.exit)
    }

    pub fn live_pids(&self, select: &dyn Fn(&Tracked) -> bool) -> Vec<(i32, i32, u64)> {
        self.state()
            .procs
            .iter()
            .filter(|p| p.live() && select(p))
            .map(|p| (p.pid, p.pgid, p.start_time))
            .collect()
    }

    pub fn any_live(&self) -> bool {
        self.state().procs.iter().any(Tracked::live)
    }

    /// The sweep's view of this prefix.
    pub fn scope(&self) -> PrefixScope {
        let st = self.state();
        let mut s =
            PrefixScope::new(self.prefix.pfx.as_path()).with_runtime(self.runtime.root.as_path());
        for b in &st.shims {
            s = s.with_shim(b);
        }
        for p in &st.procs {
            s.record(p.pid, p.start_time);
        }
        if let Some(sv) = &st.server {
            s.record(sv.pid, sv.start_time);
        }
        s
    }
}

pub(crate) struct Inner {
    pub cfg: SupervisorConfig,
    pub os: Arc<dyn Os>,
    pub hosts: Mutex<BTreeMap<PrefixId, Arc<Host>>>,
    pub sessions: Mutex<BTreeMap<SessionId, Arc<SessionCtl>>>,
    /// Sessions that ended and that `session::finish` has dropped from `sessions` but not yet
    /// journaled `Exited` (the dev Wine lock goes in between, after a sweep of up to 2 s). Their
    /// processes are gone, so a stop of one has nothing left to do (`session::stop`); without
    /// this, their live journal row read as a session nobody watches.
    pub finishing: Mutex<BTreeSet<SessionId>>,
    pub journal: FileJournal,
    /// Beside the journal (`journal/hosts`).
    pub host_claims: HostClaims,
    /// Stale claims (owner and processes gone) were pruned, once per supervisor.
    claims_pruned: AtomicBool,
    /// Where the display topology is read (`displays.rs`).
    pub(crate) displays: Arc<dyn DisplaySource>,
    /// Beside the journal (`journal/servers`).
    pub(crate) server_displays: ServerDisplayRecords,
    /// A poll's read of the displays is under way (a slow window server never queues them).
    display_read: AtomicBool,
    /// GUI sessions allowed at a time (§7.5 "Concurrency"): `cfg.max_gui_sessions`, then what the
    /// composer passes at each Play (`set_max_gui_sessions`: Settings can change while it runs).
    pub max_gui_sessions: AtomicUsize,
    pub lock: DevLock,
    pub caps: Arc<LogCaps>,
    pub seq: AtomicU64,
    owner: OnceLock<Owner>,
    monitor: AtomicBool,
    /// The window probe's warm-up has started ([`Inner::warm_window_probe`]).
    window_probe_warmed: AtomicBool,
    pub(crate) readopted: tokio::sync::OnceCell<()>,
    /// One re-adoption at a time (`session::readopt`).
    pub(crate) readopt_gate: tokio::sync::Mutex<()>,
    /// Where the sessions no `SessionIo` started report: the ones re-adoption takes over (and
    /// the rows it closes). The core's bus once it is built ([`Supervisor::set_events`]);
    /// nowhere before.
    events: Mutex<Arc<dyn EventSink>>,
}

/// The supervisor: cheap to clone (clones share state).
#[derive(Clone)]
pub struct Supervisor {
    pub(crate) inner: Arc<Inner>,
}

impl std::fmt::Debug for Supervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Supervisor")
            .field("cfg", &self.inner.cfg)
            .field("hosts", &lock(&self.inner.hosts).len())
            .finish_non_exhaustive()
    }
}

/// How long the graceful and terminate rungs wait (§7.5: 5 s and 3 s; a session's come from its
/// plan's `Deadlines`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct RungWaits {
    pub graceful: Duration,
    pub term: Duration,
}

impl Default for RungWaits {
    fn default() -> RungWaits {
        RungWaits {
            graceful: Duration::from_secs(5),
            term: Duration::from_secs(3),
        }
    }
}

/// What a drain or shutdown found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrainReport {
    /// Processes the sweep had to end (leaks: must be empty).
    pub leaked: Vec<Attributed>,
    /// Processes of a runtime we use that no prefix claims: reported, never killed (CC-0R1-3).
    pub candidates: Vec<Attributed>,
    /// Leaked processes still alive after SIGKILL (the lock is then kept).
    pub survivors: Vec<i32>,
}

impl DrainReport {
    pub fn is_clean(&self) -> bool {
        self.leaked.is_empty() && self.survivors.is_empty()
    }

    fn absorb(&mut self, other: DrainReport) {
        self.leaked.extend(other.leaked);
        self.candidates.extend(other.candidates);
        self.survivors.extend(other.survivors);
    }
}

pub(crate) fn env_err(e: impl std::fmt::Display) -> CoreError {
    CoreError::invalid_input(e.to_string())
}

pub(crate) fn io_err(what: &str, path: &Path, e: std::io::Error) -> CoreError {
    CoreError::internal(format!("{what} {}: {e}", path.display()))
}

pub(crate) fn unix(p: &Path) -> Result<UnixPath, CoreError> {
    UnixPath::new(p).map_err(|e| CoreError::internal(e.to_string()))
}

/// The program a launch model starts, and the arguments before the Windows program.
pub(crate) fn program_for(
    model: &LaunchModel,
    runtime: &InstalledRuntime,
) -> Result<PathBuf, CoreError> {
    match model {
        LaunchModel::Plain => Ok(runtime.bin_dir().as_path().join("wine")),
        LaunchModel::DirectShim { bundle } | LaunchModel::SpawnEmbedded { bundle } => {
            bundle_executable(bundle.as_path())
        }
        other => Err(CoreError::unsupported(format!(
            "the supervisor does not start launch model {} (a hand-off or an export stub)",
            other.key()
        ))),
    }
}

/// `<bundle>/Contents/MacOS/<CFBundleExecutable>` (the loader clone, §11.2).
pub(crate) fn bundle_executable(bundle: &Path) -> Result<PathBuf, CoreError> {
    let plist = bundle.join("Contents/Info.plist");
    let text = std::fs::read_to_string(&plist).unwrap_or_default();
    let named = text
        .split("<key>CFBundleExecutable</key>")
        .nth(1)
        .and_then(|rest| rest.split("<string>").nth(1))
        .and_then(|rest| rest.split("</string>").next())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains('/'));
    let macos = bundle.join("Contents/MacOS");
    if let Some(name) = named {
        let p = macos.join(name);
        if p.is_file() {
            return Ok(p);
        }
    }
    // No Info.plist name: the one regular file that is not the ntdll.so link.
    let rd = std::fs::read_dir(&macos).map_err(|e| io_err("read", &macos, e))?;
    rd.flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name().is_some_and(|n| n != "ntdll.so")
                && std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
        })
        .ok_or_else(|| CoreError::not_found(format!("no executable in {}", macos.display())))
}

impl Supervisor {
    /// A supervisor on the system's process facilities ([`SystemOs`]).
    pub fn new(cfg: SupervisorConfig) -> Supervisor {
        Supervisor::with_os(cfg, Arc::new(SystemOs))
    }

    /// A supervisor on any [`Os`] (T1 tests wrap `SystemOs`).
    pub fn with_os(cfg: SupervisorConfig, os: Arc<dyn Os>) -> Supervisor {
        Supervisor::with_displays(cfg, os, Arc::new(SystemDisplays))
    }

    /// A supervisor that reads the display topology from `displays` (tests set one; the product
    /// reads the Mac's, [`SystemDisplays`]).
    pub fn with_displays(
        cfg: SupervisorConfig,
        os: Arc<dyn Os>,
        displays: Arc<dyn DisplaySource>,
    ) -> Supervisor {
        let journal = FileJournal::new(cfg.journal.clone());
        let host_claims = HostClaims::beside(&cfg.journal);
        let server_displays = ServerDisplayRecords::beside(&cfg.journal);
        let lock = DevLock::new(
            cfg.lock.clone(),
            cfg.timings.quiet_wait,
            cfg.timings.lock_idle_grace,
        );
        let max_gui_sessions = AtomicUsize::new(cfg.max_gui_sessions);
        Supervisor {
            inner: Arc::new(Inner {
                cfg,
                os,
                hosts: Mutex::new(BTreeMap::new()),
                sessions: Mutex::new(BTreeMap::new()),
                finishing: Mutex::new(BTreeSet::new()),
                journal,
                host_claims,
                claims_pruned: AtomicBool::new(false),
                displays,
                server_displays,
                display_read: AtomicBool::new(false),
                max_gui_sessions,
                lock,
                caps: Arc::new(LogCaps::new()),
                seq: AtomicU64::new(0),
                owner: OnceLock::new(),
                monitor: AtomicBool::new(false),
                window_probe_warmed: AtomicBool::new(false),
                readopted: tokio::sync::OnceCell::new(),
                readopt_gate: tokio::sync::Mutex::new(()),
                events: Mutex::new(Arc::new(NullSink)),
            }),
        }
    }

    pub fn config(&self) -> &SupervisorConfig {
        &self.inner.cfg
    }

    /// Where re-adopted sessions report from now on: their state changes, frame times and end,
    /// and the rows re-adoption closes as `Orphaned`. A session started through
    /// `LaunchModelDriver::start` reports to its `SessionIo`'s sink instead. Sessions already
    /// re-adopted keep the sink they got.
    pub fn set_events(&self, sink: Arc<dyn EventSink>) {
        *lock(&self.inner.events) = sink;
    }

    pub fn journal(&self) -> &FileJournal {
        &self.inner.journal
    }

    /// Whether this supervisor holds the dev Wine lock now.
    pub async fn holds_lock(&self) -> bool {
        self.inner.lock.held().await
    }

    /// How many processes this supervisor started in `prefix` are still running.
    pub fn live_processes(&self, prefix: &PrefixId) -> usize {
        let Some(h) = self.inner.host_opt(prefix) else {
            return 0;
        };
        h.reap(&*self.inner.os);
        h.state().procs.iter().filter(|p| p.live()).count()
    }

    /// Whether a process this supervisor started is still running.
    pub fn is_running(&self, pid: i32) -> bool {
        let hosts: Vec<Arc<Host>> = lock(&self.inner.hosts).values().cloned().collect();
        hosts.iter().any(|h| {
            h.reap(&*self.inner.os);
            h.state().procs.iter().any(|p| p.pid == pid && p.live())
        })
    }

    /// The live server of a prefix (pid and start time).
    pub fn server_of(&self, prefix: &PrefixId) -> Option<ProcRef> {
        let h = self.inner.host_opt(prefix)?;
        let st = h.state();
        st.server.as_ref().map(|s| ProcRef {
            pid: s.pid,
            start_time: s.start_time,
        })
    }

    /// Runs `tool` with extra environment (a template's `wineboot -i` takes
    /// `WINEDLLOVERRIDES=mscoree,mshtml=d`, §9.1); `extra` may not change the prefix-locked keys.
    pub async fn run_tool_with_env(
        &self,
        handle: &PrefixHandle,
        tool: WineTool,
        deadline: Duration,
        extra: &EnvSet,
    ) -> Result<ToolOutput, CoreError> {
        let host = self.inner.host(handle.id())?;
        if &host.env != handle.env() {
            return Err(CoreError::invalid_input(format!(
                "handle for {} does not match its environment",
                handle.id()
            )));
        }
        // A winetricks run is refused before it takes the lock or starts the prefix's server: no
        // tool from the provider, a verb off the allowlist, a pinned payload not in the cache.
        let winetricks = match &tool {
            WineTool::Winetricks(verbs) => Some(self.inner.winetricks_for(verbs)?),
            _ => None,
        };
        let _op = self.inner.hold().await?;
        let _serial = host.ops.lock().await;
        self.inner.start_server(&host, Linger::GAME).await?;
        self.inner
            .exec_tool(&host, &tool, winetricks, deadline, extra)
            .await
    }

    /// Ends everything this supervisor started and gives the lock back: every host's processes
    /// are killed, `wineserver -k` runs in every prefix, the prefixes are swept. For tests and
    /// for an explicit "stop all".
    pub async fn shutdown(&self) -> Result<DrainReport, CoreError> {
        let pin = self.inner.lock.pin();
        let hosts: Vec<Arc<Host>> = lock(&self.inner.hosts).values().cloned().collect();
        for h in &hosts {
            self.inner
                .stop_rung(h, &|_| true, StopMode::Kill, true, RungWaits::default())
                .await?;
        }
        let mut report = DrainReport::default();
        for h in &hosts {
            report.absorb(self.inner.sweep_host(h, Duration::from_secs(5)).await?);
            self.inner.publish_claim(h, false);
        }
        drop(pin);
        self.inner.release_if_idle().await;
        if report.is_clean() {
            Ok(report)
        } else {
            Err(CoreError::internal(format!(
                "leak sweep: {} leaked process(es) ({}), {} survived SIGKILL",
                report.leaked.len(),
                report
                    .leaked
                    .iter()
                    .map(|a| format!("{} {}", a.pid, a.args))
                    .collect::<Vec<_>>()
                    .join("; "),
                report.survivors.len()
            )))
        }
    }

    /// The drain of §7.5 for every prefix with no live session: the server gets its linger plus
    /// 5 s, else `wineserver -k`; then the sweep; then the lock goes if everything is idle.
    pub async fn drain(&self) -> Result<DrainReport, CoreError> {
        let pin = self.inner.lock.pin();
        let hosts: Vec<Arc<Host>> = lock(&self.inner.hosts).values().cloned().collect();
        let mut report = DrainReport::default();
        for h in hosts {
            if self.inner.host_has_sessions(&h.id) {
                continue;
            }
            report.absorb(self.inner.drain_host(&h).await?);
            self.inner.publish_claim(&h, false);
        }
        drop(pin);
        self.inner.release_if_idle().await;
        Ok(report)
    }
}

impl Inner {
    pub(crate) fn host_opt(&self, id: &PrefixId) -> Option<Arc<Host>> {
        lock(&self.hosts).get(id).cloned()
    }

    pub(crate) fn host(&self, id: &PrefixId) -> Result<Arc<Host>, CoreError> {
        self.host_opt(id).ok_or_else(|| {
            CoreError::not_found(format!("no prefix {id} is attached to the supervisor"))
        })
    }

    pub(crate) fn host_has_sessions(&self, id: &PrefixId) -> bool {
        lock(&self.sessions).values().any(|s| &s.host.id == id)
    }

    /// The process that owns journal records written here.
    pub(crate) fn owner(&self) -> Owner {
        *self.owner.get_or_init(|| {
            let pid = i32::try_from(std::process::id()).unwrap_or(0);
            let start_time = self
                .os
                .process(pid)
                .ok()
                .flatten()
                .map(|p| p.start_time)
                .unwrap_or_else(crate::os::now_micros);
            Owner { pid, start_time }
        })
    }

    /// Publishes what `host` holds now as its [`HostClaim`] (see the module docs). `starting`
    /// keeps a claim while an op is about to spawn, so the prefix is claimed before its first
    /// process exists; otherwise a host with nothing live has its claim removed. Writes only a
    /// change; a failed write is logged and retried on the next change.
    pub(crate) fn publish_claim(&self, host: &Host, starting: bool) {
        if !self.claims_pruned.swap(true, Ordering::AcqRel) {
            let os = self.os.clone();
            let alive = move |pid: i32, start_time: u64| {
                crate::session::owner_alive(&*os, &Owner { pid, start_time })
            };
            if let Err(e) = self.host_claims.prune(&alive) {
                tracing::warn!(error = %e, "pruning stale host claims failed");
            }
            let os = self.os.clone();
            let serving = move |server: ProcRef| crate::displays::server_alive(&*os, server);
            if let Err(e) = self.server_displays.prune(&serving) {
                tracing::warn!(error = %e, "pruning the display records of ended servers failed");
            }
        }
        let owner = self.owner();
        let mut st = host.state();
        let live: Vec<&Tracked> = st.procs.iter().filter(|p| p.live()).collect();
        let mut procs: Vec<ProcRef> = live
            .iter()
            .map(|p| ProcRef {
                pid: p.pid,
                start_time: p.start_time,
            })
            .collect();
        procs.sort_by_key(|p| (p.pid, p.start_time));
        let mut pgids: Vec<i32> = live.iter().map(|p| p.pgid).filter(|g| *g > 1).collect();
        pgids.sort_unstable();
        pgids.dedup();
        let wineserver = st.server.as_ref().map(|s| ProcRef {
            pid: s.pid,
            start_time: s.start_time,
        });
        let pfx = host.prefix.pfx.as_path().to_path_buf();
        // Known once `pfx` exists (`start_server` creates it before the first process).
        let server_dir = host
            .server_dir
            .clone()
            .or_else(|| crate::procs::server_dir(&pfx));
        let want = (starting || !procs.is_empty() || wineserver.is_some()).then(|| HostClaim {
            schema: HostClaim::SCHEMA,
            prefix: host.id.clone(),
            owner,
            procs,
            wineserver,
            pgids,
            pfx,
            server_dir,
        });
        if st.claim == want {
            return;
        }
        let written = match &want {
            Some(c) => self.host_claims.put(c),
            None => self.host_claims.remove(&host.id, owner.pid),
        };
        match written {
            Ok(()) => st.claim = want,
            Err(e) => tracing::warn!(prefix = %host.id, error = %e, "host claim write failed"),
        }
    }

    pub(crate) async fn hold(self: &Arc<Self>) -> Result<OpGuard, CoreError> {
        self.ensure_monitor();
        self.lock.hold(self.os.clone()).await
    }

    /// [`Inner::hold`] for re-adoption: the session's own processes (`claims`) do not fail the
    /// R27 quiet check of a fresh lock (§7.6; `lock.rs`).
    pub(crate) async fn hold_claiming(
        self: &Arc<Self>,
        claims: crate::lock::Claims,
    ) -> Result<OpGuard, CoreError> {
        self.ensure_monitor();
        self.lock.hold_claiming(self.os.clone(), claims).await
    }

    pub(crate) fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Makes a prefix known (§4 `attach`), returning its handle. The first attach also opens this
    /// process's WindowServer connection and makes its process-manager check-in
    /// ([`Inner::warm_window_probe`]).
    pub(crate) fn attach(
        self: &Arc<Self>,
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
    ) -> Result<(Arc<Host>, PrefixHandle), CoreError> {
        let env = PrefixEnv::new(prefix, runtime, &runtime.requires).map_err(env_err)?;
        let handle = PrefixHandle::new(prefix, env.clone()).map_err(env_err)?;
        self.warm_window_probe();
        let mut hosts = lock(&self.hosts);
        if let Some(h) = hosts.get(&prefix.meta.id) {
            if h.env == env && h.prefix.pfx == prefix.pfx {
                return Ok((h.clone(), handle));
            }
            if h.any_live() || h.state().server.is_some() {
                return Err(CoreError::conflict(format!(
                    "prefix {} is attached with another environment and has live processes",
                    prefix.meta.id
                )));
            }
        }
        let host = Arc::new(Host {
            id: prefix.meta.id.clone(),
            prefix: prefix.clone(),
            runtime: runtime.clone(),
            env,
            server_dir: crate::procs::server_dir(prefix.pfx.as_path()),
            ops: tokio::sync::Mutex::new(()),
            st: Mutex::new(HostState::default()),
            caps: self.caps.clone(),
        });
        hosts.insert(prefix.meta.id.clone(), host.clone());
        Ok((host, handle))
    }

    /// Pays, off every session's path and once per supervisor, what a fresh process's first
    /// window probe and first stage probe would pay: the WindowServer connection (one window
    /// list) and then the process-manager check-in (one frontmost query), on a thread of its
    /// own, at the first attach. Every spawn (a re-adoption's too) comes after an attach, and
    /// the product's launch attaches before its pre-warm and its reconcile.
    ///
    /// Both are slow in a fresh process under load. The check-in is the one that hid Q8b run 1's
    /// window (`native_feel_shader_cache_sik`: `clean_exit` at 4.25 s, no `first_window_ms`). The
    /// unified log shows the test process's connection open in 0.48 s, then its `CHECKIN` and
    /// `Registered` 2.6 s and 4.4 s into the session, on the probe's thread, about 140 ms after
    /// the leader's exit; the probe that had found the window was waiting on that frontmost
    /// query. A first window no longer waits for a stage fact (`session::WindowWatch`), but the
    /// stages and Game Mode's frontmost check still would. The connection itself took 2.7-33 s
    /// for test processes under load (contract-changes "M3 overnight: shim-identity"). The CLI
    /// is such a fresh process; the app already has both, so this costs it nothing.
    ///
    /// Not at construction: every CLI command builds a supervisor, and fresh processes opening
    /// their first connections together made each other slow (M3: a median of 2.8 s for 24 at
    /// once). The thread is detached, so neither a runtime's shutdown nor the process's exit
    /// waits for it.
    fn warm_window_probe(&self) {
        if self.window_probe_warmed.swap(true, Ordering::AcqRel) {
            return;
        }
        let os = self.os.clone();
        let spawned = std::thread::Builder::new()
            .name("wtm-window-warm".into())
            .spawn(move || {
                let ms = |t0: Instant| u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);
                let t0 = Instant::now();
                let listed = os.all_windows().map(|w| w.len());
                let connection_ms = ms(t0);
                let t1 = Instant::now();
                let _ = os.frontmost_pid();
                let check_in_ms = ms(t1);
                if connection_ms >= 1_000 || check_in_ms >= 1_000 {
                    tracing::info!(
                        connection_ms,
                        check_in_ms,
                        ?listed,
                        "the window probe's first calls were slow"
                    );
                } else {
                    tracing::debug!(
                        connection_ms,
                        check_in_ms,
                        ?listed,
                        "the window probe's first calls are paid"
                    );
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no window probe warm-up: the first probes pay it");
        }
    }

    fn compose(&self, host: &Host, extra: &EnvSet) -> Result<EnvSet, CoreError> {
        host.env.compose(&self.cfg.session, extra).map_err(env_err)
    }

    /// Spawns one child of `host` with `exec`'s environment and records it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn_tracked(
        &self,
        host: &Host,
        exec: &GuardedExec,
        log: &Path,
        qos: Qos,
        class: ProcClass,
        program: &str,
        session: Option<SessionId>,
        cap: Option<u64>,
    ) -> Result<(i32, u64), CoreError> {
        self.publish_claim(host, true);
        let child = self
            .os
            .spawn(&SpawnRequest { exec, log, qos })
            .map_err(|e| CoreError::internal(format!("spawn {}: {e}", exec.program())))?;
        let pid = child.pid();
        if let Some(cap) = cap {
            self.caps.watch(log, cap);
        }
        let start_time = self
            .os
            .process(pid)
            .ok()
            .flatten()
            .map(|p| p.start_time)
            .unwrap_or_else(crate::os::now_micros);
        {
            let mut st = host.state();
            st.touched = true;
            st.procs.push(Tracked {
                pid,
                pgid: pid,
                start_time,
                class,
                program: program.to_owned(),
                session,
                child: Some(child),
                exit: None,
                log: log.to_path_buf(),
            });
        }
        self.publish_claim(host, true);
        Ok((pid, start_time))
    }

    /// The live server of `host`, if any (reaping a dead one).
    pub(crate) fn live_server(&self, host: &Host) -> Option<ProcRef> {
        let mut st = host.state();
        let alive = match st.server.as_mut() {
            Some(Server { child: Some(c), .. }) => matches!(c.try_wait(), Ok(None)),
            Some(s) => self.os.alive(s.pid),
            None => false,
        };
        if !alive {
            st.server = None;
            return None;
        }
        st.server.as_ref().map(|s| ProcRef {
            pid: s.pid,
            start_time: s.start_time,
        })
    }

    /// A wineserver already serving the prefix: the owner of `<server dir>/lock`, or a
    /// wineserver attributed to the prefix (its cwd is the server dir, or inside the prefix).
    pub(crate) fn existing_server(&self, host: &Host) -> Option<i32> {
        if let Some(sd) = &host.server_dir
            && sd.join("lock").exists()
        {
            // A real Wine server dir: its server holds the record lock for its whole life.
            return self.os.server_lock_owner(&sd.join("lock"));
        }
        let snap = Snapshot::new(self.os.processes().ok()?, self.os.cwds().ok()?, Vec::new());
        let scope = PrefixScope::new(host.prefix.pfx.as_path());
        snap.attribute(&scope, 0)
            .into_iter()
            .find(|a| crate::procs::is_wineserver(&a.args))
            .map(|a| a.pid)
    }

    /// `now`: the displays as read before the probe that found the server.
    fn adopt_server(
        &self,
        host: &Host,
        pid: i32,
        log: PathBuf,
        now: Option<DisplayTopology>,
    ) -> ProcRef {
        let info = self.os.process(pid).ok().flatten();
        let start_time = info
            .as_ref()
            .map(|p| p.start_time)
            .unwrap_or_else(crate::os::now_micros);
        // Its own linger, so a drain treats another process's warm server (`-p30`) as a warm
        // server (`drain_host`), not as one about to exit by itself.
        let linger = info
            .as_ref()
            .and_then(|p| crate::procs::server_linger(&p.args))
            .unwrap_or(Linger::GAME);
        let server = ProcRef { pid, start_time };
        // Its baseline is the one of the process that started it, when that left a record.
        let record = self.display_record(&host.id, server, now);
        {
            let mut st = host.state();
            st.touched = true;
            let _ = log;
            st.server = Some(Server {
                pid,
                start_time,
                child: None,
                linger,
                at_start: record.at_start,
                seen: record.seen,
            });
        }
        self.publish_claim(host, true);
        server
    }

    pub(crate) fn server_log(&self, host: &Host) -> PathBuf {
        self.cfg.logs.join(format!("wineserver-{}.log", host.id))
    }

    /// Starts (or reuses, or adopts) the prefix's wineserver (`-f -p<linger>`). The caller holds
    /// an op guard and the host's mailbox.
    pub(crate) async fn start_server(
        self: &Arc<Self>,
        host: &Arc<Host>,
        linger: Linger,
    ) -> Result<ProcRef, CoreError> {
        if let Some(r) = self.live_server(host) {
            return Ok(r);
        }
        self.publish_claim(host, true);
        let pfx = host.prefix.pfx.as_path().to_path_buf();
        std::fs::create_dir_all(&pfx).map_err(|e| io_err("mkdir", &pfx, e))?;
        let log = self.server_log(host);
        let os = self.os.clone();
        let h2 = host.clone();
        let me = self.clone();
        // The displays first: a server's baseline is what stood before it existed. A change
        // seconds into its start-up (the main display unplugged while the Steam client came up)
        // is then a change under this server.
        let (displays, existing) = tokio::task::spawn_blocking(move || {
            let displays = me.displays.topology();
            (displays, me.existing_server(&h2))
        })
        .await
        .map_err(|e| CoreError::internal(format!("server probe: {e}")))?;
        if let Some(pid) = existing {
            return Ok(self.adopt_server(host, pid, log, displays));
        }
        let env = self.compose(host, &EnvSet::new())?;
        let exec = GuardedExec::new(
            host.runtime.wineserver.clone(),
            vec!["-f".into(), linger.arg()],
            env,
            None,
        )
        .map_err(env_err)?;
        let before = std::fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
        let mut child = os
            .spawn(&SpawnRequest {
                exec: &exec,
                log: &log,
                qos: Qos::UserInteractive,
            })
            .map_err(|e| CoreError::internal(format!("spawn {}: {e}", exec.program())))?;
        self.caps.watch(&log, self.cfg.child_log_cap);
        let pid = child.pid();
        let start_time = os
            .process(pid)
            .ok()
            .flatten()
            .map(|p| p.start_time)
            .unwrap_or_else(crate::os::now_micros);
        // On disk before the readiness wait: a process that finds this server during its
        // start-up finds its baseline too.
        let server = ProcRef { pid, start_time };
        self.put_display_record(&crate::displays::ServerDisplayRecord {
            schema: crate::displays::ServerDisplayRecord::SCHEMA,
            prefix: host.id.clone(),
            server,
            at_start: displays.clone(),
            seen: Vec::new(),
            adopted: false,
        });
        let msync = host.env.sync() == SyncMode::Msync;
        let socket = host.server_dir.as_ref().map(|d| d.join("socket"));
        let lockf = host.server_dir.as_ref().map(|d| d.join("lock"));
        let started = Instant::now();
        loop {
            if let Ok(Some(e)) = child.try_wait() {
                // Lost a race with a server that started meanwhile (it exits with status 2).
                let me = self.clone();
                let h2 = host.clone();
                if let Some(other) = tokio::task::spawn_blocking(move || me.existing_server(&h2))
                    .await
                    .ok()
                    .flatten()
                    .filter(|p| *p != pid)
                {
                    return Ok(self.adopt_server(host, other, log, displays));
                }
                let tail = std::fs::read_to_string(&log).unwrap_or_default();
                return Err(CoreError::internal(format!(
                    "the wineserver for {} exited at start (status {}): {}",
                    host.id,
                    e.status(),
                    tail.lines().last().unwrap_or("")
                )));
            }
            let banner = std::fs::read(&log)
                .map(|b| {
                    let from = usize::try_from(before).unwrap_or(0).min(b.len());
                    String::from_utf8_lossy(&b[from..]).contains("msync: up and running.")
                })
                .unwrap_or(false);
            let socket_up = socket.as_ref().is_some_and(|s| s.exists())
                && lockf.as_ref().and_then(|l| os.server_lock_owner(l)) == Some(pid);
            if banner || socket_up || (!msync && started.elapsed() >= Duration::from_millis(300)) {
                break;
            }
            if started.elapsed() >= self.cfg.timings.server_start {
                let _ = os.signal_group(pid, Sig::Kill);
                let _ = os.signal(pid, Sig::Kill);
                return Err(CoreError::timeout(format!(
                    "the wineserver for {} did not come up within {:?}",
                    host.id, self.cfg.timings.server_start
                )));
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        {
            let mut st = host.state();
            st.touched = true;
            st.server_died = false;
            st.server = Some(Server {
                pid,
                start_time,
                child: Some(child),
                linger,
                at_start: displays,
                seen: Vec::new(),
            });
        }
        self.publish_claim(host, true);
        Ok(server)
    }

    /// The pinned winetricks for a run of `verbs`, asked for now, not when the supervisor was
    /// built: the core may have installed the script since (contract-changes "M4: WP-4.3" §7
    /// Core 4). No download (M4 contracts C8): it is refused unless every verb is allowlisted and
    /// every payload it pins is in the cache. It spawns nothing; none from the provider (or no
    /// provider) is `Unsupported`, and so is a verb off the allowlist.
    pub(crate) fn winetricks_for(
        &self,
        verbs: &[String],
    ) -> Result<crate::winetricks::WinetricksTool, CoreError> {
        let tool = self.cfg.winetricks_now().ok_or_else(|| {
            CoreError::unsupported(
                "winetricks: no pinned winetricks script installed, or no wtm-dyld-exec wrapper",
            )
        })?;
        tool.check(verbs)?;
        Ok(tool)
    }

    /// Runs a tool without taking the mailbox (the caller holds it, or the tool does not mutate
    /// the prefix: `taskkill`, `reg query`). `winetricks`: a `WineTool::Winetricks` run's tool,
    /// from [`Inner::winetricks_for`] when the caller checked it before the server started; none
    /// asks for it here.
    pub(crate) async fn exec_tool(
        self: &Arc<Self>,
        host: &Arc<Host>,
        tool: &WineTool,
        winetricks: Option<crate::winetricks::WinetricksTool>,
        deadline: Duration,
        extra: &EnvSet,
    ) -> Result<ToolOutput, CoreError> {
        let mut env = self.compose(host, extra)?;
        let wine = host.runtime.bin_dir().as_path().join("wine");
        let (program, args) = match tool {
            WineTool::Winetricks(verbs) => {
                let tool = match winetricks {
                    Some(t) => t,
                    None => self.winetricks_for(verbs)?,
                };
                let links = tool.ensure_links()?;
                let bin = host.runtime.bin_dir();
                // Moved, not copied: SIP strips it at `/bin/sh` anyway, and only the wrapper
                // (`wine`, `wineserver`) needs it.
                let dyld = env.remove("DYLD_FALLBACK_LIBRARY_PATH").map(|e| e.value);
                let s = |p: &Path| p.to_string_lossy().into_owned();
                let mut set = |k: &str, v: String| {
                    env.set(k, v, EnvSource::Plan).map(|_| ()).map_err(env_err)
                };
                // SIP strips `DYLD_*` at `/bin/sh`: `wine`/`wineserver` are argv0 links to the
                // wrapper, which restores it from `WTM_DYLD_FALLBACK_LIBRARY_PATH` (C12).
                set("WINE", s(&links.join("wine")))?;
                set("WINESERVER", s(&links.join("wineserver")))?;
                set("WINE_BIN", s(&wine))?;
                set("WINESERVER_BIN", s(host.runtime.wineserver.as_path()))?;
                set("WTM_WINE_BIN", s(bin.as_path()))?;
                if let Some(d) = dyld {
                    set("WTM_DYLD_FALLBACK_LIBRARY_PATH", d)?;
                }
                set("W_CACHE", s(&tool.cache))?;
                set("WINETRICKS_LATEST_VERSION_CHECK", "disabled".to_owned())?;
                let mut a = vec!["-q".to_owned()];
                a.extend(verbs.iter().cloned());
                // Through `/bin/sh` (the script's own interpreter), never exec'd itself: the store
                // installs a component's files read-only with no exec bit, so a direct spawn fails
                // with EACCES (kickoff Q5's first run, 2026-11-09). The SIP guard then sees the
                // program that really runs, so no `DYLD_*` key may be left (C12 moved it).
                a.insert(0, s(&tool.script));
                (PathBuf::from(crate::winetricks::SHELL), a)
            }
            other => (wine, other.argv()),
        };
        // Tools run in the prefix's `C:` (never in our own cwd): `prefix_cwd`.
        let cwd = unix(&prefix_cwd(host.prefix.pfx.as_path()))?;
        let exec = GuardedExec::new(unix(&program)?, args, env, Some(cwd)).map_err(env_err)?;
        let label: String = tool
            .label()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let log = self.cfg.logs.join("tools").join(format!(
            "{:04}-{}-{label}.log",
            self.next_seq(),
            std::process::id()
        ));
        let program_name = match tool {
            WineTool::Exe { program, .. } => program.file_name().to_owned(),
            other => other.argv().first().cloned().unwrap_or_default(),
        };
        let started = Instant::now();
        let (pid, _) = self.spawn_tracked(
            host,
            &exec,
            &log,
            Qos::UserInitiated,
            ProcClass::Tool,
            &program_name,
            None,
            Some(self.cfg.child_log_cap),
        )?;
        let status = loop {
            host.reap(&*self.os);
            if let Some(e) = host.exit_of(pid) {
                break Some(e);
            }
            if started.elapsed() >= deadline {
                self.os.signal_group(pid, Sig::Kill);
                self.os.signal(pid, Sig::Kill);
                let until = Instant::now() + Duration::from_secs(5);
                while host.exit_of(pid).is_none() && Instant::now() < until {
                    host.reap(&*self.os);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                break None;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        self.caps.unwatch(&log);
        let elapsed = Millis::from(started.elapsed());
        let log = unix(&log)?;
        Ok(match status {
            Some(e) => ToolOutput {
                code: e.map(Exit::status).unwrap_or(-1),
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

    /// `wineserver -k` for `host` (bounded), then reaps the server.
    pub(crate) async fn kill_server(self: &Arc<Self>, host: &Arc<Host>) -> Result<(), CoreError> {
        host.state().killing = true;
        let r = self.kill_server_inner(host).await;
        host.state().killing = false;
        r
    }

    async fn kill_server_inner(self: &Arc<Self>, host: &Arc<Host>) -> Result<(), CoreError> {
        let env = self.compose(host, &EnvSet::new())?;
        let exec = GuardedExec::new(
            host.runtime.wineserver.clone(),
            vec!["-k".into()],
            env,
            None,
        )
        .map_err(env_err)?;
        let log = self.server_log(host);
        let (pid, _) = self.spawn_tracked(
            host,
            &exec,
            &log,
            Qos::UserInitiated,
            ProcClass::Tool,
            "wineserver",
            None,
            Some(self.cfg.child_log_cap),
        )?;
        let deadline = Instant::now() + self.cfg.timings.kill_deadline;
        while host.exit_of(pid).is_none() {
            host.reap(&*self.os);
            if Instant::now() >= deadline {
                self.os.signal_group(pid, Sig::Kill);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let until = Instant::now() + Duration::from_secs(5);
        while self.live_server(host).is_some() && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }

    /// One stop rung over the tracked processes `select` picks (ARCHITECTURE §7.5 "Stop ladder").
    /// `Kill` runs `wineserver -k` when `kill_server` is set or nothing else of ours lives in the
    /// prefix (it would end those too), then `killpg(SIGKILL)`.
    pub(crate) async fn stop_rung(
        self: &Arc<Self>,
        host: &Arc<Host>,
        select: &(dyn Fn(&Tracked) -> bool + Sync),
        mode: StopMode,
        kill_server: bool,
        waits: RungWaits,
    ) -> Result<(), CoreError> {
        host.reap(&*self.os);
        let targets = host.live_pids(&|p| p.class != ProcClass::Tool && select(p));
        match mode {
            StopMode::Graceful => {
                let names: Vec<String> = {
                    let st = host.state();
                    let mut v: Vec<String> = st
                        .procs
                        .iter()
                        .filter(|p| p.live() && p.class != ProcClass::Tool && select(p))
                        .map(|p| p.program.clone())
                        .filter(|n| !n.is_empty())
                        .collect();
                    v.sort();
                    v.dedup();
                    v
                };
                let graceful = waits.graceful;
                for n in names {
                    let _ = self
                        .exec_tool(host, &WineTool::Taskkill(n), None, graceful, &EnvSet::new())
                        .await;
                }
                self.wait_gone(host, &targets, graceful).await;
            }
            StopMode::Terminate => {
                for (pid, pgid, _) in &targets {
                    self.os.signal_group(*pgid, Sig::Term);
                    self.os.signal(*pid, Sig::Term);
                }
                if !self.wait_gone(host, &targets, waits.term).await {
                    for (pid, pgid, _) in &targets {
                        self.os.signal_group(*pgid, Sig::Kill);
                        self.os.signal(*pid, Sig::Kill);
                    }
                    self.wait_gone(host, &targets, Duration::from_secs(5)).await;
                }
            }
            StopMode::Kill => {
                let others_live = !host
                    .live_pids(&|p| p.class != ProcClass::Tool && !select(p))
                    .is_empty();
                // Only a planned `wineserver -k` marks the server's exit as no death. In the
                // shared Steam prefix only an explicit "everything" (`kill_server`) runs it: the
                // client may be another process's, which no tracked process here shows (WP-3.2).
                let r = if kill_server || (!others_live && !host.is_steam_prefix()) {
                    self.kill_server(host).await
                } else {
                    Ok(())
                };
                for (pid, pgid, _) in &targets {
                    self.os.signal_group(*pgid, Sig::Kill);
                    self.os.signal(*pid, Sig::Kill);
                }
                self.wait_gone(host, &targets, Duration::from_secs(5)).await;
                r?;
            }
        }
        Ok(())
    }

    /// Waits until every target is gone (reaping our children); true if they all went.
    pub(crate) async fn wait_gone(
        &self,
        host: &Host,
        targets: &[(i32, i32, u64)],
        within: Duration,
    ) -> bool {
        let start = Instant::now();
        loop {
            host.reap(&*self.os);
            let left = {
                let st = host.state();
                targets.iter().any(|(pid, _, _)| {
                    st.procs
                        .iter()
                        .find(|p| p.pid == *pid)
                        .is_some_and(Tracked::live)
                })
            };
            if !left {
                return true;
            }
            if start.elapsed() >= within {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// A blocking snapshot for attribution.
    pub(crate) fn snapshot(os: &dyn Os) -> std::io::Result<Snapshot> {
        Ok(Snapshot::new(os.processes()?, os.cwds()?, os.mappings()?))
    }

    /// Kills attributed processes: SIGTERM, SIGKILL after `grace`, then confirms (5 s). Returns
    /// the pids still alive.
    pub(crate) fn kill_attributed(os: &dyn Os, list: &[Attributed], grace: Duration) -> Vec<i32> {
        let gone = |a: &Attributed| match os.process(a.pid) {
            Ok(Some(p)) => p.zombie || !same_start(p.start_time, a.start_time),
            Ok(None) => true,
            Err(_) => !os.alive(a.pid),
        };
        for a in list {
            os.signal(a.pid, Sig::Term);
        }
        let start = Instant::now();
        while start.elapsed() < grace && !list.iter().all(gone) {
            std::thread::sleep(Duration::from_millis(50));
        }
        for a in list.iter().filter(|a| !gone(a)) {
            os.signal(a.pid, Sig::Kill);
        }
        let start = Instant::now();
        loop {
            let left: Vec<i32> = list.iter().filter(|a| !gone(a)).map(|a| a.pid).collect();
            if left.is_empty() || start.elapsed() >= Duration::from_secs(5) {
                return left;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Sweeps `host`'s prefix (§7.5 step 2–4): waits up to `settle` for it to empty, then ends
    /// what is left (except runtime-only candidates, which are reported).
    pub(crate) async fn sweep_host(
        self: &Arc<Self>,
        host: &Arc<Host>,
        settle: Duration,
    ) -> Result<DrainReport, CoreError> {
        host.reap(&*self.os);
        let scope = host.scope();
        let os = self.os.clone();
        let grace = self.cfg.timings.sweep_term_grace;
        let me = i32::try_from(std::process::id()).unwrap_or(0);
        let claimed = self.claimed_pids(&host.id);
        let report = tokio::task::spawn_blocking(move || -> std::io::Result<DrainReport> {
            let start = Instant::now();
            loop {
                let snap = Inner::snapshot(&*os)?;
                let (cand, leaked): (Vec<Attributed>, Vec<Attributed>) = snap
                    .attribute(&scope, me)
                    .into_iter()
                    .filter(|a| !claimed.contains(&a.pid))
                    .partition(|a| a.reason == Reason::RuntimeOnly);
                if leaked.is_empty() || start.elapsed() >= settle {
                    let survivors = if leaked.is_empty() {
                        Vec::new()
                    } else {
                        Inner::kill_attributed(&*os, &leaked, grace)
                    };
                    return Ok(DrainReport {
                        leaked,
                        candidates: cand,
                        survivors,
                    });
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
        .await
        .map_err(|e| CoreError::internal(format!("sweep task: {e}")))?
        .map_err(|e| CoreError::internal(format!("sweep: {e}")))?;
        host.reap(&*self.os);
        if !report.leaked.is_empty() {
            tracing::warn!(prefix = %host.id, leaked = report.leaked.len(), "leak sweep ended processes");
        }
        Ok(report)
    }

    /// Pids live sessions claim in `prefix` (never swept).
    pub(crate) fn claimed_pids(&self, prefix: &PrefixId) -> Vec<i32> {
        lock(&self.sessions)
            .values()
            .filter(|s| &s.host.id == prefix)
            .flat_map(|s| s.pids().into_iter().map(|(p, _, _)| p))
            .collect()
    }

    /// The drain of one prefix (§7.5): the server gets its linger plus 5 s to exit, else
    /// `wineserver -k`; then the sweep. A server that lingers longer than a game prefix's
    /// (`-p30`: a speculative warm, §11.5) is not waited out: it is `wineserver -k`ed at once,
    /// so T7 (wineserver gone ≤ 5 s after the last game process) holds after a warm (WP-3.2).
    pub(crate) async fn drain_host(
        self: &Arc<Self>,
        host: &Arc<Host>,
    ) -> Result<DrainReport, CoreError> {
        let linger = host
            .state()
            .server
            .as_ref()
            .map(|s| s.linger)
            .unwrap_or(Linger::GAME);
        let wait = if linger.0 > Linger::GAME.0 {
            Duration::ZERO
        } else {
            Duration::from_secs(u64::from(linger.0)) + self.cfg.timings.drain_grace
        };
        let start = Instant::now();
        while self.live_server(host).is_some() && start.elapsed() < wait {
            host.reap(&*self.os);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if self.live_server(host).is_some() {
            self.kill_server(host).await?;
        }
        self.sweep_host(host, Duration::from_secs(2)).await
    }

    /// The server-death sweep (§7.5, CCR-0R.4-2): SIGKILL at once to every process attributed to
    /// the prefix; `wineserver -k` cannot reach orphans of a dead server.
    pub(crate) async fn server_death(self: &Arc<Self>, host: &Arc<Host>) {
        {
            let mut st = host.state();
            if st.server_died {
                return;
            }
            st.server_died = true;
        }
        tracing::warn!(prefix = %host.id, "the wineserver died under live clients: killing its orphans");
        let scope = host.scope();
        let os = self.os.clone();
        let me = i32::try_from(std::process::id()).unwrap_or(0);
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(snap) = Inner::snapshot(&*os) {
                let list: Vec<Attributed> = snap
                    .attribute(&scope, me)
                    .into_iter()
                    .filter(|a| a.reason != Reason::RuntimeOnly)
                    .collect();
                Inner::kill_attributed(&*os, &list, Duration::ZERO);
            }
        })
        .await;
        host.reap(&*self.os);
    }

    /// Starts the monitor task once (see the module docs).
    pub(crate) fn ensure_monitor(self: &Arc<Self>) {
        if self.monitor.swap(true, Ordering::AcqRel) {
            return;
        }
        let weak: Weak<Inner> = Arc::downgrade(self);
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.monitor.store(false, Ordering::Release);
            return;
        };
        rt.spawn(async move {
            let mut last_caps = Instant::now();
            let mut last_displays = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let Some(me) = weak.upgrade() else {
                    return;
                };
                me.monitor_once().await;
                if last_displays.elapsed() >= me.displays.poll() {
                    last_displays = Instant::now();
                    me.poll_displays();
                }
                if last_caps.elapsed() >= me.cfg.timings.log_cap_poll {
                    last_caps = Instant::now();
                    for (p, c) in me.caps.enforce_all() {
                        tracing::warn!(log = %p.display(), dropped = c.dropped, "log capped");
                    }
                }
            }
        });
    }

    async fn monitor_once(self: &Arc<Self>) {
        let hosts: Vec<Arc<Host>> = lock(&self.hosts).values().cloned().collect();
        let mut idle_change = false;
        for h in hosts {
            if h.reap(&*self.os) {
                idle_change = true;
            }
            let had = h.state().server.is_some();
            if had && self.live_server(&h).is_none() {
                idle_change = true;
                let killing = h.state().killing;
                if h.any_live() && !killing {
                    self.server_death(&h).await;
                }
            }
            // An op in flight publishes its own spawns (and keeps the claim until it ends).
            if let Ok(_idle_mailbox) = h.ops.try_lock() {
                self.publish_claim(&h, false);
            }
        }
        // An end seen here: the lock goes at once if that was the last of ours. Level, not edge
        // (lock.rs): whoever else reaped the last process or saw the server go, it goes once
        // nothing of ours has run for the idle grace, which an operation's next step beats.
        if idle_change || self.lock.idle_long_enough(|| self.idle()) {
            self.release_if_idle().await;
        }
    }

    /// Reads the displays off the monitor's task while a server is tracked, for the servers'
    /// histories (`displays.rs`). Never awaited: a window server that answers slowly must not
    /// hold up the reaping, and a read still under way is not joined by another.
    fn poll_displays(self: &Arc<Self>) {
        let tracks = lock(&self.hosts)
            .values()
            .any(|h| h.state().server.is_some());
        if !tracks || self.display_read.swap(true, Ordering::AcqRel) {
            return;
        }
        /// Clears the flag however the read ends: a source that panics must not stop the poll
        /// for the supervisor's life (the histories are the evidence the rule is tuned from).
        struct ReadDone<'a>(&'a AtomicBool);
        impl Drop for ReadDone<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let _done = ReadDone(&me.display_read);
            if let Some(now) = me.displays.topology() {
                me.note_displays(&now);
            }
        });
    }

    /// Whether nothing of ours runs: no server, no tracked process, no live session.
    fn idle(&self) -> bool {
        if !lock(&self.sessions).is_empty() {
            return false;
        }
        let hosts: Vec<Arc<Host>> = lock(&self.hosts).values().cloned().collect();
        hosts.iter().all(|h| {
            h.reap(&*self.os);
            !h.any_live() && self.live_server(h).is_none()
        })
    }

    /// Gives the dev Wine lock back when idle and a sweep of every touched prefix is clean
    /// (§7.2: released only after the last host has drained and the sweep passed).
    pub(crate) async fn release_if_idle(self: &Arc<Self>) {
        let me = self.clone();
        self.lock
            .release_when(|| async move {
                if !me.idle() {
                    return None;
                }
                let touched: Vec<Arc<Host>> = lock(&me.hosts)
                    .values()
                    .filter(|h| h.state().touched)
                    .cloned()
                    .collect();
                let mut clean = true;
                for h in touched {
                    match me.sweep_host(&h, Duration::from_secs(2)).await {
                        Ok(r) => {
                            clean &= r.survivors.is_empty();
                            h.state().touched = false;
                        }
                        Err(_) => clean = false,
                    }
                }
                Some(clean)
            })
            .await;
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Games keep running when wintomac quits (§7.5 "App quit"): nothing is killed here. The
        // lock goes only if nothing of ours is alive; otherwise it stays held (stale once this
        // process exits, and the next holder's R27 check refuses to run beside the survivors).
        let hosts: Vec<Arc<Host>> = lock(&self.hosts).values().cloned().collect();
        let mut alive = false;
        for h in &hosts {
            h.reap(&*self.os);
            let st = h.state();
            let host_alive = st.procs.iter().any(Tracked::live)
                || st.server.as_ref().is_some_and(|s| self.os.alive(s.pid));
            // A claim of what still runs stays (it holds while those processes live).
            if !host_alive
                && st.claim.is_some()
                && let Some(o) = self.owner.get()
            {
                let _ = self.host_claims.remove(&h.id, o.pid);
            }
            alive |= host_alive;
        }
        self.lock.finish(!alive);
    }
}

/// The working directory of a Wine process that names none (a tool, an `-applaunch` hand-off):
/// the prefix's `drive_c`, which is `C:\` in every prefix, or the prefix itself before
/// `wineboot -i` has made it (no drive exists yet then). Never the prefix's own Unix path once
/// `drive_c` exists: a Scoped prefix maps no `z:`, so that path is on no DOS drive and Wine
/// prints "could not open working directory" and starts in `C:\windows` (M3 sitting row 46a:
/// `SteamSetup.exe` in a Scoped Steam prefix; contract-changes "M3 overnight: small" item 5).
/// Inside the prefix either way, so the process stays attributable by its cwd (§7.5).
pub(crate) fn prefix_cwd(pfx: &Path) -> PathBuf {
    let drive_c = pfx.join("drive_c");
    if drive_c.is_dir() {
        drive_c
    } else {
        pfx.to_path_buf()
    }
}

/// The Windows program's file name.
pub(crate) fn exe_name(program: &Program) -> String {
    file_name(program.exe.as_str()).to_owned()
}

/// Renders `ops` into a `.reg` file inside the prefix and imports it (`OnlineRegExe`, §9.3): a
/// Scoped prefix has no `z:`, so the file must live on `C:`.
pub(crate) async fn reg_import(
    inner: &Arc<Inner>,
    host: &Arc<Host>,
    ops: &[PrefixOp],
) -> Result<(), CoreError> {
    let regs = regfile::registry_ops(ops).map_err(|op| {
        CoreError::invalid_input(format!("reg_import takes registry ops only, got {op:?}"))
    })?;
    if regs.is_empty() {
        return Ok(());
    }
    let name = format!("wintomac-{}-{}.reg", std::process::id(), inner.next_seq());
    let temp = host.prefix.pfx.as_path().join("drive_c/windows/temp");
    std::fs::create_dir_all(&temp).map_err(|e| io_err("mkdir", &temp, e))?;
    let file = temp.join(&name);
    std::fs::write(&file, regfile::render_file(&regs)).map_err(|e| io_err("write", &file, e))?;
    let dos = DosPath::new(format!("C:\\windows\\temp\\{name}")).map_err(env_err)?;
    let out = inner
        .exec_tool(
            host,
            &WineTool::Reg(RegCmd::Import { file: dos }),
            None,
            Duration::from_secs(60),
            &EnvSet::new(),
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

#[async_trait]
impl WineExec for Supervisor {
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
impl PrefixProcesses for Supervisor {
    async fn attach(
        &self,
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
    ) -> Result<PrefixHandle, CoreError> {
        self.inner.attach(prefix, runtime).map(|(_, h)| h)
    }

    async fn ensure_server(
        &self,
        prefix: &PrefixId,
        linger: Linger,
    ) -> Result<PrefixHandle, CoreError> {
        let host = self.inner.host(prefix)?;
        let handle = PrefixHandle::new(&host.prefix, host.env.clone()).map_err(env_err)?;
        let _op = self.inner.hold().await?;
        let _serial = host.ops.lock().await;
        self.inner.start_server(&host, linger).await?;
        Ok(handle)
    }

    async fn spawn(&self, spec: ProcessSpec, io: &SessionIo) -> Result<StartedProcess, CoreError> {
        crate::session::spawn_process(&self.inner, spec, io).await
    }

    async fn reg_import(&self, prefix: &PrefixId, ops: &[PrefixOp]) -> Result<(), CoreError> {
        let host = self.inner.host(prefix)?;
        regfile::registry_ops(ops).map_err(|op| {
            CoreError::invalid_input(format!("reg_import takes registry ops only, got {op:?}"))
        })?;
        let _op = self.inner.hold().await?;
        let _serial = host.ops.lock().await;
        self.inner.start_server(&host, Linger::GAME).await?;
        reg_import(&self.inner, &host, ops).await
    }

    async fn stop(
        &self,
        prefix: &PrefixId,
        target: StopTarget,
        mode: StopMode,
    ) -> Result<(), CoreError> {
        crate::session::stop(&self.inner, prefix, target, mode).await
    }

    /// [`Supervisor::server`], off the async workers (it may read the server directory's lock
    /// and the process table).
    async fn server(&self, prefix: &PrefixId) -> Result<Option<ProcRef>, CoreError> {
        let (me, prefix) = (self.clone(), prefix.clone());
        tokio::task::spawn_blocking(move || Supervisor::server(&me, &prefix))
            .await
            .map_err(|e| CoreError::internal(format!("server probe: {e}")))
    }

    /// [`Supervisor::server_displays`], off the async workers (it reads the displays, a record
    /// file and, for a changed server, the process table).
    async fn server_displays(&self, prefix: &PrefixId) -> Result<ServerDisplayState, CoreError> {
        let (me, prefix) = (self.clone(), prefix.clone());
        tokio::task::spawn_blocking(move || Supervisor::server_displays(&me, &prefix))
            .await
            .map_err(|e| CoreError::internal(format!("display probe: {e}")))
    }

    /// The dev Wine lock goes now if nothing of ours runs, no op is in flight and the sweep is
    /// clean, without waiting out `Timings::lock_idle_grace` (`lock.rs`: a process about to end).
    async fn release_idle(&self) {
        self.inner.release_if_idle().await;
    }
}

#[async_trait]
impl LaunchModelDriver for Supervisor {
    async fn start(&self, plan: &LaunchPlan, io: &SessionIo) -> Result<StartedProcess, CoreError> {
        self.inner.readopt_once().await;
        crate::session::start(&self.inner, plan, io).await
    }

    fn set_max_gui_sessions(&self, limit: u8) {
        self.inner
            .max_gui_sessions
            .store(usize::from(limit), Ordering::Release);
    }

    fn set_events(&self, sink: Arc<dyn EventSink>) {
        Supervisor::set_events(self, sink);
    }

    /// [`Supervisor::readopt`] as the core's start-up step (§7.6).
    async fn recover(&self) -> Result<wtm_model::RecoveredSessions, CoreError> {
        let mut out = wtm_model::RecoveredSessions::default();
        for r in self.readopt().await? {
            match r {
                crate::session::Readopted::Adopted(id) => out.adopted.push(id),
                crate::session::Readopted::Orphaned(id) => out.orphaned.push(id),
            }
        }
        Ok(out)
    }
}

impl Inner {
    /// The sink of sessions no `SessionIo` started ([`Supervisor::set_events`]).
    pub(crate) fn events(&self) -> Arc<dyn EventSink> {
        lock(&self.events).clone()
    }

    /// Re-adopts the journal's orphaned sessions once per supervisor (§7.6).
    pub(crate) async fn readopt_once(self: &Arc<Self>) {
        let me = self.clone();
        self.readopted
            .get_or_init(|| async move {
                if let Err(e) = crate::session::readopt(&me).await {
                    tracing::warn!(error = %e, "re-adoption failed");
                }
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// fix/m3-small item 5: tools now start in `prefix_cwd` too (the T1 case
    /// `t1_wine_processes_start_on_a_mapped_drive`). For a program that names no cwd this is a
    /// regression guard: `session::default_cwd` chose `drive_c` (or the prefix before
    /// `wineboot -i`) already, and was only moved onto `prefix_cwd`.
    #[test]
    fn programs_without_a_cwd_start_on_c() {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        std::fs::create_dir_all(&pfx).unwrap();
        // Before `wineboot -i`: no drive exists yet, the prefix itself.
        assert_eq!(prefix_cwd(&pfx), pfx);
        std::fs::create_dir_all(pfx.join("drive_c")).unwrap();
        assert_eq!(prefix_cwd(&pfx), pfx.join("drive_c"));
    }

    #[test]
    fn bundle_executable_reads_the_plist_and_skips_the_ntdll_link() {
        let d = tempfile::tempdir().unwrap();
        let b = d.path().join("g.app");
        std::fs::create_dir_all(b.join("Contents/MacOS")).unwrap();
        std::fs::write(b.join("Contents/MacOS/game"), b"x").unwrap();
        std::fs::write(d.path().join("ntdll.so"), b"").unwrap();
        std::os::unix::fs::symlink(d.path().join("ntdll.so"), b.join("Contents/MacOS/ntdll.so"))
            .unwrap();
        assert_eq!(
            bundle_executable(&b).unwrap(),
            b.join("Contents/MacOS/game")
        );
        std::fs::write(
            b.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleExecutable</key>\n\t<string>game</string></dict></plist>",
        )
        .unwrap();
        assert_eq!(
            bundle_executable(&b).unwrap(),
            b.join("Contents/MacOS/game")
        );
        assert_eq!(
            program_for(
                &LaunchModel::NativeMac {
                    url: "steam://run/1".into()
                },
                &wtm_testkit::fixtures::sikarugir(d.path())
            )
            .unwrap_err()
            .kind,
            ErrorKind::Unsupported
        );
    }
}
