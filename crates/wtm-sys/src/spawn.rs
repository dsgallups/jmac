//! `posix_spawn` with QoS, `SETPGROUP`, `CLOEXEC_DEFAULT`, `addchdir`, file-backed fds (§7.3).
//!
//! Owner: WP-1.4 (Platform) in M1; WP-6.4/6.5 later. Pre-declared empty by WP-0.1.
//!
//! Rust's `Command` cannot set a QoS class, so games and Wine tools start here (ARCHITECTURE
//! §7.3, CLAUDE.md "Async"):
//!
//! - the program and its environment come only from a [`GuardedExec`] (the SIP guard has run);
//!   `envp` is exactly that environment, argv\[0\] is the program path (for a shim, the loader
//!   clone inside the bundle, which gives the game its identity, §11.2);
//! - QoS [M WP-1.4]: `posix_spawnattr_set_qos_class_np` sets a *ceiling* and accepts only
//!   utility, background and maintenance (user-interactive is `EINVAL`), and a child does not
//!   inherit the spawning thread's QoS (it starts at the default base priority 31 either way).
//!   So `Qos::UserInteractive`/`UserInitiated` spawn the child unclamped (what "games are never
//!   spawned from a background worker" protects), while `Utility`/`Background` clamp it;
////! - `POSIX_SPAWN_SETPGROUP` (own process group, so a stop ladder can `killpg` the tree);
//! - `POSIX_SPAWN_CLOEXEC_DEFAULT`: the child gets stdin/stdout/stderr and nothing else;
//! - `POSIX_SPAWN_SETSIGDEF`/`SETSIGMASK`: default dispositions and an empty mask, whatever the
//!   parent ignores (Rust ignores `SIGPIPE`);
//! - `posix_spawn_file_actions_addchdir_np` for the working directory;
//! - stdin `/dev/null`; stdout and stderr opened `O_APPEND` on a log file (one open, `dup2`'d, so
//!   lines interleave in order). Never a pipe: games outlive wintomac.
//!
//! [`run_captured`] is the deadline-bounded tool runner the rest of the crate uses (`codesign`,
//! `lsregister`): its output goes to unlinked temporary files, so no pipe can fill up.

use crate::kqueue::Kqueue;
use std::ffi::CString;
use std::io::{self, Read, Seek};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::{Duration, Instant};
use wtm_model::{EnvSet, EnvSource, GuardedExec, ProcRef, Qos, UnixPath};

/// Where a standard stream goes.
#[derive(Debug)]
pub enum Stdio {
    /// `/dev/null`.
    Null,
    /// Opened `O_WRONLY | O_CREAT | O_APPEND` (mode 0644) in the child; created if missing.
    AppendFile(PathBuf),
    /// Duplicated from a descriptor the caller keeps (closed in the parent after the spawn).
    Fd(OwnedFd),
    /// The parent's own descriptor for this stream (tests and interactive tools only).
    Inherit,
}

/// How to spawn.
#[derive(Debug)]
pub struct SpawnOptions {
    pub qos: Qos,
    /// Start a new process group led by the child (`POSIX_SPAWN_SETPGROUP`, pgid = pid).
    pub new_process_group: bool,
    pub stdin: Stdio,
    pub stdout: Stdio,
    /// `None`: the same file as stdout (one open, `dup2`'d).
    pub stderr: Option<Stdio>,
}

impl SpawnOptions {
    /// A game or long-lived Wine process (§7.3): user-interactive, own process group, stdin
    /// `/dev/null`, stdout and stderr appended to `log`.
    pub fn game(log: impl Into<PathBuf>) -> SpawnOptions {
        SpawnOptions {
            qos: Qos::UserInteractive,
            new_process_group: true,
            stdin: Stdio::Null,
            stdout: Stdio::AppendFile(log.into()),
            stderr: None,
        }
    }

    /// A bounded tool run at `qos`, its output appended to `log`.
    pub fn tool(qos: Qos, log: impl Into<PathBuf>) -> SpawnOptions {
        SpawnOptions {
            qos,
            ..SpawnOptions::game(log)
        }
    }
}

