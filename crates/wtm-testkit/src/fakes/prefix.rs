//! `FakePrefixProcesses`: the supervisor's `PrefixProcesses` (and so `WineExec`) without
//! processes. It simulates prefixes, wineservers with linger, processes that run
//! [`Script`]s, the registry, ready probes, the stop ladder and server death, on tokio time (so
//! `#[tokio::test(start_paused = true)]` tests run deadlines instantly). Logs are real files.
//!
//! It follows the same rules as `fake-wine`: programs carrying `--fake <script>` run that script;
//! `testapps` names are imitated ([`script::known_app`]); `wineboot`, `reg`, `cmd /c` and
//! `taskkill` are builtins; per-program overrides come from [`FakePrefixProcesses::set_tool_script`]
//! (the in-process twin of `.fake-wine/script`). A spawned program with no script runs until it
//! is stopped, like a game.

use super::next_fake_pid;
use crate::fixtures;
use crate::registry::{RegStore, registry_ops};
use crate::script::{
    self, CRASH_EXIT, MSYNC_CLIENT_OFF, PAGE_FAULT, SERVER_DIED, SERVER_REGISTER_WAIT, Script, Step,
};
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use wtm_model::*;

/// An operation a test can make fail once ([`FakePrefixProcesses::fail_next`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FakeOp {
    Attach,
    EnsureServer,
    RunTool,
    Spawn,
    RegImport,
    Stop,
}

/// A simulated process's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeProcState {
    Running,
    Exited(i32),
    /// Ended by this signal number (15 terminate, 9 kill).
    Killed(i32),
}

/// A simulated process, as tests see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeProcess {
    pub pid: i32,
    pub prefix: PrefixId,
    /// The Windows program (`C:\…\Game.exe`).
    pub program: String,
    pub class: ProcClass,
    pub log: PathBuf,
    pub state: FakeProcState,
    /// A `window` step ran.
    pub window: bool,
    /// Crashed with WineDbg attached: ignores the graceful stop rung.
    pub debugger: bool,
    pub start_time: u64,
    /// The full environment it was started with.
    pub env: EnvSet,
}

impl FakeProcess {
    pub fn is_running(&self) -> bool {
        self.state == FakeProcState::Running
    }
}

#[derive(Debug, Clone)]
struct Server {
    pid: i32,
    start_time: u64,
    linger: Linger,
    /// Since when the server has had no live client.
    idle_since: Option<Instant>,
}

struct Pfx {
    prefix: InstalledPrefix,
    env: PrefixEnv,
    server: Option<Server>,
    registry: RegStore,
    tool_scripts: BTreeMap<String, Script>,
}

struct Entry {
    info: FakeProcess,
    task: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct State {
    prefixes: BTreeMap<PrefixId, Pfx>,
    procs: BTreeMap<i32, Entry>,
    sessions: BTreeMap<SessionId, Vec<i32>>,
    calls: Vec<String>,
    log_seq: u64,
    fail: BTreeMap<FakeOp, CoreError>,
    start_clock: u64,
}

impl State {
    fn pfx(&self, id: &PrefixId) -> Result<&Pfx, CoreError> {
        self.prefixes
            .get(id)
            .ok_or_else(|| CoreError::not_found(format!("no prefix {id}")))
    }

    fn pfx_mut(&mut self, id: &PrefixId) -> Result<&mut Pfx, CoreError> {
        self.prefixes
            .get_mut(id)
            .ok_or_else(|| CoreError::not_found(format!("no prefix {id}")))
    }

