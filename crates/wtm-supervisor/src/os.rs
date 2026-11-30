//! The operating-system facilities the supervisor uses, behind one trait ([`Os`]).
//!
//! - **Why a trait.** T1 tests wrap [`SystemOs`] to fake what fake Wine cannot show (windows).
//! - **[`SystemOs`] is `wtm-sys`** (WP-1.4, the only crate with FFI): `spawn` (`posix_spawn` of a
//!   `GuardedExec`, `SETPGROUP`, `CLOEXEC_DEFAULT`, `addchdir`, the QoS rule of §7.3: games and
//!   user-initiated tools unclamped, utility/background clamped), `procinfo` (`proc_listallpids`,
//!   `KERN_PROCARGS2`, `proc_pidinfo` start times in µs, `PROC_PIDVNODEPATHINFO` cwds, mapped files
//!   from `PROC_PIDREGIONPATHINFO2`), `windows` (`CGWindowListCopyWindowInfo`), `screenlock`,
//!   `activation` (front app, LaunchServices bundle id, and an app's display name from `lsappinfo`'s
//!   whole record, bounded, which only the R1 checks read) and `notify` (the Game Mode key). Only
//!   the record lock on Wine's server lock file stays outside it (`F_GETLK`, through `nix`).
//! - **Every probe is bounded:** the FFI reads are syscalls; the one tool run has
//!   [`PROBE_DEADLINE`] (ARCHITECTURE §19).
//! - **Attribution data** (§7.5 step 1): argv (`KERN_PROCARGS2`, which Wine rewrites to the
//!   Windows command line), the cwd and the mapped files (the executable, `ntdll.so` and, for
//!   every Wine client, a `tmpmap-*` file in its wineserver's directory, which is how a client is
//!   tied to its server even when its cwd lies outside every prefix; measured for CC-0R1-3, see
//!   the interface doc).

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_model::{GuardedExec, Qos};

/// The deadline of the one system-tool probe (`lsappinfo`).
pub const PROBE_DEADLINE: Duration = Duration::from_secs(20);

/// A signal the supervisor sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sig {
    Term,
    Kill,
}

impl Sig {
    fn sys(self) -> wtm_sys::spawn::Signal {
        match self {
            Sig::Term => wtm_sys::spawn::Signal::Term,
            Sig::Kill => wtm_sys::spawn::Signal::Kill,
        }
    }
}

/// One child to start (§7.3): exactly `exec` (program, argv, the complete environment, cwd; the
/// SIP guard already ran), stdin `/dev/null`, stdout and stderr appended to `log` (a file, never
/// a pipe), its own process group, at `qos`.
#[derive(Debug, Clone, Copy)]
pub struct SpawnRequest<'a> {
    pub exec: &'a GuardedExec,
    pub log: &'a Path,
    pub qos: Qos,
}

/// How a process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

impl Exit {
    /// The exit code, or `128 + signal` for a signalled process.
    pub fn status(self) -> i32 {
        self.code.or(self.signal.map(|s| 128 + s)).unwrap_or(-1)
    }
}

/// A child the supervisor started.
pub trait ChildProcess: Send + Sync {
    fn pid(&self) -> i32;
    /// `Some` once the child has exited (it is reaped then).
    fn try_wait(&mut self) -> io::Result<Option<Exit>>;
}

/// One process as `proc_pidinfo` sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    /// Microseconds since the epoch (see [`same_start`]).
    pub start_time: u64,
    pub zombie: bool,
    /// The argument vector as one string, joined by spaces as `ps args` shows it (Wine rewrites
    /// it to the Windows command line); the kernel's name when the args cannot be read.
    pub args: String,
}

/// A window (owner pid and bounds need no Screen Recording grant [M S04]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowInfo {
    pub pid: i32,
    pub layer: i32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// On screen now (`kCGWindowIsOnscreen`). [`Os::windows`] lists only these;
    /// [`Os::all_windows`] also lists the others: a window on a Space that is not shown (another
    /// app's full-screen Space, CCR-3.6-4), a minimized one and a hidden (ordered-out) one, which
    /// this flag does not tell apart.
    pub on_screen: bool,
}