/// A signal the supervisor sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
    Int,
    Hup,
    Stop,
    Cont,
}

impl Signal {
    fn raw(self) -> libc::c_int {
        match self {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
            Signal::Int => libc::SIGINT,
            Signal::Hup => libc::SIGHUP,
            Signal::Stop => libc::SIGSTOP,
            Signal::Cont => libc::SIGCONT,
        }
    }
}

/// Sends `sig` to one process. `ESRCH` (already gone) is not an error.
pub fn kill(pid: i32, sig: Signal) -> io::Result<()> {
    if pid <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pid must be > 0",
        ));
    }
    // SAFETY: kill(2) with a positive pid and a valid signal.
    if unsafe { libc::kill(pid, sig.raw()) } < 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::ESRCH) {
            return Err(e);
        }
    }
    Ok(())
}

/// Sends `sig` to a whole process group. `ESRCH` (empty group) is not an error.
pub fn killpg(pgid: i32, sig: Signal) -> io::Result<()> {
    if pgid <= 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pgid must be > 1",
        ));
    }
    // SAFETY: killpg(2) with a group id > 1 and a valid signal.
    if unsafe { libc::killpg(pgid, sig.raw()) } < 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::ESRCH) {
            return Err(e);
        }
    }
    Ok(())
}

/// A spawned child. Dropping it neither kills nor reaps it (a game outlives the handle); call
/// [`Child::wait`] or [`Child::try_wait`] to reap it.
#[derive(Debug)]
pub struct Child {
    pid: i32,
    pgid: i32,
    start_time: u64,
    status: Option<ExitStatus>,
}

impl Child {
    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// The child's process group (its own pid with `new_process_group`).
    pub fn pgid(&self) -> i32 {
        self.pgid
    }

    /// Microseconds since the epoch, from `proc_pidinfo`.
    pub fn start_time(&self) -> u64 {
        self.start_time
    }

    pub fn proc_ref(&self) -> ProcRef {
        ProcRef {
            pid: self.pid,
            start_time: self.start_time,
        }
    }

    fn waitpid(&mut self, flags: libc::c_int) -> io::Result<Option<ExitStatus>> {
        if let Some(s) = self.status {
            return Ok(Some(s));
        }
        loop {
            let mut st: libc::c_int = 0;
            // SAFETY: waitpid on our own child with a valid out-pointer.
            let rc = unsafe { libc::waitpid(self.pid, &mut st, flags) };
            if rc < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            if rc == 0 {
                return Ok(None);
            }
            let s = ExitStatus::from_raw(st);
            self.status = Some(s);
            return Ok(Some(s));
        }
    }

    /// Reaps the child if it has exited.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.waitpid(libc::WNOHANG)
    }

    /// Blocks until the child exits.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        loop {
            if let Some(s) = self.waitpid(0)? {
                return Ok(s);
            }
        }
    }

    /// Waits up to `timeout` (kqueue `NOTE_EXIT`, re-checked every [`crate::kqueue::RECHECK`]);
    /// `Ok(None)` at the timeout.
    pub fn wait_timeout(&mut self, timeout: Duration) -> io::Result<Option<ExitStatus>> {
        if let Some(s) = self.try_wait()? {
            return Ok(Some(s));
        }
        let deadline = Instant::now() + timeout;
        let kq = Kqueue::new()?;
        if !kq.watch_exit(self.pid)? {
            // ESRCH for our own unreaped child: it is exiting and not yet a zombie, so
            // `waitpid(WNOHANG)` still says "running" for a moment [M WP-1.4]. Poll briefly.
            loop {
                if let Some(s) = self.try_wait()? {
                    return Ok(Some(s));
                }
                if Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        loop {
            if let Some(s) = self.try_wait()? {
                return Ok(Some(s));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            // Bounded slices: a child that was already exiting when the watch was added gets no
            // NOTE_EXIT [M WP-1.4] (see `kqueue::Kqueue::watch_exit`), so re-check its state.
            kq.wait(Some(left.min(crate::kqueue::RECHECK)))?;
        }
    }

    /// Sends `sig` to the child.
    pub fn signal(&self, sig: Signal) -> io::Result<()> {
        if self.status.is_some() {
            return Ok(());
        }
        kill(self.pid, sig)
    }

    /// Sends `sig` to the child's whole process group (needs `new_process_group`).
    pub fn signal_group(&self, sig: Signal) -> io::Result<()> {
        if self.pgid == self.pid {
            killpg(self.pgid, sig)
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the child does not lead its own process group",
            ))
        }
    }
}