    fn take_fail(&mut self, op: FakeOp) -> Result<(), CoreError> {
        match self.fail.remove(&op) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn live_in(&self, prefix: &PrefixId) -> usize {
        self.procs
            .values()
            .filter(|e| &e.info.prefix == prefix && e.info.is_running())
            .count()
    }

    fn server_alive(&self, prefix: &PrefixId, now: Instant) -> bool {
        let Some(p) = self.prefixes.get(prefix) else {
            return false;
        };
        let Some(s) = &p.server else {
            return false;
        };
        if self.live_in(prefix) > 0 {
            return true;
        }
        match s.idle_since {
            None => true,
            Some(t) => now.duration_since(t) < Duration::from_secs(u64::from(s.linger.0)),
        }
    }

    /// Starts (or keeps) the prefix's server and returns it.
    fn ensure_server(
        &mut self,
        prefix: &PrefixId,
        linger: Linger,
        now: Instant,
    ) -> Result<Server, CoreError> {
        let alive = self.server_alive(prefix, now);
        self.start_clock += 1;
        let clock = self.start_clock;
        let p = self.pfx_mut(prefix)?;
        match (&mut p.server, alive) {
            (Some(s), true) => {
                s.linger = s.linger.max(linger);
                Ok(s.clone())
            }
            _ => {
                let s = Server {
                    pid: next_fake_pid(),
                    start_time: clock,
                    linger,
                    idle_since: Some(now),
                };
                p.server = Some(s.clone());
                Ok(s)
            }
        }
    }

    /// Records that a prefix may have gone idle (its server starts lingering).
    fn touch_idle(&mut self, prefix: &PrefixId, now: Instant) {
        let live = self.live_in(prefix);
        if let Some(p) = self.prefixes.get_mut(prefix)
            && let Some(s) = &mut p.server
        {
            if live == 0 {
                s.idle_since.get_or_insert(now);
            } else {
                s.idle_since = None;
            }
        }
    }

    fn end(&mut self, pid: i32, st: FakeProcState) {
        if let Some(e) = self.procs.get_mut(&pid) {
            if e.info.is_running() {
                e.info.state = st;
            }
            if let Some(t) = e.task.take() {
                t.abort();
            }
        }
    }
}

/// The supervisor's `PrefixProcesses`, simulated. Cheap to clone; clones share state.
#[derive(Clone)]
pub struct FakePrefixProcesses {
    state: Arc<Mutex<State>>,
    logs: PathBuf,
    session: UserSession,
    _tmp: Option<Arc<tempfile::TempDir>>,
}

fn lock(m: &Mutex<State>) -> MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn append_line(path: &Path, line: &str) {
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// What a tool or process runs.
enum Behaviour {
    Steps(Vec<Step>),
    Builtin(WineTool),
}

impl FakePrefixProcesses {
    /// An empty host whose tool logs go under `logs`.
    pub fn new(logs: impl Into<PathBuf>, session: UserSession) -> FakePrefixProcesses {
        FakePrefixProcesses {
            state: Arc::new(Mutex::new(State::default())),
            logs: logs.into(),
            session,
            _tmp: None,
        }
    }

    /// A host in a fresh temp dir with one registered scratch prefix (`s-fixture-<rt8>`) on the
    /// fixture Sikarugir runtime (msync). See [`FakePrefixProcesses::fixture_prefix`].
    pub fn fixture() -> Result<FakePrefixProcesses, CoreError> {
        let tmp = tempfile::tempdir().map_err(|e| CoreError::internal(e.to_string()))?;
        let root = tmp.path().to_path_buf();
        let mut host = FakePrefixProcesses::new(root.join("logs"), fixtures::test_session(&root));
        let rt = fixtures::sikarugir(&root.join("data"));
        let p = fixtures::scratch_prefix(&root.join("prefixes"), "fixture", &rt, SyncMode::Msync)?;
        host.register(p, &rt)?;
        host._tmp = Some(Arc::new(tmp));
        Ok(host)
    }

    /// The id of the prefix [`FakePrefixProcesses::fixture`] registers.
    pub fn fixture_prefix(&self) -> Option<PrefixId> {
        lock(&self.state).prefixes.keys().next().cloned()
    }

    /// Registers a prefix and the runtime it is bound to.
    pub fn register(
        &self,
        prefix: InstalledPrefix,
        runtime: &InstalledRuntime,
    ) -> Result<PrefixEnv, CoreError> {
        let env = PrefixEnv::new(&prefix, runtime, &runtime.requires)
            .map_err(|e| CoreError::invalid_input(e.to_string()))?;
        lock(&self.state).prefixes.insert(
            prefix.meta.id.clone(),
            Pfx {
                prefix,
                env: env.clone(),
                server: None,
                registry: RegStore::new(),
                tool_scripts: BTreeMap::new(),
            },
        );
        Ok(env)
    }

    /// Makes the next call of `op` fail with `err`.
    pub fn fail_next(&self, op: FakeOp, err: CoreError) {
        lock(&self.state).fail.insert(op, err);
    }

    /// Replaces a program's behaviour in `prefix` (`wineboot`, `reg`, `Game.exe`, or `*`).
    pub fn set_tool_script(
        &self,
        prefix: &PrefixId,
        program: &str,
        script: Script,
    ) -> Result<(), CoreError> {
        lock(&self.state)
            .pfx_mut(prefix)?
            .tool_scripts
            .insert(program.to_ascii_lowercase(), script);
        Ok(())
    }

    /// Every call so far, as short labels (`ensure_server s-…`, `run_tool wineboot -u`, …).
    pub fn calls(&self) -> Vec<String> {
        lock(&self.state).calls.clone()
    }

    /// Every process ever started.
    pub fn processes(&self) -> Vec<FakeProcess> {
        lock(&self.state)
            .procs
            .values()
            .map(|e| e.info.clone())
            .collect()
    }

    pub fn process(&self, pid: i32) -> Option<FakeProcess> {
        lock(&self.state).procs.get(&pid).map(|e| e.info.clone())
    }

    /// Running processes in every prefix.
    pub fn live_count(&self) -> usize {
        lock(&self.state)
            .procs
            .values()
            .filter(|e| e.info.is_running())
            .count()
    }

    /// Whether `prefix`'s server is up (started, and either busy or within its linger).
    pub fn server_running(&self, prefix: &PrefixId) -> bool {
        lock(&self.state).server_alive(prefix, Instant::now())
    }

    /// A copy of `prefix`'s registry.
    pub fn registry(&self, prefix: &PrefixId) -> Result<RegStore, CoreError> {
        Ok(lock(&self.state).pfx(prefix)?.registry.clone())
    }

    /// Writes a registry value as a program in the prefix would (Steam setting `ActiveUser`).
    pub fn set_registry(&self, prefix: &PrefixId, op: &RegOp) -> Result<(), CoreError> {
        lock(&self.state).pfx_mut(prefix)?.registry.apply(op);
        Ok(())
    }

    /// Associates a started process with a session, for `StopTarget::Session`.
    pub fn bind_session(&self, session: SessionId, pid: i32) {
        lock(&self.state)
            .sessions
            .entry(session)
            .or_default()
            .push(pid);
    }

    /// Kills `prefix`'s wineserver under its clients (the WP-0R.4 failure): the clients stay up as
    /// orphans and their logs get Wine's `server_register_wait` errors.
    pub fn kill_server(&self, prefix: &PrefixId) -> Result<(), CoreError> {
        let mut st = lock(&self.state);
        st.pfx_mut(prefix)?.server = None;
        let logs: Vec<PathBuf> = st
            .procs
            .values()
            .filter(|e| &e.info.prefix == prefix && e.info.is_running())
            .map(|e| e.info.log.clone())
            .collect();
        drop(st);
        append_line(&self.logs.join("wineserver.log"), SERVER_DIED);
        for l in logs {
            for _ in 0..5 {
                append_line(&l, SERVER_REGISTER_WAIT);
            }
        }
        Ok(())
    }

    fn next_log(&self, label: &str) -> PathBuf {
        let mut st = lock(&self.state);
        st.log_seq += 1;
        let safe: String = label
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        self.logs.join(format!("{:04}-{safe}.log", st.log_seq))
    }

    /// The steps a Windows program runs: a per-program override, a `--fake` script, a
    /// `testapps` imitation, or `default`.
    fn steps_for(pfx: &Pfx, program: &DosPath, args: &[String], default: Vec<Step>) -> Vec<Step> {
        let name = script::file_name(program.as_str()).to_ascii_lowercase();
        if let Some(s) = pfx
            .tool_scripts
            .get(&name)
            .or_else(|| pfx.tool_scripts.get("*"))
        {
            return s.steps.clone();
        }
        match Script::from_args(args) {
            Some(Ok(s)) => s.steps,
            Some(Err(e)) => vec![Step::Eprint(format!("fake: {e}")), Step::Exit(2)],
            None => script::known_app(program.as_str(), args)
                .map(|s| s.steps)
                .unwrap_or(default),
        }
    }

    fn behaviour(pfx: &Pfx, tool: &WineTool) -> Behaviour {
        match tool {
            WineTool::Exe { program, args } => Behaviour::Steps(Self::steps_for(
                pfx,
                program,
                args,
                vec![Step::Print(format!("fake: ran {program}")), Step::Exit(0)],
            )),
            other => {
                let name = other.argv().first().cloned().unwrap_or_default();
                match pfx
                    .tool_scripts
                    .get(&name)
                    .or_else(|| pfx.tool_scripts.get("*"))
                {
                    Some(s) => Behaviour::Steps(s.steps.clone()),
                    None => Behaviour::Builtin(other.clone()),
                }
            }
        }
    }

    /// Runs steps for a tool (inline) or a process (in its task). Never returns for `hang`.
    async fn exec(
        &self,
        prefix: PrefixId,
        pid: i32,
        env: EnvSet,
        log: PathBuf,
        steps: Vec<Step>,
    ) -> i32 {
        for step in steps {
            match step {
                Step::Print(t) | Step::Eprint(t) => append_line(&log, &t),
                Step::PrintEnv(k) => {
                    append_line(&log, &format!("{k}={}", env.get(&k).unwrap_or("<unset>")))
                }
                Step::Hud(n) => {
                    for l in script::hud_lines(n, u32::try_from(pid).unwrap_or(0)) {
                        append_line(&log, &l);
                    }
                }
                Step::MsyncError => {
                    append_line(&log, MSYNC_CLIENT_OFF);
                    return 1;
                }
                Step::Crash => {
                    append_line(&log, PAGE_FAULT);
                    if script::winedbg_disabled(env.get("WINEDLLOVERRIDES")) {
                        return CRASH_EXIT;
                    }
                    self.mark_debugger(pid);
                    std::future::pending::<()>().await;
                }
                Step::WinedbgHang => {
                    append_line(&log, PAGE_FAULT);
                    self.mark_debugger(pid);
                    std::future::pending::<()>().await;
                }
                Step::Sleep(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
                Step::Hang => std::future::pending::<()>().await,
                Step::Window => {
                    if let Some(e) = lock(&self.state).procs.get_mut(&pid) {
                        e.info.window = true;
                    }
                }
                Step::Child(steps) => {
                    let child = self.start_process(
                        &prefix,
                        script::FAKE_CHILD_EXE.to_owned(),
                        ProcClass::Tool,
                        env.clone(),
                        log.clone(),
                        steps,
                    );
                    append_line(&log, &format!("fake-child pid={child}"));
                }
                Step::Exit(n) => return n,
            }
        }
        0
    }

    fn mark_debugger(&self, pid: i32) {
        if let Some(e) = lock(&self.state).procs.get_mut(&pid) {
            e.info.debugger = true;
        }
    }

    /// Starts a simulated process running `steps`; returns its pid.
    fn start_process(
        &self,
        prefix: &PrefixId,
        program: String,
        class: ProcClass,
        env: EnvSet,
        log: PathBuf,
        steps: Vec<Step>,
    ) -> i32 {
        let pid = next_fake_pid();
        {
            let mut st = lock(&self.state);
            st.start_clock += 1;
            let start_time = st.start_clock;
            st.procs.insert(
                pid,
                Entry {
                    info: FakeProcess {
                        pid,
                        prefix: prefix.clone(),
                        program,
                        class,
                        log: log.clone(),
                        state: FakeProcState::Running,
                        window: false,
                        debugger: false,
                        start_time,
                        env: env.clone(),
                    },
                    task: None,
                },
            );
            st.touch_idle(prefix, Instant::now());
        }
        let me = self.clone();
        let pfx = prefix.clone();
        let task = tokio::spawn(async move {
            let code = me.exec(pfx.clone(), pid, env, log, steps).await;
            let mut st = lock(&me.state);
            if let Some(e) = st.procs.get_mut(&pid) {
                if e.info.is_running() {
                    e.info.state = FakeProcState::Exited(code);
                }
                e.task = None;
            }
            st.touch_idle(&pfx, Instant::now());
        });
        let mut st = lock(&self.state);
        match st.procs.get_mut(&pid) {
            Some(e) if e.info.is_running() => e.task = Some(task),
            _ => task.abort(),
        }
        pid
    }

    async fn builtin(&self, prefix: &PrefixId, tool: &WineTool, log: &Path) -> i32 {
        match tool {
            WineTool::Wineboot(_) => {
                let pfx = lock(&self.state).pfx(prefix).map(|p| p.prefix.pfx.clone());
                match pfx {
                    Ok(p) => match crate::fakewine::init_prefix(p.as_path()) {
                        Ok(()) => 0,
                        Err(e) => {
                            append_line(log, &format!("wineboot: {e}"));
                            1
                        }
                    },
                    Err(_) => 1,
                }
            }
            WineTool::Reg(cmd) => {
                let mut st = lock(&self.state);
                let Ok(p) = st.pfx_mut(prefix) else {
                    return 1;
                };
                let pfx = p.prefix.pfx.clone();
                let reader = move |dos: &str| {
                    crate::fakewine::dos_to_unix(pfx.as_path(), dos)
                        .and_then(|f| std::fs::read(f).ok())
                };
                let (code, text) = p.registry.run(cmd, &reader);
                drop(st);
                for l in text.lines() {
                    append_line(log, l);
                }
                code
            }
            WineTool::Cmd(args) => {
                let words: Vec<&str> = args.iter().map(String::as_str).collect();
                match words.first().map(|w| w.to_ascii_lowercase()) {
                    Some(w) if w == "exit" => {
                        words.get(1).and_then(|n| n.parse().ok()).unwrap_or(0)
                    }
                    Some(w) if w == "echo" => {
                        append_line(log, &words[1..].join(" "));
                        0
                    }
                    _ => 0,
                }
            }
            WineTool::Taskkill(name) => {
                let mut st = lock(&self.state);
                let pids: Vec<i32> = st
                    .procs
                    .values()
                    .filter(|e| {
                        &e.info.prefix == prefix
                            && e.info.is_running()
                            && !e.info.debugger
                            && script::file_name(&e.info.program).eq_ignore_ascii_case(name)
                    })
                    .map(|e| e.info.pid)
                    .collect();
                for p in &pids {
                    st.end(*p, FakeProcState::Exited(0));
                }
                st.touch_idle(prefix, Instant::now());
                drop(st);
                if pids.is_empty() {
                    append_line(log, &format!("ERROR: The process \"{name}\" not found."));
                    128
                } else {
                    append_line(log, &format!("SUCCESS: closed \"{name}\""));
                    0
                }
            }
            WineTool::Winetricks(verbs) => {
                append_line(log, &format!("winetricks -q {}", verbs.join(" ")));
                0
            }
            WineTool::Exe { .. } => 0,
        }
    }

    fn select(
        &self,
        st: &State,
        prefix: &PrefixId,
        target: &StopTarget,
    ) -> Result<Vec<i32>, CoreError> {
        let running = |pid: &i32| {
            st.procs
                .get(pid)
                .is_some_and(|e| &e.info.prefix == prefix && e.info.is_running())
        };
        Ok(match target {
            StopTarget::Session { session } => st
                .sessions
                .get(session)
                .ok_or_else(|| CoreError::not_found(format!("no session {session}")))?
                .iter()
                .copied()
                .filter(running)
                .collect(),
            StopTarget::GameClass => st
                .procs
                .values()
                .filter(|e| {
                    &e.info.prefix == prefix
                        && e.info.is_running()
                        && e.info.class == ProcClass::Game
                })
                .map(|e| e.info.pid)
                .collect(),
            StopTarget::All => st
                .procs
                .values()
                .filter(|e| &e.info.prefix == prefix && e.info.is_running())
                .map(|e| e.info.pid)
                .collect(),
        })
    }
}

fn elapsed_millis(since: Instant) -> Millis {
    Millis::from(since.elapsed())
}

#[async_trait]
impl WineExec for FakePrefixProcesses {
    async fn run_tool(
        &self,
        prefix: &PrefixHandle,
        tool: WineTool,
        deadline: Duration,
    ) -> Result<ToolOutput, CoreError> {
        let id = prefix.id().clone();
        let (env, behaviour) = {
            let mut st = lock(&self.state);
            st.take_fail(FakeOp::RunTool)?;
            st.calls.push(format!("run_tool {} {}", id, tool.label()));
            let p = st.pfx(&id)?;
            if p.env != *prefix.env() {
                return Err(CoreError::invalid_input(format!(
                    "handle for {id} does not match its environment"
                )));
            }
            let env = p
                .env
                .compose(&self.session, &EnvSet::new())
                .map_err(|e| CoreError::invalid_input(e.to_string()))?;
            let b = Self::behaviour(p, &tool);
            st.ensure_server(&id, Linger::GAME, Instant::now())?;
            (env, b)
        };
        let log = self.next_log(&tool.label());
        append_line(&log, &format!("# {}", tool.argv().join(" ")));
        let started = Instant::now();
        let fut = async {
            match behaviour {
                Behaviour::Steps(steps) => self.exec(id.clone(), 0, env, log.clone(), steps).await,
                Behaviour::Builtin(t) => self.builtin(&id, &t, &log).await,
            }
        };
        let r = tokio::time::timeout(deadline, fut).await;
        lock(&self.state).touch_idle(&id, Instant::now());
        let log = fixtures::unix_path(&log)?;
        Ok(match r {
            Ok(code) => ToolOutput {
                code,
                log,
                elapsed: elapsed_millis(started),
                timed_out: false,
            },
            Err(_) => ToolOutput {
                code: -1,
                log,
                elapsed: elapsed_millis(started),
                timed_out: true,
            },
        })
    }
}

#[async_trait]
impl PrefixProcesses for FakePrefixProcesses {
    async fn attach(
        &self,
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
    ) -> Result<PrefixHandle, CoreError> {
        {
            let mut st = lock(&self.state);
            st.take_fail(FakeOp::Attach)?;
            st.calls.push(format!("attach {}", prefix.meta.id));
            // Attaching a known prefix again keeps its server, processes and registry.
            if let Some(p) = st.prefixes.get(&prefix.meta.id)
                && p.prefix == *prefix
            {
                return PrefixHandle::new(&p.prefix, p.env.clone())
                    .map_err(|e| CoreError::invalid_input(e.to_string()));
            }
        }
        let env = self.register(prefix.clone(), runtime)?;
        PrefixHandle::new(prefix, env).map_err(|e| CoreError::invalid_input(e.to_string()))
    }

    async fn ensure_server(
        &self,
        prefix: &PrefixId,
        linger: Linger,
    ) -> Result<PrefixHandle, CoreError> {
        let mut st = lock(&self.state);
        st.take_fail(FakeOp::EnsureServer)?;
        st.calls
            .push(format!("ensure_server {prefix} {}", linger.arg()));
        st.ensure_server(prefix, linger, Instant::now())?;
        let p = st.pfx(prefix)?;
        PrefixHandle::new(&p.prefix, p.env.clone()).map_err(|e| CoreError::internal(e.to_string()))
    }

    async fn spawn(&self, spec: ProcessSpec, io: &SessionIo) -> Result<StartedProcess, CoreError> {
        if io.cancel.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        match &spec.launch_model {
            LaunchModel::NativeMac { .. } | LaunchModel::External { .. } => {
                return Err(CoreError::unsupported(format!(
                    "{} is not started in a prefix",
                    spec.launch_model.key()
                )));
            }
            _ => {}
        }
        let (env, steps, server) = {
            let mut st = lock(&self.state);
            st.take_fail(FakeOp::Spawn)?;
            st.calls
                .push(format!("spawn {} {}", spec.prefix, spec.program.exe));
            let p = st.pfx(&spec.prefix)?;
            let env = p
                .env
                .compose(&self.session, &spec.extra_env)
                .map_err(|e| CoreError::invalid_input(e.to_string()))?;
            // A program with no script runs until it is stopped, like a game.
            let steps = Self::steps_for(
                p,
                &spec.program.exe,
                &spec.program.args,
                vec![
                    Step::Print(format!("fake: started {}", spec.program.exe)),
                    Step::Hang,
                ],
            );
            let server = st.ensure_server(&spec.prefix, Linger::GAME, Instant::now())?;
            (env, steps, server)
        };
        let log = spec.log.as_path().to_path_buf();
        let pid = self.start_process(
            &spec.prefix,
            spec.program.exe.as_str().to_owned(),
            spec.class,
            env,
            log.clone(),
            steps,
        );
        let started = Instant::now();
        let deadline = spec.ready_deadline.as_duration();
        loop {
            let (ready, exited) = {
                let st = lock(&self.state);
                let Some(e) = st.procs.get(&pid) else {
                    return Err(CoreError::internal("the process vanished"));
                };
                let ready = match &spec.ready {
                    ReadyProbe::None => true,
                    ReadyProbe::Window => e.info.window,
                    ReadyProbe::LogLine { contains } => {
                        std::fs::read_to_string(&log).is_ok_and(|t| t.contains(contains.as_str()))
                    }
                    ReadyProbe::Registry { check } => {
                        st.pfx(&spec.prefix).is_ok_and(|p| p.registry.check(check))
                    }
                };
                (ready, (!e.info.is_running()).then_some(e.info.state))
            };
            if ready {
                break;
            }
            if let Some(state) = exited {
                return Err(CoreError::internal(format!(
                    "{} exited before it was ready ({state:?})",
                    spec.program.exe
                )));
            }
            if started.elapsed() >= deadline {
                let mut st = lock(&self.state);
                st.end(pid, FakeProcState::Killed(9));
                st.touch_idle(&spec.prefix, Instant::now());
                return Err(CoreError::timeout(format!(
                    "{} was not ready within {} ms",
                    spec.program.exe, spec.ready_deadline.0
                )));
            }
            tokio::select! {
                () = io.cancel.cancelled() => {
                    let mut st = lock(&self.state);
                    st.end(pid, FakeProcState::Killed(9));
                    st.touch_idle(&spec.prefix, Instant::now());
                    return Err(CoreError::cancelled());
                }
                () = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
        let start_time = self.process(pid).map(|p| p.start_time).unwrap_or(0);
        Ok(StartedProcess {
            pid,
            pgid: pid,
            start_time,
            wineserver: ProcRef {
                pid: server.pid,
                start_time: server.start_time,
            },
            log: spec.log,
        })
    }

    async fn reg_import(&self, prefix: &PrefixId, ops: &[PrefixOp]) -> Result<(), CoreError> {
        let mut st = lock(&self.state);
        st.take_fail(FakeOp::RegImport)?;
        st.calls.push(format!("reg_import {prefix} {}", ops.len()));
        let regs = registry_ops(ops).map_err(|op| {
            CoreError::invalid_input(format!("reg_import takes registry ops only, got {op:?}"))
        })?;
        st.ensure_server(prefix, Linger::GAME, Instant::now())?;
        let p = st.pfx_mut(prefix)?;
        for r in &regs {
            p.registry.apply(r);
        }
        Ok(())
    }

    async fn stop(
        &self,
        prefix: &PrefixId,
        target: StopTarget,
        mode: StopMode,
    ) -> Result<(), CoreError> {
        let mut st = lock(&self.state);
        st.take_fail(FakeOp::Stop)?;
        st.calls.push(format!("stop {prefix} {target:?} {mode:?}"));
        st.pfx(prefix)?;
        let pids = self.select(&st, prefix, &target)?;
        for pid in pids {
            let debugger = st.procs.get(&pid).is_some_and(|e| e.info.debugger);
            match mode {
                // WM_CLOSE: a process held by WineDbg never answers it.
                StopMode::Graceful if debugger => {}
                StopMode::Graceful => st.end(pid, FakeProcState::Exited(0)),
                StopMode::Terminate => st.end(pid, FakeProcState::Killed(15)),
                StopMode::Kill => st.end(pid, FakeProcState::Killed(9)),
            }
        }
        if mode == StopMode::Kill && target == StopTarget::All {
            st.pfx_mut(prefix)?.server = None;
        }
        st.touch_idle(prefix, Instant::now());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(
        host: &FakePrefixProcesses,
        prefix: &PrefixId,
        program: Program,
        ready: ReadyProbe,
    ) -> ProcessSpec {
        ProcessSpec {
            prefix: prefix.clone(),
            program,
            extra_env: EnvSet::new(),
            launch_model: LaunchModel::Plain,
            class: ProcClass::Game,
            qos: Qos::UserInteractive,
            log: fixtures::path(host.logs.join(format!("game-{}.log", next_fake_pid()))),
            ready,
            ready_deadline: Millis::from_secs(5),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn server_lingers_then_exits() {
        let host = FakePrefixProcesses::fixture().unwrap();
        let id = host.fixture_prefix().unwrap();
        let h = host.ensure_server(&id, Linger::GAME).await.unwrap();
        assert!(host.server_running(&id));
        let out = host
            .run_tool(&h, Script::exits_with(0).tool(), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(out.code, 0);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(host.server_running(&id));
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!host.server_running(&id));
    }

    #[tokio::test(start_paused = true)]
    async fn crash_exits_with_winedbg_disabled_and_hangs_otherwise() {
        let host = FakePrefixProcesses::fixture().unwrap();
        let id = host.fixture_prefix().unwrap();
        let h = host.ensure_server(&id, Linger::GAME).await.unwrap();
        // The base overrides disable winedbg (§11.3), so a crash exits 5 at once.
        let out = host
            .run_tool(&h, Script::new().crash().tool(), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!((out.code, out.timed_out), (CRASH_EXIT, false));
        // A recipe's own WINEDLLOVERRIDES is merged onto the base, so WineDbg stays disabled and
        // the crash still exits at once (PrefixEnv::compose).
        let mut extra = EnvSet::new();
        extra
            .set("WINEDLLOVERRIDES", "d3d11=n,b", EnvSource::Plan)
            .unwrap();
        let mut s = spec(
            &host,
            &id,
            Script::new().crash().program(),
            ReadyProbe::None,
        );
        s.extra_env = extra;
        let io = crate::fakes::recording_session_io(host.logs.as_path())
            .unwrap()
            .0;
        let p = host.spawn(s, &io).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let crashed = host.process(p.pid).unwrap();
        assert_eq!(crashed.state, FakeProcState::Exited(CRASH_EXIT));
        assert_eq!(
            crashed.env.get("WINEDLLOVERRIDES"),
            Some("d3d11=n,b;winedbg.exe,winemenubuilder.exe=d")
        );
        // With WineDbg attached anyway, the process hangs in the debugger and ignores the graceful
        // rung.
        let s = spec(
            &host,
            &id,
            Script::new().winedbg_hang().program(),
            ReadyProbe::None,
        );
        let p = host.spawn(s, &io).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(host.process(p.pid).unwrap().debugger);
        host.stop(&id, StopTarget::GameClass, StopMode::Graceful)
            .await
            .unwrap();
        assert!(host.process(p.pid).unwrap().is_running());
        host.stop(&id, StopTarget::GameClass, StopMode::Terminate)
            .await
            .unwrap();
        assert_eq!(
            host.process(p.pid).unwrap().state,
            FakeProcState::Killed(15)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn ready_probes_and_children() {
        let host = FakePrefixProcesses::fixture().unwrap();
        let id = host.fixture_prefix().unwrap();
        let io = crate::fakes::recording_session_io(host.logs.as_path())
            .unwrap()
            .0;
        // Window probe.
        let s = spec(
            &host,
            &id,
            Script::new().sleep_ms(300).window().hang().program(),
            ReadyProbe::Window,
        );
        let p = host.spawn(s, &io).await.unwrap();
        assert!(host.process(p.pid).unwrap().window);
        // Registry probe: Steam's ActiveUser gate.
        let s = spec(
            &host,
            &id,
            Script::hangs().program(),
            ReadyProbe::steam_active_user(),
        );
        let host2 = host.clone();
        let id2 = id.clone();
        let setter = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            host2
                .set_registry(
                    &id2,
                    &RegOp {
                        hive: Hive::User,
                        key: "Software\\Valve\\Steam\\ActiveProcess".into(),
                        value: "ActiveUser".into(),
                        data: Some(RegData::Dword(42)),
                    },
                )
                .unwrap();
        });
        host.spawn(s, &io).await.unwrap();
        setter.await.unwrap();
        // A child outlives its parent until the prefix is killed.
        let s = spec(
            &host,
            &id,
            Script::new().child(Script::hangs()).exit(0).program(),
            ReadyProbe::None,
        );
        host.spawn(s, &io).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            host.processes()
                .iter()
                .any(|p| p.program == script::FAKE_CHILD_EXE && p.is_running())
        );
        host.stop(&id, StopTarget::All, StopMode::Kill)
            .await
            .unwrap();
        assert_eq!(host.live_count(), 0);
        assert!(!host.server_running(&id));
    }

    #[tokio::test(start_paused = true)]
    async fn builtins_and_failure_injection() {
        let host = FakePrefixProcesses::fixture().unwrap();
        let id = host.fixture_prefix().unwrap();
        let h = host.ensure_server(&id, Linger::WARM).await.unwrap();
        let add = WineTool::Reg(RegCmd::Add {
            op: RegOp {
                hive: Hive::User,
                key: "Software\\Wine".into(),
                value: "X".into(),
                data: Some(RegData::Sz("1".into())),
            },
        });
        assert_eq!(
            host.run_tool(&h, add, Duration::from_secs(1))
                .await
                .unwrap()
                .code,
            0
        );
        assert!(
            host.registry(&id)
                .unwrap()
                .get("HKEY_CURRENT_USER\\Software\\Wine", "x")
                .is_some()
        );
        let cmd = WineTool::Cmd(vec!["exit".into(), "7".into()]);
        assert_eq!(
            host.run_tool(&h, cmd, Duration::from_secs(1))
                .await
                .unwrap()
                .code,
            7
        );
        let boot = WineTool::Wineboot(WinebootMode::Init);
        assert_eq!(
            host.run_tool(&h, boot, Duration::from_secs(1))
                .await
                .unwrap()
                .code,
            0
        );
        assert!(h.pfx().as_path().join("drive_c/windows/system32").is_dir());
        host.set_tool_script(&id, "wineboot", Script::hangs())
            .unwrap();
        let out = host
            .run_tool(
                &h,
                WineTool::Wineboot(WinebootMode::Update),
                Duration::from_secs(3),
            )
            .await
            .unwrap();
        assert!(out.timed_out);
        assert_eq!(out.elapsed, Millis(3000));
        host.fail_next(FakeOp::EnsureServer, CoreError::busy("x"));
        assert_eq!(
            host.ensure_server(&id, Linger::GAME)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Busy
        );
        assert!(host.ensure_server(&id, Linger::GAME).await.is_ok());
        let tk = host
            .run_tool(
                &h,
                WineTool::Taskkill("nothing.exe".into()),
                Duration::from_secs(1),
            )
            .await
            .unwrap();
        assert_eq!(tk.code, 128);
        assert!(host.calls().iter().any(|c| c.starts_with("ensure_server")));
        host.kill_server(&id).unwrap();
        assert!(!host.server_running(&id));
    }
}
