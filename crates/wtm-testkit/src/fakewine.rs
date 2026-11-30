//! The `fake-wine` and `fake-wineserver` binaries (ARCHITECTURE §19 T1), as library code so the
//! behaviour is unit-tested and the binaries stay one-liners.
//!
//! They imitate what the supervisor, `DirectWineExec` and the leak sweep must cope with, without
//! running Wine:
//!
//! - **Prefix state** lives in `$WINEPREFIX/.fake-wine/`: `server` (the running server's pid,
//!   msync mode and linger), `clients/<pid>` (one file per live client, holding its Windows
//!   program), `registry.json` (the registry), and two optional control files written by tests:
//!   `script` (lines `<program file name or *> <script>` that replace a program's behaviour, e.g.
//!   `wineboot hang`) and `server-script` (`die-after-ms N`: the server dies under its clients).
//! - **The server** (`fake-wineserver [-f] [-p[N]] | -k[N] | -w`) prints `msync: up and running.`
//!   when `WINEMSYNC=1`, lingers N seconds (default 3, `-p` alone = forever) after its last client,
//!   runs with its cwd inside the prefix (so the sweep's cwd attribution finds it), and `-k` kills
//!   it and every registered client. Without `-f` it detaches like the real one. A detached start
//!   can lose a race with another start in the same prefix: its `-f` child finds that server
//!   already running (exit 2), or, with the server lock, finds the lock taken (exit 2), or, without
//!   it, is overwritten by a server that wrote its state later (exit 0). In each case the detaching
//!   `wineserver` returns 0 once the prefix has a live server, as Wine's does; a child that fails
//!   otherwise has its exit code returned at once.
//! - **A client** (`fake-wine <program> [args]`) refuses a relative or missing `WINEPREFIX`,
//!   initialises a missing prefix, starts a server if none runs, enforces the msync invariant (a
//!   client whose `WINEMSYNC` differs from its server's prints Wine's `err:sync:msync_init` line
//!   and exits 1), registers itself, then runs:
//!   - a script passed as `--fake <script>` ([`crate::script`]);
//!   - the builtin tools `wineboot`, `reg`, `cmd /c`, `taskkill /im`;
//!   - imitations of the test apps by file name (`hello64.exe`, `nowindow.exe`, `crashtest.exe`,
//!     `d3d11tri.exe`, …), so canary runners can be tested on fake Wine.
//!
//!   Scripted children are detached (own process group), carry the prefix's env and the test their
//!   parent belongs to ([`OWNER_ENV`]), and run in `drive_c/windows`, like Wine's helper
//!   processes; the parent carries on only once the child has registered (or exited), as
//!   `CreateProcess` returns only once the server knows the child. Orphans of a dead server print
//!   Wine's `err:sync:server_register_wait` line (capped), like WP-0R.4's flood. A waiting fake
//!   ends (exit [`OWNER_GONE_EXIT`]) once the test it belongs to is gone: the test named by
//!   [`OWNER_ENV`] or by its runtime tree's [`OWNER_MARKER`], else found up its ancestry.
//! - **The server lock** (opt-in; sitting block 1.2 (k), 2026-11-11): while a
//!   [`SERVER_LOCK_FILE`] lies in the prefix or a directory above it, the server holds Wine's
//!   server lock for its whole life, as the real one does: a record lock on byte 0 of
//!   `<server dir>/lock` ([`server_dir`]), which is how `wineserver -k`, `wtm_prefix::server` and
//!   the supervisor's `existing_server` find the server of a prefix. A second server for the
//!   prefix exits 2. Without the file the fake takes no lock, so only its state file says a
//!   server runs, and `wtm_prefix` sees none: a clone, a snapshot or an offline hive edit of a
//!   served prefix, which real Wine refuses `busy`, goes through. Like Wine, the server leaves
//!   its server directory behind; it adds the path to the file, so the test that wrote the file
//!   can remove them at its end ([`remove_server_dirs`]).
//! - **Host volumes** (opt-in; contract-changes "M3 sitting: host volume letters"): while a
//!   [`HOST_VOLUMES_FILE`] lies in the prefix or a directory above it, the server acts as Wine's
//!   mountmgr does for the removable volumes it lists ([`mount_volume`]): once as it starts,
//!   before its first client runs, and again for each line added while it serves (a disk image
//!   mounted mid-session). A client then also opens its program as Wine's loader does: a
//!   program on a drive other than `C:` whose link does not lead to the file fails with
//!   `wine: failed to open "D:\…"` and exit [`FAILED_TO_OPEN_EXIT`] (the M3 sitting's Red
//!   Eclipse 2 run).

use crate::registry::{RegStore, hive_key};
use crate::script::{
    self, CRASH_EXIT, FAKE_CHILD_EXE, MSYNC_BANNER, MSYNC_CLIENT_OFF, MSYNC_SERVER_OFF, PAGE_FAULT,
    SERVER_DIED, SERVER_REGISTER_WAIT, Script, Step, file_name,
};
use std::io::Write as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use wtm_model::{Hive, RegCmd, RegData, RegOp};

/// The state directory inside a prefix.
pub const STATE_DIR: &str = ".fake-wine";
/// Default linger of a server started implicitly by a client (Wine's default is 3 s).
pub const DEFAULT_LINGER_S: u64 = 3;
const POLL: Duration = Duration::from_millis(25);
const SERVER_START_DEADLINE: Duration = Duration::from_secs(10);
/// How long a parent waits for a scripted child to register before carrying on.
const CHILD_REGISTER_DEADLINE: Duration = Duration::from_secs(10);
/// Orphans print at most this many `server_register_wait` lines.
const ORPHAN_LINES: usize = 50;

/// Opts the fake servers of a world into Wine's server lock (see the module docs): a file of this
/// name in the prefix or any directory above it, written empty. Each server that takes the lock
/// adds its server directory to it, one path per line.
pub const SERVER_LOCK_FILE: &str = ".fake-server-lock";

/// The [`SERVER_LOCK_FILE`] that applies to `pfx`, if any: its server holds Wine's server lock.
pub fn server_lock_file(pfx: &Path) -> Option<PathBuf> {
    pfx.ancestors()
        .map(|a| a.join(SERVER_LOCK_FILE))
        .find(|p| p.is_file())
}