fn cstr(s: &str, what: &str) -> io::Result<CString> {
    CString::new(s).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{what} contains a NUL byte"),
        )
    })
}

fn check(rc: libc::c_int, what: &str) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        let e = io::Error::from_raw_os_error(rc);
        Err(io::Error::new(e.kind(), format!("{what}: {e}")))
    }
}

/// Owns the spawn attributes and file actions so they are destroyed on every path.
struct Spawner {
    attr: libc::posix_spawnattr_t,
    fa: libc::posix_spawn_file_actions_t,
    attr_init: bool,
    fa_init: bool,
}

impl Spawner {
    fn new() -> io::Result<Spawner> {
        let mut s = Spawner {
            attr: std::ptr::null_mut(),
            fa: std::ptr::null_mut(),
            attr_init: false,
            fa_init: false,
        };
        // SAFETY: init on a fresh, writable attribute object.
        check(
            unsafe { libc::posix_spawnattr_init(&mut s.attr) },
            "posix_spawnattr_init",
        )?;
        s.attr_init = true;
        // SAFETY: init on a fresh, writable file-actions object.
        check(
            unsafe { libc::posix_spawn_file_actions_init(&mut s.fa) },
            "posix_spawn_file_actions_init",
        )?;
        s.fa_init = true;
        Ok(s)
    }
}

impl Drop for Spawner {
    fn drop(&mut self) {
        // SAFETY: each object is destroyed once, and only if it was initialised.
        unsafe {
            if self.fa_init {
                libc::posix_spawn_file_actions_destroy(&mut self.fa);
            }
            if self.attr_init {
                libc::posix_spawnattr_destroy(&mut self.attr);
            }
        }
    }
}

unsafe extern "C" {
    // <spawn.h> (macOS 10.7+); not bound by libc.
    fn posix_spawn_file_actions_addinherit_np(
        actions: *mut libc::posix_spawn_file_actions_t,
        fd: libc::c_int,
    ) -> libc::c_int;
}

/// The C strings the child's file actions borrow (alive until the spawn returns).
struct StreamPlan {
    paths: Vec<CString>,
}

fn plan_stream(
    sp: &mut Spawner,
    plan: &mut StreamPlan,
    target: libc::c_int,
    how: &Stdio,
) -> io::Result<()> {
    match how {
        Stdio::Null => {
            let p = cstr("/dev/null", "path")?;
            let flags = if target == 0 {
                libc::O_RDONLY
            } else {
                libc::O_WRONLY
            };
            // SAFETY: the file-actions object is initialised; `p` lives in `plan` until spawn.
            check(
                unsafe {
                    libc::posix_spawn_file_actions_addopen(&mut sp.fa, target, p.as_ptr(), flags, 0)
                },
                "addopen /dev/null",
            )?;
            plan.paths.push(p);
        }
        Stdio::AppendFile(path) => {
            let p = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "log path contains NUL")
            })?;
            // SAFETY: as above.
            check(
                unsafe {
                    libc::posix_spawn_file_actions_addopen(
                        &mut sp.fa,
                        target,
                        p.as_ptr(),
                        libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND,
                        0o644,
                    )
                },
                "addopen log",
            )?;
            plan.paths.push(p);
        }
        Stdio::Fd(fd) => {
            // SAFETY: `fd` stays open (owned by the caller's options) until after the spawn.
            check(
                unsafe {
                    libc::posix_spawn_file_actions_adddup2(&mut sp.fa, fd.as_raw_fd(), target)
                },
                "adddup2",
            )?;
        }
        Stdio::Inherit => {
            // SAFETY: as above; keeps the parent's descriptor open across CLOEXEC_DEFAULT.
            check(
                unsafe { posix_spawn_file_actions_addinherit_np(&mut sp.fa, target) },
                "addinherit",
            )?;
        }
    }
    Ok(())
}