impl WindowInfo {
    /// Whether the window's bounds are exactly `r`'s (a fullscreen window covers its display).
    pub fn covers(&self, r: &Rect) -> bool {
        (self.x, self.y, self.width, self.height) == (r.x, r.y, r.width, r.height)
    }
}

/// A display's frame in global display points (origin at the main display's top-left), as window
/// bounds are given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// A registration for gamepolicyd's notify key (`com.apple.system.game_mode_status_changed`):
/// one per session, so two sessions never take each other's posts.
pub trait GameModeWatch: Send {
    /// Whether the key was posted since the last call (the first call says `true`).
    fn changed(&mut self) -> bool;
}

/// What LaunchServices knows about a process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppIdentity {
    pub bundle_id: Option<String>,
    pub name: Option<String>,
}

/// gamepolicyd's Game Mode status (ARCHITECTURE §11.6): the value of the notify key
/// `com.apple.system.game_mode_status_changed` (0 off, 1 on, 2 paused [M S04]) and the message of
/// its log line `Game mode status is now on|paused|off.` Both are gamepolicyd's own words, so
/// `On` here always means gamepolicyd said "on"; `Paused` (identified, but not frontmost or not
/// fullscreen) is never read as `On`, whoever is frontmost (run-1 row 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameModeStatus {
    Off,
    On,
    Paused,
}

/// The message gamepolicyd logs when the status changes.
const STATUS_MESSAGE: &str = "Game mode status is now ";

impl GameModeStatus {
    /// The notify key's state (0 off, 1 on, 2 paused); `None` for any other value.
    pub fn from_key_state(v: u64) -> Option<GameModeStatus> {
        match v {
            0 => Some(GameModeStatus::Off),
            1 => Some(GameModeStatus::On),
            2 => Some(GameModeStatus::Paused),
            _ => None,
        }
    }

    /// The status of one unified-log line of gamepolicyd (`log stream`/`log show`, any style):
    /// `… gamepolicyd[762:4b6ddb] [com.apple.gamepolicyd:Common] Game mode status is now on.`
    /// `None` for every other line, including one that does not name gamepolicyd.
    pub fn from_log_line(line: &str) -> Option<GameModeStatus> {
        let at = line.find(STATUS_MESSAGE)?;
        if !line[..at].contains("gamepolicyd") {
            return None;
        }
        let word = line[at + STATUS_MESSAGE.len()..]
            .trim_end()
            .trim_end_matches('.');
        match word {
            "on" => Some(GameModeStatus::On),
            "paused" => Some(GameModeStatus::Paused),
            "off" => Some(GameModeStatus::Off),
            _ => None,
        }
    }

    /// Every status gamepolicyd logged in `log`, in order.
    pub fn from_log(log: &str) -> Vec<GameModeStatus> {
        log.lines()
            .filter_map(GameModeStatus::from_log_line)
            .collect()
    }

    /// `off`, `on` or `paused` (gamepolicyd's word).
    pub fn key(self) -> &'static str {
        match self {
            GameModeStatus::Off => "off",
            GameModeStatus::On => "on",
            GameModeStatus::Paused => "paused",
        }
    }
}