/// Removes the server directories the fake servers of a world left under `/private/tmp` (the
/// lines of its [`SERVER_LOCK_FILE`] `file`), for the end of a test, once its servers are gone.
/// Only a `…/.wine-<uid>/server-…` directory is removed.
pub fn remove_server_dirs(file: &Path) {
    let name_starts = |p: Option<&Path>, with: &str| {
        p.and_then(Path::file_name)
            .is_some_and(|n| n.to_string_lossy().starts_with(with))
    };
    for line in std::fs::read_to_string(file).unwrap_or_default().lines() {
        let dir = Path::new(line.trim());
        if name_starts(Some(dir), "server-") && name_starts(dir.parent(), ".wine-") {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Wine's server directory of `pfx`, `/private/tmp/.wine-<uid>/server-<dev>-<inode>` of the
/// prefix directory (the one `wtm_prefix::server::server_dir` and the supervisor's
/// `procs::server_dir` name), when `pfx` exists.
pub fn server_dir(pfx: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;
    let m = std::fs::metadata(pfx).ok()?;
    Some(PathBuf::from(format!(
        "/private/tmp/.wine-{}/server-{:x}-{:x}",
        m.uid(),
        m.dev(),
        m.ino()
    )))
}

/// Takes Wine's server lock of `pfx` for this process: `<server dir>/lock` (made when missing,
/// the directory `0700` as Wine makes it), with a write lock on its first byte. The lock is this
/// process's until it exits or the file is closed, so the server keeps what this returns for its
/// life. `Ok(None)` when another process holds it (a server already serves the prefix). The
/// server directory is noted in `file`, the world's [`SERVER_LOCK_FILE`].
fn take_server_lock(pfx: &Path, file: &Path) -> std::io::Result<Option<std::fs::File>> {
    use nix::fcntl::{FcntlArg, fcntl};
    use nix::libc;
    use std::os::unix::fs::DirBuilderExt as _;
    let dir = server_dir(pfx).ok_or_else(|| std::io::Error::other("the prefix does not exist"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("lock"))?;
    let fl = libc::flock {
        l_start: 0,
        l_len: 1,
        l_pid: 0,
        l_type: libc::F_WRLCK,
        l_whence: libc::c_short::try_from(libc::SEEK_SET).map_err(std::io::Error::other)?,
    };
    match fcntl(&f, FcntlArg::F_SETLK(&fl)) {
        Ok(_) => {
            // One short appended line: whole, whatever other servers of the world add.
            let mut note = std::fs::OpenOptions::new().append(true).open(file)?;
            note.write_all(format!("{}\n", dir.display()).as_bytes())?;
            Ok(Some(f))
        }
        Err(nix::errno::Errno::EAGAIN | nix::errno::Errno::EACCES) => Ok(None),
        Err(e) => Err(std::io::Error::from(e)),
    }
}

/// The fake host's removable volumes (see the module docs): a file of this name in the prefix or
/// any directory above it, one volume per line, `[force=<letter> ]<device> <mount point>`
/// (`/dev/rdisk-fake4s1 /tmp/…/Volumes/Bambu Connect`; the mount point runs to the end of the
/// line). `force=` models a mountmgr that takes that letter whatever is there, the first time a
/// server of that prefix mounts the volume (recorded beside the file, in `<file>.forced`); later
/// server starts follow Wine's rules.
pub const HOST_VOLUMES_FILE: &str = ".fake-host-volumes";
/// The exit code of a client whose program cannot be opened (Wine's loader, the M3 sitting).
pub const FAILED_TO_OPEN_EXIT: i32 = 53;

/// One line of [`HOST_VOLUMES_FILE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostVolume {
    /// The raw device (`/dev/rdisk4s1`); it need not exist.
    pub device: PathBuf,
    pub mount: PathBuf,
    pub force: Option<char>,
}

impl HostVolume {
    /// The line for [`HOST_VOLUMES_FILE`].
    pub fn line(&self) -> String {
        let force = self
            .force
            .map(|c| format!("force={c} "))
            .unwrap_or_default();
        format!("{force}{} {}", self.device.display(), self.mount.display())
    }

    fn parse(line: &str) -> Option<HostVolume> {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        let (force, rest) = match line.strip_prefix("force=") {
            Some(r) => {
                let mut chars = r.chars();
                let c = chars.next().filter(char::is_ascii_alphabetic)?;
                (Some(c.to_ascii_lowercase()), chars.as_str().trim_start())
            }
            None => (None, line),
        };
        let (device, mount) = rest.split_once(' ')?;
        Some(HostVolume {
            device: device.into(),
            mount: mount.trim().into(),
            force,
        })
    }
}

/// The [`HOST_VOLUMES_FILE`] that applies to `pfx`, if any.
pub fn host_volumes_file(pfx: &Path) -> Option<PathBuf> {
    pfx.ancestors()
        .map(|a| a.join(HOST_VOLUMES_FILE))
        .find(|p| p.is_file())
}

/// The volumes `file` lists.
pub fn host_volumes(file: &Path) -> Vec<HostVolume> {
    std::fs::read_to_string(file)
        .map(|t| t.lines().filter_map(HostVolume::parse).collect())
        .unwrap_or_default()
}

/// Wine's mountmgr for one removable disk volume (`dlls/mountmgr.sys`: `add_drive`, then
/// `add_dos_device`). The letter, `c:` to `z:`: the first whose `<x>::` names the device (Wine
/// compares `st_rdev`; the fake compares the link's text), whatever its `<x>:` maps; else the
/// lowest with neither `<x>:` nor `<x>::`. A `<x>::` that names something else, or nothing that
/// exists (a dangling link, wintomac's reservation), is a letter in use. With no letter free it
/// does nothing. Then `<x>::` → the device, `<x>:` → the mount point (unlinked and re-made) and
/// HKLM `Software\Wine\Drives` `"<x>:"="floppy"` in `system.reg`. `force` takes its letter
/// whatever is there. Returns the letter.
pub fn mount_volume(pfx: &Path, v: &HostVolume) -> Option<char> {
    let dev = pfx.join("dosdevices");
    let letter = match v.force {
        Some(c) => c,
        None => {
            let mut free = None;
            let mut found = None;
            for c in 'c'..='z' {
                let raw = dev.join(format!("{c}::"));
                match std::fs::read_link(&raw) {
                    Ok(t) if t == v.device => {
                        found = Some(c);
                        break;
                    }
                    Ok(_) => continue,
                    Err(_) if std::fs::symlink_metadata(&raw).is_ok() => continue,
                    Err(_) => {}
                }
                if free.is_none() && std::fs::symlink_metadata(dev.join(format!("{c}:"))).is_err() {
                    free = Some(c);
                }
            }
            found.or(free)?
        }
    };
    let raw = dev.join(format!("{letter}::"));
    if std::fs::read_link(&raw).ok().as_deref() != Some(v.device.as_path()) {
        let _ = std::fs::remove_file(&raw);
        std::os::unix::fs::symlink(&v.device, &raw).ok()?;
    }
    let drive = dev.join(format!("{letter}:"));
    let _ = std::fs::remove_file(&drive);
    std::os::unix::fs::symlink(&v.mount, &drive).ok()?;
    record_drive_type(pfx, letter, "floppy").ok()?;
    Some(letter)
}

/// `"<letter>:"="<ty>"` under `[Software\\Wine\\Drives]` in `system.reg` (a text edit; the fake
/// registry is `registry.json`, but this key is what wintomac reads offline).
fn record_drive_type(pfx: &Path, letter: char, ty: &str) -> std::io::Result<()> {
    const HEADER: &str = "[software\\\\wine\\\\drives]";
    let path = pfx.join("system.reg");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|_| "WINE REGISTRY Version 2\n".to_owned());
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let value = format!("\"{letter}:\"=\"{ty}\"");
    let name = format!("\"{letter}:\"=");
    match lines
        .iter()
        .position(|l| l.to_ascii_lowercase().starts_with(HEADER))
    {
        Some(i) => {
            let mut first = i + 1;
            while lines.get(first).is_some_and(|l| l.starts_with('#')) {
                first += 1;
            }
            let end = (first..lines.len())
                .find(|&k| !lines[k].starts_with('"') && !lines[k].starts_with('@'))
                .unwrap_or(lines.len());
            match (first..end).find(|&k| lines[k].to_ascii_lowercase().starts_with(&name)) {
                Some(k) => lines[k] = value,
                None => lines.insert(first, value),
            }
        }
        None => {
            if lines.last().is_some_and(|l| !l.is_empty()) {
                lines.push(String::new());
            }
            lines.push("[Software\\\\Wine\\\\Drives] 1794162395".to_owned());
            lines.push(value);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    let tmp = pfx.join(format!(".system.reg.mountmgr-{}", std::process::id()));
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, &path)
}

/// The fake mountmgr at a server start or a new line of the host's volumes (see the module
/// docs): mounts every volume of `pfx`'s [`HOST_VOLUMES_FILE`] not in `seen`, then records them.
fn mount_new_volumes(pfx: &Path, seen: &mut Vec<HostVolume>) {
    let Some(file) = host_volumes_file(pfx) else {
        return;
    };
    for v in host_volumes(&file) {
        if !seen.contains(&v) {
            let mut once = v.clone();
            if once.force.is_some() && !first_force(&file, pfx, &once) {
                once.force = None;
            }
            mount_volume(pfx, &once);
            seen.push(v);
        }
    }
}

/// Whether this is the first time `pfx` mounts `v` with its `force` (and records that it is).
fn first_force(file: &Path, pfx: &Path, v: &HostVolume) -> bool {
    let mut log = file.as_os_str().to_owned();
    log.push(".forced");
    let log = PathBuf::from(log);
    let entry = format!("{}\t{}", pfx.display(), v.device.display());
    let done = std::fs::read_to_string(&log).unwrap_or_default();
    if done.lines().any(|l| l == entry) {
        return false;
    }
    let mut f = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
    {
        Ok(f) => f,
        Err(_) => return true,
    };
    let _ = writeln!(f, "{entry}");
    true
}

/// Why Wine's loader could not open `program` in `pfx`, if it could not: a program on a drive
/// other than `C:` whose link does not lead to an existing file.
fn unopenable(pfx: &Path, program: &str) -> Option<String> {
    let b = program.as_bytes();
    if b.len() < 3 || b[1] != b':' || b[2] != b'\\' || b[0].eq_ignore_ascii_case(&b'c') {
        return None;
    }
    match dos_to_unix(pfx, program) {
        Some(p) if p.is_file() => None,
        _ => Some(format!("wine: failed to open \"{program}\"")),
    }
}

/// `$WINEPREFIX/.fake-wine` and the files in it.
#[derive(Debug, Clone)]
pub struct StateDir {
    pub pfx: PathBuf,
    pub dir: PathBuf,
}

/// The running server, as its state file records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerState {
    pub pid: u32,
    pub msync: bool,
    /// `None` = persistent.
    pub linger_s: Option<u64>,
}

impl StateDir {
    pub fn new(pfx: &Path) -> StateDir {
        StateDir {
            pfx: pfx.to_path_buf(),
            dir: pfx.join(STATE_DIR),
        }
    }

    fn server_file(&self) -> PathBuf {
        self.dir.join("server")
    }

    pub fn clients_dir(&self) -> PathBuf {
        self.dir.join("clients")
    }

    fn registry_file(&self) -> PathBuf {
        self.dir.join("registry.json")
    }

    /// The server state, if a server with a live pid is recorded.
    pub fn live_server(&self) -> Option<ServerState> {
        let s = self.read_server()?;
        crate::locks::pid_alive(s.pid).then_some(s)
    }

    /// The recorded server state (its pid may be dead).
    pub fn read_server(&self) -> Option<ServerState> {
        let text = std::fs::read_to_string(self.server_file()).ok()?;
        let mut pid = None;
        let mut msync = false;
        let mut linger_s = Some(DEFAULT_LINGER_S);
        for line in text.lines() {
            match line.split_once('=') {
                Some(("pid", v)) => pid = v.trim().parse().ok(),
                Some(("msync", v)) => msync = v.trim() == "1",
                Some(("linger", v)) => linger_s = v.trim().parse().ok(),
                _ => {}
            }
        }
        Some(ServerState {
            pid: pid?,
            msync,
            linger_s,
        })
    }

    fn write_server(&self, s: &ServerState) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let linger = s
            .linger_s
            .map(|l| l.to_string())
            .unwrap_or_else(|| "inf".into());
        let tmp = self.dir.join(format!("server.tmp-{}", s.pid));
        std::fs::write(
            &tmp,
            format!(
                "pid={}\nmsync={}\nlinger={linger}\n",
                s.pid,
                u8::from(s.msync)
            ),
        )?;
        std::fs::rename(tmp, self.server_file())
    }

    fn clear_server(&self, pid: u32) {
        if self.read_server().is_some_and(|s| s.pid == pid) {
            let _ = std::fs::remove_file(self.server_file());
        }
    }

    /// Live clients as `(pid, program)`; dead entries are removed.
    pub fn live_clients(&self) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(self.clients_dir()) else {
            return out;
        };
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            if crate::locks::pid_alive(pid) {
                let prog = std::fs::read_to_string(e.path()).unwrap_or_default();
                out.push((pid, prog.trim().to_owned()));
            } else {
                let _ = std::fs::remove_file(e.path());
            }
        }
        out.sort();
        out
    }

    fn register_client(&self, pid: u32, program: &str) -> ClientGuard {
        let dir = self.clients_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(pid.to_string());
        let _ = std::fs::write(&path, program);
        ClientGuard { path }
    }

    /// The per-program script override from `.fake-wine/script`, if any line matches.
    pub fn script_for(&self, program: &str) -> Option<Script> {
        let text = std::fs::read_to_string(self.dir.join("script")).ok()?;
        let name = file_name(program).to_ascii_lowercase();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (pat, body) = line.split_once(char::is_whitespace)?;
            if pat == "*" || pat.eq_ignore_ascii_case(&name) {
                return Script::parse(body.trim()).ok();
            }
        }
        None
    }

    fn server_die_after(&self) -> Option<Duration> {
        let text = std::fs::read_to_string(self.dir.join("server-script")).ok()?;
        text.lines().find_map(|l| {
            l.trim()
                .strip_prefix("die-after-ms")
                .and_then(|v| v.trim().parse().ok())
                .map(Duration::from_millis)
        })
    }

    fn with_registry<T>(&self, f: impl FnOnce(&mut RegStore) -> T) -> T {
        let _ = std::fs::create_dir_all(&self.dir);
        let lock = self.dir.join("registry.lock");
        let start = Instant::now();
        while std::fs::create_dir(&lock).is_err() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let path = self.registry_file();
        let mut store: RegStore = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let out = f(&mut store);
        if let Ok(json) = serde_json::to_vec_pretty(&store) {
            let tmp = self
                .dir
                .join(format!("registry.tmp-{}", std::process::id()));
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
        let _ = std::fs::remove_dir(&lock);
        out
    }

    /// Reads the registry the client processes keep (for tests).
    pub fn registry(&self) -> RegStore {
        std::fs::read(self.registry_file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
}

struct ClientGuard {
    path: PathBuf,
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn flush() {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
}

fn out(line: &str) {
    println!("{line}");
    flush();
}

fn err(line: &str) {
    eprintln!("{line}");
    flush();
}

/// The `WINEPREFIX` a fake process works on: required and absolute (tests must never touch
/// `~/.wine`).
fn prefix_from_env() -> Result<PathBuf, String> {
    let p = std::env::var_os("WINEPREFIX")
        .ok_or("wine: WINEPREFIX is not set (fake-wine never uses ~/.wine)")?;
    let p = PathBuf::from(p);
    if !p.is_absolute() {
        return Err(format!(
            "wine: invalid directory {} in WINEPREFIX: not an absolute path",
            p.display()
        ));
    }
    Ok(p)
}

fn env_msync() -> bool {
    std::env::var("WINEMSYNC").is_ok_and(|v| v == "1")
}

// ---------------------------------------------------------------------------------------------
// wineserver

/// `fake-wineserver` entry point; returns the exit code.
pub fn wineserver_main(args: &[String]) -> i32 {
    let pfx = match prefix_from_env() {
        Ok(p) => p,
        Err(e) => {
            err(&e.replace("wine:", "wineserver:"));
            return 1;
        }
    };
    let state = StateDir::new(&pfx);
    let mut foreground = false;
    let mut linger_s = Some(DEFAULT_LINGER_S);
    for a in args {
        if a == "-f" || a == "--foreground" {
            foreground = true;
        } else if a == "-w" || a == "--wait" {
            while state.live_server().is_some() {
                std::thread::sleep(POLL);
            }
            return 0;
        } else if let Some(k) = a.strip_prefix("-k") {
            let signal = k.parse::<i32>().ok();
            return kill_server(&state, signal);
        } else if let Some(p) = a.strip_prefix("-p") {
            linger_s = if p.is_empty() { None } else { p.parse().ok() };
        } else if a == "-h" || a == "--help" {
            out("Usage: wineserver [options]  (fake: -f, -p[N], -k[N], -w)");
            return 0;
        } else {
            err(&format!("wineserver: unknown option {a}"));
            return 1;
        }
    }
    if state.live_server().is_some() {
        err("wineserver: a wineserver is already running for this prefix");
        return 2;
    }
    if !foreground {
        return daemonize(&state, linger_s);
    }
    serve(&state, linger_s)
}

fn daemonize(state: &StateDir, linger_s: Option<u64>) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            err(&format!("wineserver: current_exe: {e}"));
            return 1;
        }
    };
    let linger = linger_s
        .map(|l| format!("-p{l}"))
        .unwrap_or_else(|| "-p".into());
    let child = Command::new(exe)
        .arg("-f")
        .arg(linger)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .process_group(0)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            err(&format!("wineserver: spawn: {e}"));
            return 1;
        }
    };
    // Whether the child ended with exit 2 without becoming the server: a lost start race (another
    // server was found running, or holds the prefix's lock). Then wait on for that server, as
    // `wineserver` returns once the prefix has one. Any other exit is final.
    let mut lost = false;
    let start = Instant::now();
    while start.elapsed() < SERVER_START_DEADLINE {
        match state.live_server() {
            Some(s) if s.pid == child.id() => return 0,
            Some(_) if lost => return 0,
            _ => {}
        }
        if !lost && let Ok(Some(status)) = child.try_wait() {
            // Replaced by a server that wrote its state after this one (no lock): that one serves.
            if state.live_server().is_some() {
                return 0;
            }
            let code = status.code().unwrap_or(1);
            if code != 2 {
                return code;
            }
            lost = true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    if lost {
        err("wineserver: another wineserver holds this prefix, but it did not come up");
        return 2;
    }
    err("wineserver: the detached server did not start");
    1
}

fn serve(state: &StateDir, linger_s: Option<u64>) -> i32 {
    let pid = std::process::id();
    let msync = env_msync();
    // Wine's server lock, before anything in the prefix changes and until this process ends
    // (opt-in, see the module docs).
    let _server_lock = match server_lock_file(&state.pfx) {
        Some(file) => {
            let _ = std::fs::create_dir_all(&state.pfx);
            match take_server_lock(&state.pfx, &file) {
                Ok(Some(f)) => Some(f),
                Ok(None) => {
                    err("wineserver: a wineserver is already running for this prefix");
                    return 2;
                }
                Err(e) => {
                    err(&format!("wineserver: cannot take the server lock: {e}"));
                    return 1;
                }
            }
        }
        None => None,
    };
    // The fake mountmgr has run by the time a client can see the server (see the module docs).
    let mut volumes = Vec::new();
    mount_new_volumes(&state.pfx, &mut volumes);
    if let Err(e) = state.write_server(&ServerState {
        pid,
        msync,
        linger_s,
    }) {
        err(&format!("wineserver: cannot write state: {e}"));
        return 1;
    }
    // Run inside the prefix, so the sweep's cwd attribution finds the server.
    let _ = std::env::set_current_dir(&state.dir);
    if msync {
        err(MSYNC_BANNER);
    }
    let die_after = state.server_die_after();
    let started = Instant::now();
    let mut idle_since: Option<Instant> = None;
    loop {
        std::thread::sleep(POLL);
        if !state.pfx.exists() {
            return 0;
        }
        if die_after.is_some_and(|d| started.elapsed() >= d) {
            err(SERVER_DIED);
            std::process::abort();
        }
        if state.read_server().map(|s| s.pid) != Some(pid) {
            return 0; // replaced or cleared (`-k`)
        }
        mount_new_volumes(&state.pfx, &mut volumes);
        if state.live_clients().is_empty() {
            let since = *idle_since.get_or_insert_with(Instant::now);
            if let Some(l) = linger_s
                && since.elapsed() >= Duration::from_secs(l)
            {
                state.clear_server(pid);
                return 0;
            }
        } else {
            idle_since = None;
        }
    }
}

fn kill_server(state: &StateDir, signal: Option<i32>) -> i32 {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    let sig = signal
        .and_then(|n| Signal::try_from(n).ok())
        .unwrap_or(Signal::SIGKILL);
    let Some(server) = state.read_server() else {
        return 1;
    };
    for (pid, _) in state.live_clients() {
        if let Ok(p) = i32::try_from(pid) {
            let _ = kill(Pid::from_raw(p), sig);
        }
    }
    let alive = crate::locks::pid_alive(server.pid);
    if alive && let Ok(p) = i32::try_from(server.pid) {
        let _ = kill(Pid::from_raw(p), sig);
    }
    let _ = std::fs::remove_file(state.server_file());
    // Wait (briefly) for the clients to be gone, as `wineserver -k` does.
    let start = Instant::now();
    while !state.live_clients().is_empty() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    if alive { 0 } else { 1 }
}

// ---------------------------------------------------------------------------------------------
// wine

/// `fake-wine` entry point; returns the exit code.
pub fn wine_main(args: &[String]) -> i32 {
    // First, while the ancestry is as this fake was started: initialising the prefix and starting
    // a server can take seconds under load, and a test killed meanwhile (or a host that exited)
    // leaves the fake under pid 1 with no test to find (the R8 race). A test that died before this
    // `main` ran is found through the env or the tree's marker only ([`owner`]).
    let owner = owner();
    let pfx = match prefix_from_env() {
        Ok(p) => p,
        Err(e) => {
            err(&e);
            return 1;
        }
    };
    let Some(program) = args.first() else {
        err("Usage: wine PROGRAM [ARGUMENTS...]");
        return 1;
    };
    let rest = &args[1..];
    let state = StateDir::new(&pfx);
    if !pfx.join("drive_c").exists()
        && let Err(e) = init_prefix(&pfx)
    {
        err(&format!(
            "wine: cannot create prefix {}: {e}",
            pfx.display()
        ));
        return 1;
    }
    let server = match ensure_server(&state) {
        Ok(s) => s,
        Err(e) => {
            err(&e);
            return 1;
        }
    };
    let msync = env_msync();
    if server.msync != msync {
        err(if server.msync {
            MSYNC_CLIENT_OFF
        } else {
            MSYNC_SERVER_OFF
        });
        return 1;
    }
    if host_volumes_file(&pfx).is_some()
        && let Some(why) = unopenable(&pfx, program)
    {
        err(&why);
        return FAILED_TO_OPEN_EXIT;
    }
    let _client = state.register_client(std::process::id(), program);
    let ctx = Ctx {
        state: &state,
        server_pid: server.pid,
        owner,
    };
    if let Some(s) = state.script_for(program) {
        return run_steps(&s.steps, &ctx);
    }
    if let Some(parsed) = Script::from_args(rest) {
        return match parsed {
            Ok(s) => run_steps(&s.steps, &ctx),
            Err(e) => {
                err(&format!("fake-wine: {e}"));
                2
            }
        };
    }
    builtin(program, rest, &ctx)
}

struct Ctx<'a> {
    state: &'a StateDir,
    server_pid: u32,
    /// The test process this fake belongs to ([`owner`]); `None` outside a test runner.
    owner: Option<wtm_model::ProcRef>,
}