/// Spawns `exec` (§7.3). The parent closes any [`Stdio::Fd`] it passed once the child has it.
pub fn spawn(exec: &GuardedExec, opts: SpawnOptions) -> io::Result<Child> {
    let program = exec.program().as_path();
    if !program.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the program must be an absolute path",
        ));
    }
    let prog = cstr(exec.program().as_str(), "program")?;
    let mut argv_c = vec![prog.clone()];
    for a in exec.args() {
        argv_c.push(cstr(a, "argument")?);
    }
    let mut argv: Vec<*mut libc::c_char> = argv_c.iter().map(|c| c.as_ptr().cast_mut()).collect();
    argv.push(std::ptr::null_mut());
    let env_c = exec
        .env()
        .to_envp()
        .into_iter()
        .map(|kv| cstr(&kv, "environment entry"))
        .collect::<io::Result<Vec<_>>>()?;
    let mut envp: Vec<*mut libc::c_char> = env_c.iter().map(|c| c.as_ptr().cast_mut()).collect();
    envp.push(std::ptr::null_mut());

    let mut sp = Spawner::new()?;
    let mut flags = libc::POSIX_SPAWN_CLOEXEC_DEFAULT
        | libc::POSIX_SPAWN_SETSIGDEF
        | libc::POSIX_SPAWN_SETSIGMASK;
    if opts.new_process_group {
        flags |= libc::POSIX_SPAWN_SETPGROUP;
    }
    // SAFETY: the attribute object is initialised; the flags fit a c_short.
    check(
        unsafe { libc::posix_spawnattr_setflags(&mut sp.attr, flags as libc::c_short) },
        "posix_spawnattr_setflags",
    )?;
    if opts.new_process_group {
        // SAFETY: as above; 0 = a new group whose id is the child's pid.
        check(
            unsafe { libc::posix_spawnattr_setpgroup(&mut sp.attr, 0) },
            "posix_spawnattr_setpgroup",
        )?;
    }
    // SAFETY: sigset_t is plain data; sigemptyset/sigaddset initialise it.
    let mut def: libc::sigset_t = unsafe { std::mem::zeroed() };
    let mut mask: libc::sigset_t = unsafe { std::mem::zeroed() };
    // SAFETY: valid out-pointers to sigsets; valid signal numbers.
    unsafe {
        libc::sigemptyset(&mut def);
        for s in [
            libc::SIGPIPE,
            libc::SIGHUP,
            libc::SIGINT,
            libc::SIGQUIT,
            libc::SIGTERM,
            libc::SIGCHLD,
            libc::SIGUSR1,
            libc::SIGUSR2,
            libc::SIGALRM,
            libc::SIGTSTP,
            libc::SIGTTIN,
            libc::SIGTTOU,
        ] {
            libc::sigaddset(&mut def, s);
        }
        libc::sigemptyset(&mut mask);
    }
    // SAFETY: the attribute object is initialised; the sigsets are valid.
    check(
        unsafe { libc::posix_spawnattr_setsigdefault(&mut sp.attr, &def) },
        "posix_spawnattr_setsigdefault",
    )?;
    // SAFETY: as above.
    check(
        unsafe { libc::posix_spawnattr_setsigmask(&mut sp.attr, &mask) },
        "posix_spawnattr_setsigmask",
    )?;
    if let Some(clamp) = crate::qos::spawn_clamp(opts.qos) {
        // SAFETY: as above, with one of the classes the call accepts (utility, background).
        check(
            unsafe { libc::posix_spawnattr_set_qos_class_np(&mut sp.attr, clamp) },
            "posix_spawnattr_set_qos_class_np",
        )?;
    }

    let mut plan = StreamPlan { paths: Vec::new() };
    plan_stream(&mut sp, &mut plan, 0, &opts.stdin)?;
    plan_stream(&mut sp, &mut plan, 1, &opts.stdout)?;
    match &opts.stderr {
        None => {
            // SAFETY: the file-actions object is initialised; fd 1 was set up just above.
            check(
                unsafe { libc::posix_spawn_file_actions_adddup2(&mut sp.fa, 1, 2) },
                "adddup2 stderr",
            )?;
        }
        Some(how) => plan_stream(&mut sp, &mut plan, 2, how)?,
    }
    // The working directory last, so relative stream paths (none in the product) are not
    // resolved against it.
    let cwd_c = match exec.cwd() {
        Some(c) => Some(cstr(c.as_str(), "cwd")?),
        None => None,
    };
    if let Some(c) = &cwd_c {
        // SAFETY: the file-actions object is initialised; `c` outlives the spawn.
        check(
            unsafe { libc::posix_spawn_file_actions_addchdir_np(&mut sp.fa, c.as_ptr()) },
            "addchdir",
        )?;
    }

    let mut pid: libc::pid_t = 0;
    // SAFETY: every pointer is valid and NUL-terminated (argv/envp end in null); the attribute and
    // file-actions objects are initialised; the C strings they reference are alive.
    let rc = unsafe {
        libc::posix_spawn(
            &mut pid,
            prog.as_ptr(),
            &sp.fa,
            &sp.attr,
            argv.as_ptr(),
            envp.as_ptr(),
        )
    };
    drop(sp);
    drop(plan);
    // The child has its copies of any `Stdio::Fd` now.
    drop(opts);
    if rc != 0 {
        let e = io::Error::from_raw_os_error(rc);
        return Err(io::Error::new(
            e.kind(),
            format!("posix_spawn {}: {e}", program.display()),
        ));
    }
    // Start time and group from the kernel; a child that already exited is a zombie we have not
    // reaped, so its record is still there.
    let (start_time, pgid) = match crate::procinfo::info(pid) {
        Ok(i) => (i.start_time, i.pgid),
        Err(_) => (
            crate::procinfo::now_micros(),
            if flags & libc::POSIX_SPAWN_SETPGROUP != 0 {
                pid
            } else {
                // SAFETY: getpgrp cannot fail.
                unsafe { libc::getpgrp() }
            },
        ),
    };
    Ok(Child {
        pid,
        pgid,
        start_time,
        status: None,
    })
}