/// The OS facilities the supervisor uses. Blocking: async callers use `spawn_blocking`.
pub trait Os: Send + Sync + 'static {
    fn spawn(&self, req: &SpawnRequest<'_>) -> io::Result<Box<dyn ChildProcess>>;
    /// Every live process (zombies flagged).
    fn processes(&self) -> io::Result<Vec<ProcInfo>>;
    /// One process, if it exists.
    fn process(&self, pid: i32) -> io::Result<Option<ProcInfo>> {
        Ok(self.processes()?.into_iter().find(|p| p.pid == pid))
    }
    /// Every process's current directory.
    fn cwds(&self) -> io::Result<Vec<(i32, PathBuf)>>;
    /// Every process's mapped files (`txt`): its executable, its libraries, mapped files.
    fn mappings(&self) -> io::Result<Vec<(i32, PathBuf)>>;
    /// The mapped files of the processes `pids` only (the first-window check asks about a few).
    fn mappings_of(&self, pids: &[i32]) -> io::Result<Vec<(i32, PathBuf)>> {
        Ok(self
            .mappings()?
            .into_iter()
            .filter(|(p, _)| pids.contains(p))
            .collect())
    }
    /// Sends `sig` to `pid`; false when there is no such process.
    fn signal(&self, pid: i32, sig: Sig) -> bool;
    /// Sends `sig` to the process group `pgid`.
    fn signal_group(&self, pgid: i32, sig: Sig) -> bool;
    /// Whether `pid` exists (a zombie counts; callers reap their own children).
    fn alive(&self, pid: i32) -> bool;
    /// The on-screen windows.
    fn windows(&self) -> io::Result<Vec<WindowInfo>>;
    /// Every window, on screen or not ([`WindowInfo::on_screen`]); by default the
    /// on-screen ones only.
    fn all_windows(&self) -> io::Result<Vec<WindowInfo>> {
        self.windows()
    }
    /// The active displays' frames (empty: unknown, so no window counts as fullscreen).
    fn display_frames(&self) -> Vec<Rect> {
        Vec::new()
    }
    /// Whether the console session's screen is locked (`None`: unknown).
    fn screen_locked(&self) -> Option<bool>;
    fn frontmost_pid(&self) -> Option<i32>;
    /// LaunchServices' bundle id of a running app (polled while a shim session runs).
    fn bundle_id(&self, pid: i32) -> Option<String> {
        self.app_identity(pid).and_then(|i| i.bundle_id)
    }
    /// The bundle id and the display name (the R1 checks).
    fn app_identity(&self, pid: i32) -> Option<AppIdentity>;
    /// gamepolicyd's Game Mode status as it publishes it in the notify key
    /// `com.apple.system.game_mode_status_changed` (`None`: unreadable or an unknown value).
    /// `On` is only ever gamepolicyd's own "on"; `Paused` stays `Paused` (run-1 row 6).
    fn game_mode_status(&self) -> Option<GameModeStatus>;
    /// A registration that says when gamepolicyd posts its key (`None`: none, so only the timed
    /// probes read the status).
    fn game_mode_watch(&self) -> Option<Box<dyn GameModeWatch>> {
        None
    }
    /// gamepolicyd's log over the last `last` (`log show`, bounded; `None` when it cannot be
    /// read). Read once at a short session's end ("Attended run 2 fixes" item 3).
    fn game_mode_log(&self, _last: std::time::Duration) -> Option<String> {
        None
    }
    /// The pid holding the record lock on Wine's `<server dir>/lock` (how `wineserver -k` finds
    /// the server it kills).
    fn server_lock_owner(&self, lock_file: &Path) -> Option<i32>;
}

/// Whether two start times name the same process start. `wtm-sys` reads them in µs; journal
/// rows written before it (`ps lstart`, whole seconds) still match within a second.
pub fn same_start(a: u64, b: u64) -> bool {
    a.abs_diff(b) < 1_000_000
}

/// Microseconds since the epoch, now.
pub fn now_micros() -> u64 {
    wtm_sys::procinfo::now_micros()
}

/// The production [`Os`]: `wtm-sys`, see the module docs.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemOs;

struct SysChild(wtm_sys::spawn::Child);

impl ChildProcess for SysChild {
    fn pid(&self) -> i32 {
        self.0.pid()
    }

    fn try_wait(&mut self) -> io::Result<Option<Exit>> {
        use std::os::unix::process::ExitStatusExt as _;
        Ok(self.0.try_wait()?.map(|s| Exit {
            code: s.code(),
            signal: s.signal(),
        }))
    }
}