/// How often a waiting fake checks that the test it belongs to is still there.
const OWNER_POLL: Duration = Duration::from_millis(250);

/// The exit code of a fake that ended because the test it belongs to is gone.
pub const OWNER_GONE_EXIT: i32 = 125;

/// The test runners whose child is a test process (`cargo nextest` runs each test as a child of
/// `cargo-nextest`; `cargo test` runs the test binary as a child of `cargo`).
const RUNNERS: [&str; 2] = ["cargo-nextest", "cargo"];

/// The process a fake client belongs to: the test process that started its tree, i.e. the
/// ancestor whose parent is the test runner ([`RUNNERS`]). Not the nearest ancestor: a game
/// outlives its host by design (the supervisor spawns it into its own process group, and a new
/// host re-adopts it after a `kill -9`, `t1_a_readopted_game_*`), so only the test itself going
/// away means the fake is left over. `None` outside a test (a hand run, or a shim LaunchServices
/// opened from an unmarked tree) or when the ancestry cannot be read: then the fake behaves as
/// before. A test that nextest kills at its timeout loses its process group, which a fake spawned
/// into its own group escapes; with this, the fake ends instead of running on (orphans of 5 h were
/// seen).
///
/// Resolved as the fake starts ([`wine_main`]), from the first of:
/// 1. [`OWNER_ENV`], as given: a scripted child carries its parent's owner (its own walk would
///    stop at its parent once the parent's host is gone), and a test sets it on fakes it spawns.
/// 2. The nearest [`OWNER_MARKER`] above the fake's executable or `$WINESERVER`: the test that laid
///    out the fake runtime tree ([`crate::fixtures::install_fake_runtime_tree`]). This does not
///    depend on the ancestry, which is gone when a test dies before the fake's `main` runs: an exec
///    stalled for 11 s under load (XProtect) left four supervisor-spawned fakes under pid 1, with a
///    cleared env, for hours.
/// 3. The walk up the ancestry.
///
/// An owner that is already gone ends the fake at its first check, as it should.
fn owner() -> Option<wtm_model::ProcRef> {
    if let Some(o) = std::env::var(OWNER_ENV).ok().and_then(|v| parse_owner(&v)) {
        return Some(o);
    }
    let exe = std::env::current_exe().ok();
    let server = std::env::var_os("WINESERVER").map(PathBuf::from);
    if let Some(o) = marked_owner_above([exe, server].into_iter().flatten()) {
        return Some(o);
    }
    let name = |pid: i32| {
        wtm_sys::procinfo::path(pid)
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
    };
    let mut pid = i32::try_from(std::os::unix::process::parent_id()).ok()?;
    for _ in 0..64 {
        if pid <= 1 {
            return None;
        }
        let info = wtm_sys::procinfo::info(pid).ok()?;
        if info.ppid > 1 && name(info.ppid).is_some_and(|n| RUNNERS.contains(&n.as_str())) {
            return Some(info.proc_ref());
        }
        pid = info.ppid;
    }
    None
}