/// The result of a bounded tool run.
#[derive(Debug, Clone)]
pub struct Captured {
    /// `None` when the deadline killed it.
    pub status: Option<ExitStatus>,
    pub stdout: String,
    pub stderr: String,
    pub elapsed: Duration,
}

impl Captured {
    pub fn timed_out(&self) -> bool {
        self.status.is_none()
    }

    pub fn success(&self) -> bool {
        self.status.is_some_and(|s| s.success())
    }

    pub fn code(&self) -> Option<i32> {
        self.status.and_then(|s| s.code())
    }
}

fn scratch_file() -> io::Result<std::fs::File> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir();
    for _ in 0..16 {
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = dir.join(format!(
            ".wtm-sys-{}-{}-{n}",
            std::process::id(),
            crate::procinfo::now_micros()
        ));
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(f) => {
                let _ = std::fs::remove_file(&p);
                return Ok(f);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("cannot create a scratch file"))
}

fn read_back(mut f: std::fs::File) -> String {
    let mut s = Vec::new();
    let _ = f.rewind();
    let _ = f.read_to_end(&mut s);
    String::from_utf8_lossy(&s).into_owned()
}

/// A minimal environment for system tools (`codesign`, `lsregister`): `PATH` and `HOME`, no
/// `DYLD_*`, so the SIP guard accepts `/usr/bin` programs.
pub fn tool_env() -> EnvSet {
    let mut env = EnvSet::new();
    // Plain ASCII keys and values: these cannot fail.
    let _ = env.set("PATH", "/usr/bin:/bin:/usr/sbin:/sbin", EnvSource::Plan);
    if let Some(home) = std::env::var_os("HOME").and_then(|h| h.into_string().ok()) {
        let _ = env.set("HOME", home, EnvSource::Session);
    }
    let _ = env.set("LANG", "en_US.UTF-8", EnvSource::Plan);
    env
}