/// Opens `path` for appending (creating it and its directory).
pub fn open_append(path: &Path) -> io::Result<std::fs::File> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
}

/// The argv of `pid` joined as `ps args` shows it (Wine keeps the original `argc`, so trailing
/// empty strings are dropped), else the kernel's name.
fn args_of(pid: i32, name: &str) -> String {
    match wtm_sys::procinfo::args(pid) {
        Ok(a) if !a.argv.is_empty() => a.argv.join(" ").trim_end().to_owned(),
        _ => name.to_owned(),
    }
}

fn proc_info(i: wtm_sys::procinfo::ProcInfo) -> ProcInfo {
    ProcInfo {
        args: args_of(i.pid, &i.name),
        pid: i.pid,
        ppid: i.ppid,
        pgid: i.pgid,
        start_time: i.start_time,
        zombie: i.zombie,
    }
}

/// Our own user's live processes (the sweep and the R27 check only ever look at those; another
/// user's cwd and mappings cannot be read anyway).
fn own_pids() -> io::Result<Vec<i32>> {
    let uid = wtm_sys::procinfo::current_uid();
    Ok(wtm_sys::procinfo::all_pids()?
        .into_iter()
        .filter(|p| {
            wtm_sys::procinfo::info(*p).is_ok_and(|i| i.uid == uid && !i.zombie && i.pid > 0)
        })
        .collect())
}

impl Os for SystemOs {
    fn spawn(&self, req: &SpawnRequest<'_>) -> io::Result<Box<dyn ChildProcess>> {
        // Opened here, not in the child, so a bad log path is an error of ours (not a child
        // that exits 127), and the directory exists.
        let out = open_append(req.log)?;
        let opts = wtm_sys::spawn::SpawnOptions {
            qos: req.qos,
            new_process_group: true,
            stdin: wtm_sys::spawn::Stdio::Null,
            stdout: wtm_sys::spawn::Stdio::Fd(out.into()),
            stderr: None,
        };
        Ok(Box::new(SysChild(wtm_sys::spawn::spawn(req.exec, opts)?)))
    }

    fn processes(&self) -> io::Result<Vec<ProcInfo>> {
        Ok(wtm_sys::procinfo::all_pids()?
            .into_iter()
            .filter(|p| *p > 0)
            .filter_map(|p| wtm_sys::procinfo::info(p).ok())
            .map(proc_info)
            .collect())
    }