/// The env var through which a fake hands the test it belongs to ([`owner`]) to the scripted
/// children it starts, and a test names itself on the fakes it spawns ([`owner_value`]), as
/// `<pid>:<start time in µs>`. Fakes the supervisor spawns get a cleared env and find their test
/// through [`OWNER_MARKER`] or their ancestry.
pub const OWNER_ENV: &str = "WTM_FAKE_OWNER";

/// The file through which the test that lays out a fake runtime tree names itself as the owner of
/// the fakes started from it ([`mark_owner`]), as [`OWNER_ENV`]'s value. A fake reads the nearest
/// one above its executable (the path it was started by, a symlink in the tree, not resolved) or
/// above `$WINESERVER` (a shim's copied executable lies outside the tree, its `WINESERVER` inside).
pub const OWNER_MARKER: &str = ".wtm-fake-owner";

/// This process as an owner ([`OWNER_ENV`], [`OWNER_MARKER`]), if its start time can be read.
pub fn owner_value() -> Option<String> {
    let me = i32::try_from(std::process::id()).ok()?;
    wtm_sys::procinfo::proc_ref(me)
        .ok()
        .map(|r| format_owner(&r))
}

/// Names this process as the owner of the fakes started from `dir` or below (writes
/// `<dir>/`[`OWNER_MARKER`]). Only for a directory this process created for itself: a marker that
/// names a process that has gone ends every fake below it at its first check.
pub fn mark_owner(dir: &Path) -> std::io::Result<()> {
    let value = owner_value()
        .ok_or_else(|| std::io::Error::other("cannot read this process's start time"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = scratch_path(dir, OWNER_MARKER);
    std::fs::write(&tmp, value)?;
    std::fs::rename(&tmp, dir.join(OWNER_MARKER)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// A scratch name `<dir>/<stem>.tmp-<pid>-<n>` that no other caller, in this process (any thread)
/// or another, uses at the same time, so concurrent write-then-rename callers never share one.
pub(crate) fn scratch_path(dir: &Path, stem: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("{stem}.tmp-{}-{n}", std::process::id()))
}

/// The owner the nearest readable [`OWNER_MARKER`] above each of `paths` names, the first path
/// that has one winning. Relative paths are skipped.
fn marked_owner_above(paths: impl IntoIterator<Item = PathBuf>) -> Option<wtm_model::ProcRef> {
    paths.into_iter().filter(|p| p.is_absolute()).find_map(|p| {
        p.ancestors()
            .skip(1)
            .find_map(|d| parse_owner(&std::fs::read_to_string(d.join(OWNER_MARKER)).ok()?))
    })
}

fn format_owner(r: &wtm_model::ProcRef) -> String {
    format!("{}:{}", r.pid, r.start_time)
}

fn parse_owner(v: &str) -> Option<wtm_model::ProcRef> {
    let (pid, start) = v.split_once(':')?;
    Some(wtm_model::ProcRef {
        pid: pid.trim().parse().ok()?,
        start_time: start.trim().parse().ok()?,
    })
}

fn ensure_server(state: &StateDir) -> Result<ServerState, String> {
    if let Some(s) = state.live_server() {
        return Ok(s);
    }
    let server = std::env::var_os("WINESERVER")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|e| e.parent().map(|d| d.join("fake-wineserver")))
        })
        .ok_or("wine: cannot find the wineserver (set WINESERVER)")?;
    let status = Command::new(&server)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("wine: cannot start {}: {e}", server.display()))?;
    if !status.success() && state.live_server().is_none() {
        return Err(format!("wine: {} failed ({status})", server.display()));
    }
    let start = Instant::now();
    while start.elapsed() < SERVER_START_DEADLINE {
        if let Some(s) = state.live_server() {
            return Ok(s);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Err("wine: the wineserver did not come up".into())
}

/// Creates the skeleton `wineboot -i` leaves behind. Safe to run from several clients at once
/// (two processes started back to back into a fresh prefix both find no `drive_c`): an entry
/// another client created meanwhile is fine, and each hive is written whole (temp file, rename).
pub fn init_prefix(pfx: &Path) -> std::io::Result<()> {
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    for d in [
        "drive_c/windows/system32",
        "drive_c/windows/syswow64",
        "drive_c/windows/temp",
        "drive_c/Program Files",
        "drive_c/Program Files (x86)",
        "dosdevices",
    ] {
        std::fs::create_dir_all(pfx.join(d))?;
    }
    for d in ["Desktop", "Documents", "Downloads", "AppData/Roaming"] {
        std::fs::create_dir_all(pfx.join("drive_c/users").join(&user).join(d))?;
    }
    for (link, target) in [("c:", "../drive_c"), ("z:", "/")] {
        let p = pfx.join("dosdevices").join(link);
        if std::fs::symlink_metadata(&p).is_err() {
            match std::os::unix::fs::symlink(target, &p) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
    }
    for (hive, rel) in [
        ("system.reg", "\\\\Machine"),
        ("user.reg", "\\\\User\\\\S-1-5-21-0-0-0-1000"),
        ("userdef.reg", "\\\\User\\\\.Default"),
    ] {
        let p = pfx.join(hive);
        if !p.exists() {
            static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = pfx.join(format!(".{hive}.tmp-{}-{n}", std::process::id()));
            std::fs::write(
                &tmp,
                format!("WINE REGISTRY Version 2\n;; All keys relative to {rel}\n\n#arch=win64\n"),
            )?;
            std::fs::rename(&tmp, &p)?;
        }
    }
    std::fs::write(pfx.join(".update-timestamp"), "0\n")?;
    Ok(())
}

/// Maps a Windows path to a host path through `dosdevices/<x>:` (`C:\a` → `<pfx>/drive_c/a`).
pub fn dos_to_unix(pfx: &Path, dos: &str) -> Option<PathBuf> {
    let b = dos.as_bytes();
    if b.len() < 3 || b[1] != b':' {
        return None;
    }
    let drive = format!("{}:", char::from(b[0].to_ascii_lowercase()));
    let base = if drive == "c:" {
        pfx.join("drive_c")
    } else {
        std::fs::canonicalize(pfx.join("dosdevices").join(&drive)).ok()?
    };
    let rel = dos[3..].replace('\\', "/");
    Some(if rel.is_empty() { base } else { base.join(rel) })
}

fn sleep_watching(d: Duration, ctx: &Ctx<'_>) {
    let start = Instant::now();
    let mut orphan_lines = 0usize;
    let mut checked = Instant::now();
    while start.elapsed() < d {
        if checked.elapsed() >= OWNER_POLL {
            checked = Instant::now();
            if ctx
                .owner
                .as_ref()
                .is_some_and(|o| !wtm_sys::procinfo::is_same_process(o))
            {
                err("fake-wine: the test it belongs to is gone; exiting");
                std::process::exit(OWNER_GONE_EXIT);
            }
        }
        std::thread::sleep(
            POLL.min(d.saturating_sub(start.elapsed()))
                .max(Duration::from_millis(1)),
        );
        if orphan_lines < ORPHAN_LINES && !crate::locks::pid_alive(ctx.server_pid) {
            // An orphan of a dead server floods its log (WP-0R.4); capped here.
            for _ in 0..5 {
                if orphan_lines < ORPHAN_LINES {
                    err(SERVER_REGISTER_WAIT);
                    orphan_lines += 1;
                }
            }
        }
    }
}

fn hang_forever(ctx: &Ctx<'_>) -> ! {
    loop {
        sleep_watching(Duration::from_secs(3600), ctx);
    }
}

fn run_steps(steps: &[Step], ctx: &Ctx<'_>) -> i32 {
    for step in steps {
        match step {
            Step::Print(t) => out(t),
            Step::Eprint(t) => err(t),
            Step::PrintEnv(k) => out(&format!(
                "{k}={}",
                std::env::var(k).unwrap_or_else(|_| "<unset>".into())
            )),
            Step::Hud(n) => {
                for l in script::hud_lines(*n, std::process::id()) {
                    err(&l);
                }
            }
            Step::MsyncError => {
                err(MSYNC_CLIENT_OFF);
                return 1;
            }
            Step::Crash => {
                err(PAGE_FAULT);
                if script::winedbg_disabled(std::env::var("WINEDLLOVERRIDES").ok().as_deref()) {
                    return CRASH_EXIT;
                }
                hang_forever(ctx);
            }
            Step::WinedbgHang => {
                err(PAGE_FAULT);
                hang_forever(ctx);
            }
            Step::Sleep(ms) => sleep_watching(Duration::from_millis(*ms), ctx),
            Step::Hang => hang_forever(ctx),
            Step::Window => out("fake-window"),
            Step::Child(steps) => spawn_child(steps, ctx),
            Step::Exit(n) => return *n,
        }
    }
    0
}

fn spawn_child(steps: &[Step], ctx: &Ctx<'_>) {
    let Ok(exe) = std::env::current_exe() else {
        err("fake-wine: current_exe failed");
        return;
    };
    let cwd = ctx.state.pfx.join("drive_c/windows");
    let _ = std::fs::create_dir_all(&cwd);
    let child = Script {
        steps: steps.to_vec(),
    };
    let mut cmd = Command::new(exe);
    cmd.arg(FAKE_CHILD_EXE)
        .args(child.to_args())
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .process_group(0);
    // The child's own walk stops at this fake once this fake's host is gone, so it is told.
    match &ctx.owner {
        Some(o) => cmd.env(OWNER_ENV, format_owner(o)),
        None => cmd.env_remove(OWNER_ENV),
    };
    match cmd.spawn() {
        Ok(mut c) => {
            out(&format!("fake-child pid={}", c.id()));
            wait_registered(ctx.state, &mut c);
        }
        Err(e) => err(&format!("fake-wine: cannot start child: {e}")),
    }
}

/// Waits until a scripted child has registered with the prefix (or exited), bounded by
/// [`CHILD_REGISTER_DEADLINE`]. Wine's `CreateProcess` returns only once the wineserver knows the
/// new process, so a parent that exits straight after starting a child never leaves the prefix
/// looking empty (and its server free to linger out) while the child is still starting.
fn wait_registered(state: &StateDir, child: &mut std::process::Child) {
    let entry = state.clients_dir().join(child.id().to_string());
    let start = Instant::now();
    while start.elapsed() < CHILD_REGISTER_DEADLINE {
        if entry.exists() || !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    err("fake-wine: the child did not register with the prefix in time");
}

fn builtin(program: &str, args: &[String], ctx: &Ctx<'_>) -> i32 {
    let name = file_name(program).to_ascii_lowercase();
    let stem = name.strip_suffix(".exe").unwrap_or(&name).to_owned();
    match stem.as_str() {
        "wineboot" => wineboot(args, ctx),
        "reg" => reg(args, ctx),
        "cmd" => cmd(args),
        "taskkill" => taskkill(args, ctx),
        "winecfg" | "explorer" | "start" | "regedit" => 0,
        _ => match script::known_app(program, args) {
            Some(s) => run_steps(&s.steps, ctx),
            None => {
                out(&format!("fake-wine: ran {program} {}", args.join(" ")));
                0
            }
        },
    }
}

fn wineboot(args: &[String], ctx: &Ctx<'_>) -> i32 {
    let mode = args.first().map(String::as_str).unwrap_or("-i");
    match mode {
        "-i" | "--init" | "-u" | "--update" => match init_prefix(&ctx.state.pfx) {
            Ok(()) => 0,
            Err(e) => {
                err(&format!("wineboot: {e}"));
                1
            }
        },
        "-s" | "-e" | "-r" | "-k" | "-f" | "--shutdown" | "--end-session" | "--restart"
        | "--kill" | "--force" => 0,
        other => {
            err(&format!("wineboot: unknown option {other}"));
            1
        }
    }
}

fn arg_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a.eq_ignore_ascii_case(flag))
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn parse_reg_key(full: &str) -> Option<(Hive, String)> {
    let canon = crate::registry::canonical_key(full).ok()?;
    for hive in [Hive::UserDefault, Hive::System, Hive::User] {
        let root = hive.root();
        if canon.eq_ignore_ascii_case(root) {
            return Some((hive, String::new()));
        }
        if let Some(rest) = canon.strip_prefix(&format!("{root}\\")) {
            return Some((hive, rest.to_owned()));
        }
    }
    None
}

fn parse_reg_data(ty: &str, text: &str) -> Option<RegData> {
    let num = |s: &str| -> Option<u64> {
        match s.strip_prefix("0x") {
            Some(h) => u64::from_str_radix(h, 16).ok(),
            None => s.parse().ok(),
        }
    };
    Some(match ty.to_ascii_uppercase().as_str() {
        "REG_SZ" => RegData::Sz(text.to_owned()),
        "REG_EXPAND_SZ" => RegData::ExpandSz(text.to_owned()),
        "REG_MULTI_SZ" => RegData::MultiSz(text.split("\\0").map(str::to_owned).collect()),
        "REG_DWORD" => RegData::Dword(u32::try_from(num(text)?).ok()?),
        "REG_QWORD" => RegData::Qword(num(text)?),
        "REG_BINARY" => RegData::Binary(
            (0..text.len() / 2)
                .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16))
                .collect::<Result<_, _>>()
                .ok()?,
        ),
        _ => return None,
    })
}