/// A [`GuardedExec`] for a system tool with [`tool_env`].
pub fn tool_exec(program: &str, args: &[&str]) -> io::Result<GuardedExec> {
    let p = UnixPath::new(program)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
    GuardedExec::new(
        p,
        args.iter().map(|s| (*s).to_owned()).collect(),
        tool_env(),
        None,
    )
    .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))
}

/// Runs `exec` to completion within `deadline` (its process group is SIGKILLed at the deadline)
/// and returns its exit status and output.
pub fn run_captured(exec: &GuardedExec, qos: Qos, deadline: Duration) -> io::Result<Captured> {
    let out = scratch_file()?;
    let err = scratch_file()?;
    // SAFETY: dup() of descriptors we own; the results are fresh descriptors we then own.
    let (out_fd, err_fd) = unsafe {
        let a = libc::dup(out.as_raw_fd());
        if a < 0 {
            return Err(io::Error::last_os_error());
        }
        let a = OwnedFd::from_raw_fd(a);
        let b = libc::dup(err.as_raw_fd());
        if b < 0 {
            return Err(io::Error::last_os_error());
        }
        (a, OwnedFd::from_raw_fd(b))
    };
    let t0 = Instant::now();
    let mut child = spawn(
        exec,
        SpawnOptions {
            qos,
            new_process_group: true,
            stdin: Stdio::Null,
            stdout: Stdio::Fd(out_fd),
            stderr: Some(Stdio::Fd(err_fd)),
        },
    )?;
    let status = match child.wait_timeout(deadline)? {
        Some(s) => Some(s),
        None => {
            let _ = child.signal_group(Signal::Kill);
            let _ = child.wait_timeout(Duration::from_secs(5));
            None
        }
    };
    Ok(Captured {
        status,
        stdout: read_back(out),
        stderr: read_back(err),
        elapsed: t0.elapsed(),
    })
}

/// A system tool that could not do its job.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("cannot run {tool}: {source}")]
    Spawn {
        tool: String,
        #[source]
        source: io::Error,
    },
    #[error("{tool} did not finish within {after:?}")]
    TimedOut { tool: String, after: Duration },
    #[error("{tool} failed ({status}): {}", stderr.trim())]
    Failed {
        tool: String,
        status: String,
        stdout: String,
        stderr: String,
    },
}

/// Runs a system tool with [`tool_env`] at utility QoS, bounded by `deadline`; a non-zero exit
/// is [`ToolError::Failed`] with its output.
pub fn run_tool(program: &str, args: &[&str], deadline: Duration) -> Result<Captured, ToolError> {
    let tool = Path::new(program)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| program.to_owned());
    let exec = tool_exec(program, args).map_err(|source| ToolError::Spawn {
        tool: tool.clone(),
        source,
    })?;
    let r = run_captured(&exec, Qos::Utility, deadline).map_err(|source| ToolError::Spawn {
        tool: tool.clone(),
        source,
    })?;
    match r.status {
        None => Err(ToolError::TimedOut {
            tool,
            after: deadline,
        }),
        Some(s) if s.success() => Ok(r),
        Some(s) => Err(ToolError::Failed {
            tool,
            status: s.to_string(),
            stdout: r.stdout,
            stderr: r.stderr,
        }),
    }
}