    fn process(&self, pid: i32) -> io::Result<Option<ProcInfo>> {
        if pid <= 0 {
            return Ok(None);
        }
        match wtm_sys::procinfo::info(pid) {
            Ok(i) => Ok(Some(proc_info(i))),
            Err(e) if e.raw_os_error() == Some(nix::libc::ESRCH) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn cwds(&self) -> io::Result<Vec<(i32, PathBuf)>> {
        Ok(own_pids()?
            .into_iter()
            .filter_map(|p| wtm_sys::procinfo::cwd(p).ok().map(|c| (p, c)))
            .collect())
    }

    fn mappings(&self) -> io::Result<Vec<(i32, PathBuf)>> {
        self.mappings_of(&own_pids()?)
    }

    fn mappings_of(&self, pids: &[i32]) -> io::Result<Vec<(i32, PathBuf)>> {
        let mut v = Vec::new();
        for &p in pids {
            // A process that exits during the walk has no mappings left to attribute.
            if let Ok(files) = wtm_sys::procinfo::mapped_files(p) {
                v.extend(files.into_iter().map(|f| (p, f)));
            }
        }
        Ok(v)
    }

    fn signal(&self, pid: i32, sig: Sig) -> bool {
        pid > 0 && wtm_sys::procinfo::exists(pid) && wtm_sys::spawn::kill(pid, sig.sys()).is_ok()
    }

    fn signal_group(&self, pgid: i32, sig: Sig) -> bool {
        pgid > 1 && wtm_sys::spawn::killpg(pgid, sig.sys()).is_ok()
    }

    fn alive(&self, pid: i32) -> bool {
        pid > 0 && wtm_sys::procinfo::exists(pid)
    }

    fn windows(&self) -> io::Result<Vec<WindowInfo>> {
        Ok(wtm_sys::windows::on_screen()
            .into_iter()
            .filter(|w| w.on_screen && w.alpha_milli > 0)
            .map(window_info)
            .collect())
    }

    fn all_windows(&self) -> io::Result<Vec<WindowInfo>> {
        Ok(wtm_sys::windows::all()
            .into_iter()
            .filter(|w| w.alpha_milli > 0)
            .map(window_info)
            .collect())
    }

    fn display_frames(&self) -> Vec<Rect> {
        wtm_sys::display::frames()
            .into_iter()
            .map(|f| Rect {
                x: f.x,
                y: f.y,
                width: i32::try_from(f.width).unwrap_or(i32::MAX),
                height: i32::try_from(f.height).unwrap_or(i32::MAX),
            })
            .collect()
    }

    fn screen_locked(&self) -> Option<bool> {
        Some(wtm_sys::screenlock::is_locked())
    }

    fn frontmost_pid(&self) -> Option<i32> {
        wtm_sys::activation::frontmost_pid()
    }

    fn bundle_id(&self, pid: i32) -> Option<String> {
        wtm_sys::activation::bundle_id_of(pid)
    }

    fn app_identity(&self, pid: i32) -> Option<AppIdentity> {
        let bundle_id = wtm_sys::activation::bundle_id_of(pid);
        let name = lsappinfo_name(pid);
        (bundle_id.is_some() || name.is_some()).then_some(AppIdentity { bundle_id, name })
    }

    fn game_mode_status(&self) -> Option<GameModeStatus> {
        use wtm_sys::notify::GameModeNotify;
        match wtm_sys::notify::game_mode().ok()? {
            GameModeNotify::Off => Some(GameModeStatus::Off),
            GameModeNotify::On => Some(GameModeStatus::On),
            GameModeNotify::Paused => Some(GameModeStatus::Paused),
            GameModeNotify::Other(_) => None,
        }
    }

    fn game_mode_watch(&self) -> Option<Box<dyn GameModeWatch>> {
        wtm_sys::notify::NotifyKey::register(wtm_sys::notify::GAME_MODE_KEY)
            .ok()
            .map(|k| Box::new(NotifyWatch(k)) as Box<dyn GameModeWatch>)
    }

    fn game_mode_log(&self, last: std::time::Duration) -> Option<String> {
        let secs = format!("{}s", last.as_secs().max(1));
        let out = wtm_sys::spawn::run_tool(
            "/usr/bin/log",
            &[
                "show",
                "--style",
                "compact",
                "--info",
                "--last",
                &secs,
                "--predicate",
                "process == \"gamepolicyd\"",
            ],
            crate::telemetry::GAMEPOLICYD_LOG_DEADLINE,
        )
        .ok()?;
        Some(out.stdout)
    }

    fn server_lock_owner(&self, lock_file: &Path) -> Option<i32> {
        use nix::fcntl::{FcntlArg, fcntl};
        use nix::libc;
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(lock_file)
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
        Some(fl.l_pid).filter(|p| *p > 0 && self.alive(*p))
    }
}

/// [`GameModeWatch`] over `wtm-sys`'s notify registration.
struct NotifyWatch(wtm_sys::notify::NotifyKey);

impl GameModeWatch for NotifyWatch {
    fn changed(&mut self) -> bool {
        // An error reads as a post, so the timed probe is never the only one.
        self.0.changed().unwrap_or(true)
    }
}

fn window_info(w: wtm_sys::windows::WindowInfo) -> WindowInfo {
    WindowInfo {
        pid: w.owner_pid,
        layer: w.layer,
        x: w.bounds.x,
        y: w.bounds.y,
        width: i32::try_from(w.bounds.width).unwrap_or(i32::MAX),
        height: i32::try_from(w.bounds.height).unwrap_or(i32::MAX),
        on_screen: w.on_screen,
    }
}

/// `LSDisplayName` of a running app: `wtm-sys`'s `lsappinfo` reader, which reads the whole record
/// (the same on macOS 26 and 27; macOS 27 changed what `info -only name` prints), bounded by
/// [`PROBE_DEADLINE`].
fn lsappinfo_name(pid: i32) -> Option<String> {
    wtm_sys::activation::ls_app_info_of_pid(pid, PROBE_DEADLINE)?.name
}

/// The bundle id and name in `lsappinfo info` output, in every form it has had: the record
/// (`"<name>" ASN:…`, `bundleID="…"`, macOS 26 and 27), macOS 27's `-only <key>` records, and
/// macOS 26's `-only` keys (`"CFBundleIdentifier"="…"`, `"LSDisplayName"="…"`); see
/// `wtm_sys::activation::parse_ls_app_info`.
pub fn parse_lsappinfo_identity(out: &str) -> AppIdentity {
    let info = wtm_sys::activation::parse_ls_app_info(out).unwrap_or_default();
    AppIdentity {
        bundle_id: info.bundle_id,
        name: info.name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use wtm_model::{EnvSet, EnvSource, UnixPath};

    #[test]
    fn parses_lsappinfo() {
        let id = |bundle_id: Option<&str>, name: Option<&str>| AppIdentity {
            bundle_id: bundle_id.map(str::to_owned),
            name: name.map(str::to_owned),
        };
        let shim = "io.github.dsgallups.jmac.lib.x";
        // macOS 26: `info -only name -only bundleID` (keyed values).
        assert_eq!(
            parse_lsappinfo_identity(
                "\"CFBundleIdentifier\"=\"io.github.dsgallups.jmac.lib.x\"\n\"LSDisplayName\"=\"X Game\"\n",
            ),
            id(Some(shim), Some("X Game"))
        );
        // macOS 26 and 27: the whole record, which `lsappinfo_name` reads (27 adds `token=`).
        let record = "\"X Game\" ASN:0x0-0xee2ee2: \n    bundleID=\"io.github.dsgallups.jmac.lib.x\"\n    pid = 47681 type=\"Foreground\" flavor=3\n";
        assert_eq!(
            parse_lsappinfo_identity(record),
            id(Some(shim), Some("X Game"))
        );
        let record_27 = "\"X Game\" ASN:0x0-0x3a53a5: (in front) \n    bundleID=\"io.github.dsgallups.jmac.lib.x\"\n    pid = 9837 token=[sess=N pid=N uid:U g:20,20 pV:1] type=\"Foreground\"\n";
        assert_eq!(
            parse_lsappinfo_identity(record_27),
            id(Some(shim), Some("X Game"))
        );
        // macOS 27: `info -only name` (the name in the head, not `"LSDisplayName"=`).
        assert_eq!(
            parse_lsappinfo_identity(
                "\"X Game\" ASN:0x0-0x3a53a5: (in front) \n    bundleID=[ NULL ] \n    bundle path=[ NULL ] \n    executable path=[ NULL ] \n !cgsConnection !signalled type=[ NULL ]  flavor=[ NULL ]  Version=[ NULL ]  Arch=!!none \n",
            ),
            id(None, Some("X Game"))
        );
        // No such app: nothing.
        assert_eq!(parse_lsappinfo_identity(""), AppIdentity::default());
        assert!(same_start(1_000_000, 1_900_000));
        assert!(!same_start(1_000_000, 2_000_000));
    }

    // gamepolicyd's own lines, verbatim from `log stream --style compact` in attended run 1:
    // `on` from row 2 (`$DEV/attended/run-1/row-2/al01/gamepolicyd.log`), `paused` and `off`
    // from row 6 (`row-6/case/gamemode-gamepolicyd.log`).
    const ON: &str = "2026-11-02 20:47:57.346 Df gamepolicyd[762:4b6ddb] [com.apple.gamepolicyd:Common] Game mode status is now on.";
    const PAUSED: &str = "2026-11-02 20:54:55.072 Df gamepolicyd[762:4d059c] [com.apple.gamepolicyd:Common] Game mode status is now paused.";
    const OFF: &str = "2026-11-02 20:54:55.906 Df gamepolicyd[762:4ced51] [com.apple.gamepolicyd:Common] Game mode status is now off.";
    const ENABLED: &str = "2026-11-02 20:47:57.342 Df gamepolicyd[762:4b6ddb] [com.apple.gamepolicyd:Policy] Game mode enabled.";
    const FOUND: &str = "2026-11-02 20:54:55.069 Df gamepolicyd[762:4ced51] [com.apple.gamepolicyd:Common] Found game GameProcess(Optional(\"d3d11tri-wp15\"), pid=65506, euid=501, labelReason=infoPlist)";

    #[test]
    fn gamepolicyd_status_lines_parse_on_paused_and_off() {
        assert_eq!(GameModeStatus::from_log_line(ON), Some(GameModeStatus::On));
        assert_eq!(
            GameModeStatus::from_log_line(PAUSED),
            Some(GameModeStatus::Paused)
        );
        assert_eq!(
            GameModeStatus::from_log_line(OFF),
            Some(GameModeStatus::Off)
        );
        // `log show`'s default style names the process too.
        assert_eq!(
            GameModeStatus::from_log_line(
                "2026-11-02 20:47:57.346432+0100 0x4b6ddb   Default     0x0   762    0    gamepolicyd: [com.apple.gamepolicyd:Common] Game mode status is now on."
            ),
            Some(GameModeStatus::On)
        );
        for (s, key) in [
            (GameModeStatus::On, "on"),
            (GameModeStatus::Paused, "paused"),
            (GameModeStatus::Off, "off"),
        ] {
            assert_eq!(s.key(), key);
        }
    }

    #[test]
    fn only_gamepolicyd_status_lines_are_statuses() {
        // gamepolicyd's other lines, including "enabled" (logged 4 ms before "on").
        assert_eq!(GameModeStatus::from_log_line(ENABLED), None);
        assert_eq!(GameModeStatus::from_log_line(FOUND), None);
        // The message without a process, or from another process.
        assert_eq!(
            GameModeStatus::from_log_line("Game mode status is now on."),
            None
        );
        assert_eq!(
            GameModeStatus::from_log_line(
                "2026-11-02 20:47:57.346 Df wine[47681] Game mode status is now on."
            ),
            None
        );
        // A word that only starts like a status.
        assert_eq!(
            GameModeStatus::from_log_line(&ON.replace("now on.", "now online.")),
            None
        );
    }

    #[test]
    fn a_paused_then_off_log_never_says_on() {
        // Row 6 of run 1: found, paused, off. The old "on or paused" reading called this on.
        let log = [FOUND, PAUSED, OFF].join("\n");
        assert_eq!(
            GameModeStatus::from_log(&log),
            vec![GameModeStatus::Paused, GameModeStatus::Off]
        );
        let log = [FOUND, ENABLED, ON, PAUSED, OFF].join("\n");
        assert_eq!(
            GameModeStatus::from_log(&log),
            vec![
                GameModeStatus::On,
                GameModeStatus::Paused,
                GameModeStatus::Off
            ]
        );
    }

    #[test]
    fn the_notify_key_maps_one_to_one() {
        assert_eq!(GameModeStatus::from_key_state(0), Some(GameModeStatus::Off));
        assert_eq!(GameModeStatus::from_key_state(1), Some(GameModeStatus::On));
        assert_eq!(
            GameModeStatus::from_key_state(2),
            Some(GameModeStatus::Paused)
        );
        assert_eq!(GameModeStatus::from_key_state(3), None);
        // Whatever the key says right now, it reads.
        let _ = SystemOs.game_mode_status();
    }

    #[test]
    fn system_os_sees_spawns_signals_and_reaps() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("logs/child.log");
        let os = SystemOs;
        let mut env = EnvSet::new();
        env.set("X", "1", EnvSource::Plan).unwrap();
        let exec = GuardedExec::new(
            UnixPath::new("/bin/sh").unwrap(),
            vec![
                "-c".into(),
                "echo hi; echo \"x=$X y=$HOME\"; exec sleep 30".into(),
            ],
            env,
            Some(UnixPath::new(d.path()).unwrap()),
        )
        .unwrap();
        let before = now_micros();
        let mut child = os
            .spawn(&SpawnRequest {
                exec: &exec,
                log: &log,
                qos: Qos::UserInteractive,
            })
            .unwrap();
        let pid = child.pid();
        let start = Instant::now();
        while !std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("x=1 y=\n")
        {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "only the given env: {:?}",
                std::fs::read_to_string(&log)
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(os.alive(pid));
        // The log line comes from the shell before its `exec sleep 30`: under load the argv can
        // still read `bash`/`sh` for a moment (seen once in a parallel run, WP-1.10), so wait for
        // the exec.
        let start = Instant::now();
        let info = loop {
            let info = os.process(pid).unwrap().unwrap();
            if info.args == "sleep 30" || start.elapsed() >= Duration::from_secs(5) {
                break info;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(info.pgid, pid, "own process group");
        assert_eq!(info.args, "sleep 30", "{info:?}");
        assert!(info.start_time >= before.saturating_sub(1_000) && info.start_time <= now_micros());
        assert!(os.processes().unwrap().iter().any(|p| p.pid == pid));
        let canon = std::fs::canonicalize(d.path()).unwrap();
        let cwd = os.cwds().unwrap();
        assert!(cwd.iter().any(|(p, c)| *p == pid && *c == canon), "{cwd:?}");
        let maps = os.mappings_of(&[pid]).unwrap();
        assert!(
            maps.iter().all(|(p, _)| *p == pid) && !maps.is_empty(),
            "{maps:?}"
        );
        assert!(os.signal_group(pid, Sig::Term));
        let start = Instant::now();
        let exit = loop {
            if let Some(e) = child.try_wait().unwrap() {
                break e;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(exit.signal, Some(15));
        assert_eq!(exit.status(), 143);
        assert!(!os.alive(pid));
        assert!(os.process(pid).unwrap().is_none());
        assert!(!os.signal(pid, Sig::Kill), "no such process");
    }

    #[test]
    fn a_bad_log_path_is_an_error_of_ours() {
        let exec = GuardedExec::new(
            UnixPath::new("/usr/bin/true").unwrap(),
            Vec::new(),
            EnvSet::new(),
            None,
        )
        .unwrap();
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("file"), b"").unwrap();
        let r = SystemOs.spawn(&SpawnRequest {
            exec: &exec,
            log: &d.path().join("file/x.log"),
            qos: Qos::Utility,
        });
        assert!(r.is_err(), "a log under a file cannot be opened");
    }

    #[test]
    fn whole_machine_reads_are_quick() {
        // The sweep and the R27 check read every process's cwd and mappings; the monitor and the
        // first-window watch poll. Keep them well under the 100 ms monitor tick per call.
        let os = SystemOs;
        let t = Instant::now();
        let procs = os.processes().unwrap();
        let cwds = os.cwds().unwrap();
        let maps = os.mappings().unwrap();
        let took = t.elapsed();
        assert!(!procs.is_empty() && !cwds.is_empty() && !maps.is_empty());
        let me = i32::try_from(std::process::id()).unwrap();
        assert!(maps.iter().any(|(p, _)| *p == me));
        eprintln!(
            "processes={} cwds={} mappings={} took={took:?}",
            procs.len(),
            cwds.len(),
            maps.len()
        );
        assert!(took < Duration::from_secs(10), "{took:?}");
    }
}