fn reg(args: &[String], ctx: &Ctx<'_>) -> i32 {
    let Some(sub) = args.first().map(|s| s.to_ascii_lowercase()) else {
        err("reg: missing operation");
        return 1;
    };
    let cmd = if sub == "import" {
        let Some(file) = args
            .get(1)
            .and_then(|f| wtm_model::DosPath::new(f.as_str()).ok())
        else {
            err("reg: import needs a Windows path");
            return 1;
        };
        RegCmd::Import { file }
    } else {
        let Some((hive, key)) = args.get(1).and_then(|k| parse_reg_key(k)) else {
            err("reg: invalid key name");
            return 1;
        };
        let value = if args.iter().any(|a| a.eq_ignore_ascii_case("/ve")) {
            Some(String::new())
        } else {
            arg_after(args, "/v").map(str::to_owned)
        };
        match sub.as_str() {
            "add" => {
                let data = match arg_after(args, "/d") {
                    Some(text) => {
                        let ty = arg_after(args, "/t").unwrap_or("REG_SZ");
                        match parse_reg_data(ty, text) {
                            Some(d) => Some(d),
                            None => {
                                err("reg: invalid data");
                                return 1;
                            }
                        }
                    }
                    None => None,
                };
                match value {
                    Some(v) => RegCmd::Add {
                        op: RegOp {
                            hive,
                            key,
                            value: v,
                            data: Some(data.unwrap_or(RegData::Sz(String::new()))),
                        },
                    },
                    None => {
                        // `reg add <key>` creates the key only.
                        let full = hive_key(hive, &key);
                        ctx.state.with_registry(|s| s.add(&full, None, None));
                        out("The operation completed successfully.");
                        return 0;
                    }
                }
            }
            "delete" => RegCmd::Delete { hive, key, value },
            "query" => RegCmd::Query { hive, key, value },
            other => {
                err(&format!("reg: unsupported operation {other}"));
                return 1;
            }
        }
    };
    let pfx = ctx.state.pfx.clone();
    let reader = move |dos: &str| dos_to_unix(&pfx, dos).and_then(|p| std::fs::read(p).ok());
    let (code, text) = ctx.state.with_registry(|s| s.run(&cmd, &reader));
    print!("{text}");
    flush();
    code
}