/// Whether `path` is under a SIP-protected root (re-exported for callers that build execs).
pub fn is_sip_protected(path: &Path) -> bool {
    wtm_model::is_sip_protected(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exec(program: &str, args: &[&str], env: &[(&str, &str)], cwd: Option<&Path>) -> GuardedExec {
        let mut e = EnvSet::new();
        for (k, v) in env {
            e.set(*k, *v, EnvSource::Plan).unwrap();
        }
        GuardedExec::new(
            UnixPath::new(program).unwrap(),
            args.iter().map(|s| s.to_string()).collect(),
            e,
            cwd.map(|c| UnixPath::new(c).unwrap()),
        )
        .unwrap()
    }

    #[test]
    fn env_is_exactly_the_plan_and_output_appends_to_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("wine.log");
        std::fs::write(&log, "before\n").unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        let e = exec(
            "/bin/sh",
            &["-c", "pwd; env | sort; echo err >&2"],
            &[("WTM_A", "1"), ("WTM_B", "two words")],
            Some(&cwd),
        );
        let mut c = spawn(&e, SpawnOptions::game(&log)).unwrap();
        assert!(
            c.wait_timeout(Duration::from_secs(10))
                .unwrap()
                .unwrap()
                .success()
        );
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "before", "appended, not truncated");
        assert_eq!(lines[1], cwd.to_str().unwrap(), "addchdir");
        // `sh` adds PWD, SHLVL and `_` itself; nothing else may leak in from the parent.
        let env: Vec<&str> = lines[2..lines.len() - 1]
            .iter()
            .copied()
            .filter(|l| !l.starts_with("PWD=") && !l.starts_with("SHLVL=") && !l.starts_with("_="))
            .collect();
        assert_eq!(env, vec!["WTM_A=1", "WTM_B=two words"]);
        assert_eq!(*lines.last().unwrap(), "err", "stderr shares the log");
    }

    #[test]
    fn own_process_group_and_start_time() {
        let dir = tempfile::tempdir().unwrap();
        let e = exec("/bin/sleep", &["5"], &[], None);
        let mut c = spawn(&e, SpawnOptions::game(dir.path().join("log"))).unwrap();
        assert_eq!(c.pgid(), c.pid());
        let i = crate::procinfo::info(c.pid()).unwrap();
        assert_eq!(i.pgid, c.pid());
        assert_eq!(i.start_time, c.start_time());
        assert!(crate::procinfo::is_same_process(&c.proc_ref()));
        assert!(c.try_wait().unwrap().is_none());
        c.signal_group(Signal::Term).unwrap();
        let st = c.wait_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(st.signal(), Some(libc::SIGTERM));
        // Reaped: waiting again returns the same status.
        assert_eq!(c.wait().unwrap().signal(), Some(libc::SIGTERM));
    }

    /// A child killed and waited for at once races the exit watch (ESRCH while it is still
    /// exiting); the wait must return its status, not "still running".
    #[test]
    fn a_killed_child_is_always_reaped_by_wait_timeout() {
        let dir = tempfile::tempdir().unwrap();
        for _ in 0..100 {
            let e = exec("/bin/sleep", &["5"], &[], None);
            let mut c = spawn(&e, SpawnOptions::game(dir.path().join("log"))).unwrap();
            c.signal_group(Signal::Kill).unwrap();
            let st = c.wait_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(st.and_then(|s| s.signal()), Some(libc::SIGKILL));
        }
    }

    #[test]
    fn no_descriptor_leaks_into_the_child() {
        let dir = tempfile::tempdir().unwrap();
        // A descriptor without FD_CLOEXEC in the parent, at a number nothing else uses:
        // CLOEXEC_DEFAULT must still close it in the child.
        let null = std::fs::File::open("/dev/null").unwrap();
        // SAFETY (test): dup2 onto an unused descriptor number we then own.
        let leaky = unsafe {
            assert_eq!(libc::dup2(null.as_raw_fd(), 57), 57);
            OwnedFd::from_raw_fd(57)
        };
        // SAFETY (test): fcntl on our own descriptor.
        assert_eq!(unsafe { libc::fcntl(leaky.as_raw_fd(), libc::F_GETFD) }, 0);
        let log = dir.path().join("log");
        let e = exec(
            "/bin/sh",
            &[
                "-c",
                "if [ -e /dev/fd/57 ]; then echo leaked; else echo clean; fi",
            ],
            &[],
            None,
        );
        let mut c = spawn(&e, SpawnOptions::game(&log)).unwrap();
        c.wait_timeout(Duration::from_secs(10)).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "clean\n");
        // The same check with a plain fork+exec does see it, so the probe works.
        let out = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "if [ -e /dev/fd/57 ]; then echo leaked; else echo clean; fi",
            ])
            .output()
            .unwrap();
        // std's Command closes nothing extra: the descriptor leaks there.
        assert_eq!(String::from_utf8_lossy(&out.stdout), "leaked\n");
        drop(leaky);
    }

    #[test]
    fn stdin_is_dev_null_and_sigpipe_is_default() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        // `cat` reads EOF at once from /dev/null; `trap -p PIPE` prints nothing at default.
        let e = exec(
            "/bin/sh",
            &["-c", "cat; trap -p PIPE; echo done"],
            &[],
            None,
        );
        let mut c = spawn(&e, SpawnOptions::game(&log)).unwrap();
        assert!(
            c.wait_timeout(Duration::from_secs(10))
                .unwrap()
                .unwrap()
                .success()
        );
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "done\n");
    }

    #[test]
    fn qos_class_reaches_the_child() {
        // Unclamped (user-interactive) children run at the default base priority 31; a utility
        // clamp gives 20 and a background clamp 4 (measured on macOS 26.6).
        let dir = tempfile::tempdir().unwrap();
        let prio = |q: Qos| -> i32 {
            let e = exec("/bin/sleep", &["5"], &[], None);
            let mut c = spawn(&e, SpawnOptions::tool(q, dir.path().join("log"))).unwrap();
            let out = std::process::Command::new("/bin/ps")
                .args(["-o", "pri=", "-p", &c.pid().to_string()])
                .output()
                .unwrap();
            c.signal(Signal::Kill).unwrap();
            c.wait().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
        };
        // `ps` samples the current priority, which a transient boost can raise above the base
        // (46 was seen once), so compare against the base levels rather than exact values.
        let ui = prio(Qos::UserInteractive);
        let ut = prio(Qos::Utility);
        let bg = prio(Qos::Background);
        assert!(ui >= 31, "user-interactive is unclamped: {ui}");
        assert!(ut < 31 && bg < ut, "utility {ut}, background {bg}");
        // Spawning from a background thread does not drag a game down with it.
        let from_bg = std::thread::scope(|s| {
            s.spawn(|| {
                crate::qos::set_current_thread(Qos::Background).unwrap();
                prio(Qos::UserInteractive)
            })
            .join()
            .unwrap()
        });
        assert!(from_bg >= 31, "spawned from a background thread: {from_bg}");
    }

    #[test]
    fn relative_or_missing_programs_fail_cleanly() {
        let e = exec("/nonexistent/wtm-no-such-program", &[], &[], None);
        let err = spawn(&e, SpawnOptions::game("/dev/null")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound, "{err}");
    }

    /// Tools that exit at once race the exit watch; none may wait for its deadline (a missed
    /// NOTE_EXIT once held a `codesign` run for its full 120 s).
    #[test]
    fn quick_tools_never_wait_for_their_deadline() {
        for _ in 0..200 {
            let e = tool_exec("/usr/bin/true", &[]).unwrap();
            let r = run_captured(&e, Qos::Utility, Duration::from_secs(30)).unwrap();
            assert!(r.success());
            assert!(r.elapsed < Duration::from_secs(2), "{:?}", r.elapsed);
        }
    }

    #[test]
    fn a_hung_tool_is_killed_at_its_deadline() {
        let e = tool_exec("/bin/sleep", &["30"]).unwrap();
        let r = run_captured(&e, Qos::Utility, Duration::from_millis(300)).unwrap();
        assert!(r.timed_out());
        assert!(r.elapsed < Duration::from_secs(10));
        let e = tool_exec("/bin/sh", &["-c", "echo out; echo err >&2; exit 3"]).unwrap();
        let r = run_captured(&e, Qos::Utility, Duration::from_secs(10)).unwrap();
        assert_eq!(r.code(), Some(3));
        assert_eq!(r.stdout, "out\n");
        assert_eq!(r.stderr, "err\n");
    }
}