fn cmd(args: &[String]) -> i32 {
    let rest: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .skip_while(|a| a.eq_ignore_ascii_case("/c"))
        .collect();
    match rest.first().map(|s| s.to_ascii_lowercase()) {
        Some(c) if c == "exit" => rest.get(1).and_then(|n| n.parse().ok()).unwrap_or(0),
        Some(c) if c == "echo" => {
            out(&rest[1..].join(" "));
            0
        }
        _ => 0,
    }
}

fn taskkill(args: &[String], ctx: &Ctx<'_>) -> i32 {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    let Some(target) = arg_after(args, "/im") else {
        err("ERROR: Invalid syntax. Use /im <image>.");
        return 1;
    };
    let me = std::process::id();
    let mut hit = 0;
    for (pid, prog) in ctx.state.live_clients() {
        if pid != me
            && file_name(&prog).eq_ignore_ascii_case(target)
            && let Ok(p) = i32::try_from(pid)
            && kill(Pid::from_raw(p), Signal::SIGTERM).is_ok()
        {
            hit += 1;
        }
    }
    if hit == 0 {
        out(&format!("ERROR: The process \"{target}\" not found."));
        return 128;
    }
    out(&format!(
        "SUCCESS: Sent termination signal to the process \"{target}\"."
    ));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(pfx: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(pfx.join("dosdevices"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// The fake mountmgr follows Wine's `add_drive`: the lowest letter with neither `x:` nor
    /// `x::`, the letter whose `x::` names the device over a lower free one (and over its `x:`),
    /// no letter at all when every one is mapped or holds a dangling `x::`; `force` takes its
    /// letter. Each assignment records `"x:"="floppy"`.
    #[test]
    fn the_fake_mountmgr_assigns_letters_as_wine_does() {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        init_prefix(&pfx).unwrap();
        let volume = |dev: &str, force: Option<char>| HostVolume {
            device: dev.into(),
            mount: d.path().join(format!("Volumes/{dev}")),
            force,
        };
        let bambu = volume("/dev/rdisk-fake4s1", None);
        assert_eq!(HostVolume::parse(&bambu.line()), Some(bambu.clone()));
        let spaced = HostVolume::parse("force=D /dev/r1 /Volumes/Bambu Connect 2.5").unwrap();
        assert_eq!(spaced.force, Some('d'));
        assert_eq!(spaced.mount, PathBuf::from("/Volumes/Bambu Connect 2.5"));

        assert_eq!(mount_volume(&pfx, &bambu), Some('d'));
        assert_eq!(names(&pfx), ["c:", "d:", "d::", "z:"]);
        let hive = std::fs::read_to_string(pfx.join("system.reg")).unwrap();
        assert!(hive.contains("[Software\\\\Wine\\\\Drives]"), "{hive}");
        assert!(hive.contains("\"d:\"=\"floppy\""), "{hive}");

        // The template's `d::` survives into a clone whose `d:` is the game: the volume takes
        // `d:` back (the sitting's Red Eclipse 2 failure).
        let game = d.path().join("game");
        std::fs::remove_file(pfx.join("dosdevices/d:")).unwrap();
        std::os::unix::fs::symlink(&game, pfx.join("dosdevices/d:")).unwrap();
        assert_eq!(mount_volume(&pfx, &bambu), Some('d'));
        assert_eq!(
            std::fs::read_link(pfx.join("dosdevices/d:")).unwrap(),
            bambu.mount
        );

        // Without `d::`, a mapped `d:` is in use: the volume gets `e:`.
        std::fs::remove_file(pfx.join("dosdevices/d::")).unwrap();
        std::fs::remove_file(pfx.join("dosdevices/d:")).unwrap();
        std::os::unix::fs::symlink(&game, pfx.join("dosdevices/d:")).unwrap();
        assert_eq!(mount_volume(&pfx, &bambu), Some('e'));
        assert_eq!(std::fs::read_link(pfx.join("dosdevices/d:")).unwrap(), game);
        let hive = std::fs::read_to_string(pfx.join("system.reg")).unwrap();
        assert_eq!(hive.matches("[Software\\\\Wine\\\\Drives]").count(), 1);
        assert!(hive.contains("\"e:\"=\"floppy\""), "{hive}");

        // Every letter mapped or holding a dangling `x::`: nothing is assigned.
        std::fs::remove_file(pfx.join("dosdevices/e:")).unwrap();
        std::fs::remove_file(pfx.join("dosdevices/e::")).unwrap();
        for c in 'e'..='y' {
            std::os::unix::fs::symlink("/dev/null/reserved", pfx.join(format!("dosdevices/{c}::")))
                .unwrap();
        }
        let before = names(&pfx);
        assert_eq!(
            mount_volume(&pfx, &volume("/dev/rdisk-fake5s1", None)),
            None
        );
        assert_eq!(names(&pfx), before);
        assert_eq!(
            mount_volume(&pfx, &volume("/dev/rdisk-fake5s1", Some('d'))),
            Some('d')
        );
        assert_eq!(
            std::fs::read_link(pfx.join("dosdevices/d::")).unwrap(),
            PathBuf::from("/dev/rdisk-fake5s1")
        );
    }

    /// With host volumes listed, a server start mounts them before its first client runs, and
    /// a client fails to open a program its drive no longer leads to (exit 53).
    #[test]
    fn host_volumes_mount_at_the_server_start_and_programs_open_through_their_drive() {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("prefixes/g/pfx");
        init_prefix(&pfx).unwrap();
        assert!(host_volumes_file(&pfx).is_none());
        assert!(unopenable(&pfx, "C:\\windows\\system32\\cmd.exe").is_none());
        let game = d.path().join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("Game.exe"), b"MZ").unwrap();
        std::os::unix::fs::symlink(&game, pfx.join("dosdevices/d:")).unwrap();
        assert!(unopenable(&pfx, "D:\\Game.exe").is_none());
        assert_eq!(
            unopenable(&pfx, "D:\\bin\\amd64\\Game.exe").as_deref(),
            Some("wine: failed to open \"D:\\bin\\amd64\\Game.exe\"")
        );
        let v = HostVolume {
            device: "/dev/rdisk-fake4s1".into(),
            mount: d.path().join("Volumes/Bambu"),
            force: None,
        };
        std::fs::write(
            d.path().join(HOST_VOLUMES_FILE),
            format!("# a DMG\n{}\n", v.line()),
        )
        .unwrap();
        assert_eq!(
            host_volumes_file(&pfx),
            Some(d.path().join(HOST_VOLUMES_FILE))
        );
        let mut seen = Vec::new();
        mount_new_volumes(&pfx, &mut seen);
        assert_eq!(seen, std::slice::from_ref(&v));
        assert_eq!(names(&pfx), ["c:", "d:", "e:", "e::", "z:"]);
        // `force=d` takes `d:` at this prefix's first mount of the volume only.
        let forced = HostVolume {
            device: "/dev/rdisk-fake5s1".into(),
            mount: d.path().join("Volumes/Forced"),
            force: Some('d'),
        };
        std::fs::write(
            d.path().join(HOST_VOLUMES_FILE),
            format!("{}\n", forced.line()),
        )
        .unwrap();
        for round in 0..2 {
            std::fs::remove_file(pfx.join("dosdevices/d:")).unwrap();
            std::os::unix::fs::symlink(&game, pfx.join("dosdevices/d:")).unwrap();
            let _ = std::fs::remove_file(pfx.join("dosdevices/d::"));
            let _ = std::fs::remove_file(pfx.join("dosdevices/f:"));
            let _ = std::fs::remove_file(pfx.join("dosdevices/f::"));
            mount_new_volumes(&pfx, &mut Vec::new());
            let d_now = std::fs::read_link(pfx.join("dosdevices/d:")).unwrap();
            if round == 0 {
                assert_eq!(d_now, forced.mount);
            } else {
                assert_eq!(d_now, game, "the rules again");
                assert_eq!(
                    std::fs::read_link(pfx.join("dosdevices/f:")).unwrap(),
                    forced.mount
                );
            }
        }
        std::fs::remove_file(pfx.join("dosdevices/e:")).unwrap();
        mount_new_volumes(&pfx, &mut seen);
        assert!(
            std::fs::symlink_metadata(pfx.join("dosdevices/e:")).is_err(),
            "a volume mounts once per server"
        );
    }

    /// A fake finds the test that laid out its tree through the nearest owner marker above its
    /// executable as started (a symlink in the tree, not the binary it names) or above
    /// `$WINESERVER`; a relative path and a damaged marker are passed over.
    #[test]
    fn the_nearest_owner_marker_names_the_test() {
        use wtm_model::ProcRef;
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        let tree = data.join("rt/wswine.bundle");
        std::fs::create_dir_all(tree.join("bin")).unwrap();
        let target = d.path().join("target/debug");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("fake-wine"), b"").unwrap();
        std::os::unix::fs::symlink(target.join("fake-wine"), tree.join("bin/wine")).unwrap();
        let wine = tree.join("bin/wine");
        assert_eq!(marked_owner_above([wine.clone()]), None);
        std::fs::write(data.join(OWNER_MARKER), "1:2").unwrap();
        let outer = ProcRef {
            pid: 1,
            start_time: 2,
        };
        assert_eq!(marked_owner_above([wine.clone()]), Some(outer));
        mark_owner(&tree).unwrap();
        let me = wtm_sys::procinfo::proc_ref(i32::try_from(std::process::id()).unwrap()).unwrap();
        assert_eq!(owner_value(), Some(format_owner(&me)));
        assert_eq!(marked_owner_above([wine.clone()]), Some(me), "the nearest");
        assert!(wtm_sys::procinfo::is_same_process(&me));
        assert_eq!(
            marked_owner_above([
                target.join("fake-wine"),
                PathBuf::from("rt/wswine.bundle/bin/wine"),
            ]),
            None,
            "not through the symlink's target, nor a relative path"
        );
        // A shim's copied executable lies outside the tree; its `WINESERVER` inside.
        assert_eq!(
            marked_owner_above([target.join("fake-wine"), tree.join("bin/wineserver")]),
            Some(me)
        );
        std::fs::write(tree.join(OWNER_MARKER), "garbage").unwrap();
        assert_eq!(marked_owner_above([wine]), Some(outer));
    }

    #[test]
    fn dos_paths_map_into_the_prefix() {
        let d = tempfile::tempdir().unwrap();
        init_prefix(d.path()).unwrap();
        assert_eq!(
            dos_to_unix(d.path(), "C:\\windows\\temp\\a.reg").unwrap(),
            d.path().join("drive_c/windows/temp/a.reg")
        );
        assert_eq!(
            dos_to_unix(d.path(), "Z:\\tmp").unwrap(),
            PathBuf::from("/tmp")
        );
        assert!(dos_to_unix(d.path(), "Q:\\x").is_none());
        assert!(dos_to_unix(d.path(), "rel").is_none());
        assert!(d.path().join("system.reg").is_file());
        assert!(d.path().join("dosdevices/c:").exists());
    }

    /// The flake of `direct_prefix_processes::stop_kill_all_ends_every_process` (contract-changes
    /// WP-1.2 item 11): two clients started back to back into a fresh prefix raced here, and the
    /// loser exited with `cannot create prefix …: File exists` before the test saw it alive.
    #[test]
    fn concurrent_clients_initialise_one_prefix() {
        let d = tempfile::tempdir().unwrap();
        for round in 0..20 {
            let pfx = d.path().join(format!("pfx-{round}"));
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    let (pfx, barrier) = (pfx.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        barrier.wait();
                        init_prefix(&pfx)
                    })
                })
                .collect();
            for t in threads {
                t.join()
                    .unwrap()
                    .unwrap_or_else(|e| panic!("round {round}: {e}"));
            }
            assert!(pfx.join("dosdevices/c:").exists() && pfx.join("dosdevices/z:").exists());
            let hive = std::fs::read_to_string(pfx.join("system.reg")).unwrap();
            assert!(hive.starts_with("WINE REGISTRY Version 2\n"), "{hive:?}");
        }
    }

    #[test]
    fn server_state_round_trips() {
        let d = tempfile::tempdir().unwrap();
        let st = StateDir::new(d.path());
        assert!(st.read_server().is_none());
        let me = std::process::id();
        st.write_server(&ServerState {
            pid: me,
            msync: true,
            linger_s: None,
        })
        .unwrap();
        assert_eq!(
            st.live_server(),
            Some(ServerState {
                pid: me,
                msync: true,
                linger_s: None
            })
        );
        st.clear_server(me + 1);
        assert!(st.read_server().is_some());
        st.clear_server(me);
        assert!(st.read_server().is_none());
    }

    #[test]
    fn script_overrides_and_reg_parsing() {
        let d = tempfile::tempdir().unwrap();
        let st = StateDir::new(d.path());
        std::fs::create_dir_all(&st.dir).unwrap();
        std::fs::write(st.dir.join("script"), "# c\nwineboot hang\n* exit:4\n").unwrap();
        assert_eq!(st.script_for("wineboot"), Some(Script::hangs()));
        assert_eq!(
            st.script_for("C:\\x\\Game.exe"),
            Some(Script::exits_with(4))
        );
        assert_eq!(
            parse_reg_key("HKCU\\Software\\Wine"),
            Some((Hive::User, "Software\\Wine".into()))
        );
        assert_eq!(
            parse_reg_key("HKEY_USERS\\.Default\\X"),
            Some((Hive::UserDefault, "X".into()))
        );
        assert_eq!(parse_reg_key("HKLM"), Some((Hive::System, String::new())));
        assert!(parse_reg_key("HKCR\\x").is_none());
        assert_eq!(
            parse_reg_data("REG_DWORD", "0x10"),
            Some(RegData::Dword(16))
        );
        assert_eq!(parse_reg_data("reg_qword", "7"), Some(RegData::Qword(7)));
        assert_eq!(
            parse_reg_data("REG_BINARY", "0aff"),
            Some(RegData::Binary(vec![10, 255]))
        );
        assert!(parse_reg_data("REG_NONE", "x").is_none());
        assert_eq!(cmd(&["/c".into(), "exit".into(), "9".into()]), 9);
    }
}
