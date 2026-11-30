//! kqueue: `EVFILT_PROC`/`NOTE_EXIT` and `EVFILT_VNODE` watchers.
//!
//! Owner: WP-1.4 (Platform). Pre-declared empty by WP-0.1.
//!
//! The supervisor watches a game's leader with `NOTE_EXIT` (§7.4 step 7). kqueue works on
//! processes that are not our children, which is what makes re-adoption after a wintomac crash
//! possible (§7.6). The `wine.log` tail uses `EVFILT_VNODE` (`NOTE_WRITE | NOTE_EXTEND`).
//!
//! [`Kqueue`] is a plain file descriptor: callers that live in tokio wrap it in `AsyncFd` and call
//! [`Kqueue::wait`] with a zero timeout when it is readable; blocking callers pass a timeout.

use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::time::{Duration, Instant};

/// How often a `NOTE_EXIT` watcher re-checks the process itself (see [`Kqueue::watch_exit`]).
pub const RECHECK: Duration = Duration::from_millis(100);

/// `EVFILT_VNODE` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VnodeEvents(u32);

impl VnodeEvents {
    pub const WRITE: VnodeEvents = VnodeEvents(libc::NOTE_WRITE);
    pub const EXTEND: VnodeEvents = VnodeEvents(libc::NOTE_EXTEND);
    pub const DELETE: VnodeEvents = VnodeEvents(libc::NOTE_DELETE);
    pub const RENAME: VnodeEvents = VnodeEvents(libc::NOTE_RENAME);
    pub const ATTRIB: VnodeEvents = VnodeEvents(libc::NOTE_ATTRIB);
    pub const REVOKE: VnodeEvents = VnodeEvents(libc::NOTE_REVOKE);
    /// What a log tail needs: new data, and the file going away or being replaced.
    pub const LOG_TAIL: VnodeEvents =
        VnodeEvents(libc::NOTE_WRITE | libc::NOTE_EXTEND | libc::NOTE_DELETE | libc::NOTE_RENAME);

    pub fn bits(self) -> u32 {
        self.0
    }

    pub fn contains(self, other: VnodeEvents) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn intersects(self, other: VnodeEvents) -> bool {
        self.0 & other.0 != 0
    }
}

impl std::ops::BitOr for VnodeEvents {
    type Output = VnodeEvents;
    fn bitor(self, rhs: VnodeEvents) -> VnodeEvents {
        VnodeEvents(self.0 | rhs.0)
    }
}

/// One delivered event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The process exited. `status` is its wait status (as `waitpid` reports it) when the kernel
    /// delivered it: for our children and for processes we may signal (same user).
    ProcExit { pid: i32, status: Option<i32> },
    /// Something happened to the watched file descriptor.
    Vnode { fd: RawFd, events: VnodeEvents },
}

/// A kqueue file descriptor (close-on-exec).
#[derive(Debug)]
pub struct Kqueue {
    fd: OwnedFd,
}

fn last_err() -> io::Error {
    io::Error::last_os_error()
}

fn kevent_struct(ident: usize, filter: i16, flags: u16, fflags: u32) -> libc::kevent {
    libc::kevent {
        ident,
        filter,
        flags,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    }
}

fn timespec(d: Duration) -> libc::timespec {
    libc::timespec {
        tv_sec: libc::time_t::try_from(d.as_secs()).unwrap_or(libc::time_t::MAX),
        tv_nsec: libc::c_long::from(d.subsec_nanos()),
    }
}

impl Kqueue {
    pub fn new() -> io::Result<Kqueue> {
        // SAFETY: `kqueue()` takes no arguments and returns a new descriptor or -1.
        let raw = unsafe { libc::kqueue() };
        if raw < 0 {
            return Err(last_err());
        }
        // SAFETY: `raw` is a fresh descriptor this function owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        // SAFETY: plain fcntl on a valid descriptor.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(last_err());
        }
        Ok(Kqueue { fd })
    }

    fn change(&self, ev: libc::kevent) -> io::Result<()> {
        // SAFETY: one valid change record, no output buffer; the kqueue descriptor is ours.
        let rc = unsafe {
            libc::kevent(
                self.fd.as_raw_fd(),
                &ev,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if rc < 0 { Err(last_err()) } else { Ok(()) }
    }

    /// Watches `pid` for `NOTE_EXIT` (one shot). `Ok(false)` when the process is already gone
    /// (`ESRCH`); then no event will come.
    ///
    /// A process that is already *exiting* when the watch is added (not yet a zombie) is
    /// accepted but never delivers `NOTE_EXIT` [M WP-1.4: a `codesign` child waited for its full
    /// 120 s deadline about once in 30 runs]. So a watcher re-checks the process at least every
    /// [`RECHECK`] (`waitpid(WNOHANG)` for a child, [`crate::procinfo::is_same_process`] for
    /// any other), as [`wait_exit`] and `spawn::Child::wait_timeout` do.
    pub fn watch_exit(&self, pid: i32) -> io::Result<bool> {
        let ident = usize::try_from(pid)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "negative pid"))?;
        let with_status = kevent_struct(
            ident,
            libc::EVFILT_PROC,
            libc::EV_ADD | libc::EV_ONESHOT,
            libc::NOTE_EXIT | libc::NOTE_EXITSTATUS,
        );
        match self.change(with_status) {
            Ok(()) => Ok(true),
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Ok(false),
            // Not ours to signal: the kernel refuses the status, not the exit note.
            Err(e) if e.raw_os_error() == Some(libc::EACCES) => {
                let plain = kevent_struct(
                    ident,
                    libc::EVFILT_PROC,
                    libc::EV_ADD | libc::EV_ONESHOT,
                    libc::NOTE_EXIT,
                );
                match self.change(plain) {
                    Ok(()) => Ok(true),
                    Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Ok(false),
                    Err(e) => Err(e),
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Stops watching `pid` (no error if it was not watched or already delivered).
    pub fn unwatch_exit(&self, pid: i32) -> io::Result<()> {
        let ident = usize::try_from(pid)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "negative pid"))?;
        match self.change(kevent_struct(ident, libc::EVFILT_PROC, libc::EV_DELETE, 0)) {
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => Ok(()),
            r => r,
        }
    }

    /// Watches a file descriptor for `events` (edge-triggered, `EV_CLEAR`). Keep `fd` open while
    /// it is watched; closing it removes the watch.
    pub fn watch_vnode(&self, fd: BorrowedFd<'_>, events: VnodeEvents) -> io::Result<()> {
        let ident = usize::try_from(fd.as_raw_fd())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad fd"))?;
        self.change(kevent_struct(
            ident,
            libc::EVFILT_VNODE,
            libc::EV_ADD | libc::EV_CLEAR,
            events.bits(),
        ))
    }

    pub fn unwatch_vnode(&self, fd: BorrowedFd<'_>) -> io::Result<()> {
        let ident = usize::try_from(fd.as_raw_fd())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad fd"))?;
        match self.change(kevent_struct(ident, libc::EVFILT_VNODE, libc::EV_DELETE, 0)) {
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(()),
            r => r,
        }
    }

    /// Waits up to `timeout` (`None` = forever, `Some(ZERO)` = poll) and returns what arrived
    /// (empty on timeout). An interrupted wait resumes with the time that is left.
    pub fn wait(&self, timeout: Option<Duration>) -> io::Result<Vec<Event>> {
        const N: usize = 32;
        let deadline = timeout.map(|t| Instant::now() + t);
        let mut buf: [libc::kevent; N] = [kevent_struct(0, 0, 0, 0); N];
        loop {
            let left = deadline.map(|d| timespec(d.saturating_duration_since(Instant::now())));
            let tsp = left
                .as_ref()
                .map_or(std::ptr::null(), |t| t as *const libc::timespec);
            // SAFETY: `buf` has room for N records; `tsp` is null or points at a live timespec.
            let n = unsafe {
                libc::kevent(
                    self.fd.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    buf.as_mut_ptr(),
                    N as libc::c_int,
                    tsp,
                )
            };
            if n < 0 {
                let e = last_err();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            let n = usize::try_from(n).unwrap_or(0);
            let mut out = Vec::with_capacity(n);
            for ev in &buf[..n] {
                if ev.flags & libc::EV_ERROR != 0 {
                    continue;
                }
                match ev.filter {
                    libc::EVFILT_PROC => out.push(Event::ProcExit {
                        pid: i32::try_from(ev.ident).unwrap_or(-1),
                        status: (ev.fflags & libc::NOTE_EXITSTATUS != 0)
                            .then(|| i32::try_from(ev.data).unwrap_or(0)),
                    }),
                    libc::EVFILT_VNODE => out.push(Event::Vnode {
                        fd: RawFd::try_from(ev.ident).unwrap_or(-1),
                        events: VnodeEvents(ev.fflags),
                    }),
                    _ => {}
                }
            }
            return Ok(out);
        }
    }
}

impl AsFd for Kqueue {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

impl AsRawFd for Kqueue {
    fn as_raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}

/// Opens `path` for event notification only (`O_EVTONLY`): watching a log does not keep its
/// volume from unmounting.
pub fn open_evtonly(path: &Path) -> io::Result<OwnedFd> {
    let c = crate::procinfo::cpath(path)?;
    // SAFETY: `c` is a valid NUL-terminated path; flags are plain open(2) flags.
    let raw = unsafe { libc::open(c.as_ptr(), libc::O_EVTONLY | libc::O_CLOEXEC) };
    if raw < 0 {
        return Err(last_err());
    }
    // SAFETY: `raw` is a fresh descriptor we own.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

/// Waits up to `timeout` for `pid` to exit. `Ok(true)` once it has exited (or was already gone),
/// `Ok(false)` at the timeout. Works for any process we can see, child or not; a child still has
/// to be reaped by its owner.
pub fn wait_exit(pid: i32, timeout: Duration) -> io::Result<bool> {
    let kq = Kqueue::new()?;
    if !kq.watch_exit(pid)? {
        return Ok(true);
    }
    // The process as it was when the watch started: a reused pid is not "still running".
    let Ok(r) = crate::procinfo::proc_ref(pid) else {
        return Ok(true);
    };
    let deadline = Instant::now() + timeout;
    loop {
        if !crate::procinfo::is_same_process(&r) {
            return Ok(true);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        let evs = kq.wait(Some(left.min(RECHECK)))?;
        if evs
            .iter()
            .any(|e| matches!(e, Event::ProcExit { pid: p, .. } if *p == pid))
        {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::Command;

    #[test]
    fn exit_of_a_child_is_seen_with_its_status() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 0.2; exit 7"])
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        let kq = Kqueue::new().unwrap();
        assert!(kq.watch_exit(pid).unwrap());
        let evs = kq.wait(Some(Duration::from_secs(10))).unwrap();
        assert_eq!(evs.len(), 1, "{evs:?}");
        match evs[0] {
            Event::ProcExit { pid: p, status } => {
                assert_eq!(p, pid);
                assert_eq!(status.map(|s| (s >> 8) & 0xff), Some(7));
            }
            other => panic!("{other:?}"),
        }
        child.wait().unwrap();
    }

    #[test]
    fn exit_of_a_non_child_is_seen() {
        // `sh` starts `sleep` in the background and exits; `sleep` is reparented to launchd.
        let out = Command::new("/bin/sh")
            .args(["-c", "/bin/sleep 0.5 & echo $!"])
            .output()
            .unwrap();
        let pid: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
        let t0 = Instant::now();
        assert!(wait_exit(pid, Duration::from_secs(10)).unwrap());
        assert!(t0.elapsed() < Duration::from_secs(9));
        // Already gone: true at once.
        assert!(wait_exit(pid, Duration::from_secs(10)).unwrap());
    }

    #[test]
    fn a_live_process_times_out() {
        let mut child = Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        assert!(!wait_exit(pid, Duration::from_millis(200)).unwrap());
        child.kill().unwrap();
        child.wait().unwrap();
    }

    /// A child that exits at once races the watch; no wait may hang on a missed NOTE_EXIT.
    #[test]
    fn short_lived_children_never_hang_a_wait() {
        for _ in 0..200 {
            let mut child = Command::new("/usr/bin/true").spawn().unwrap();
            let pid = i32::try_from(child.id()).unwrap();
            let t0 = Instant::now();
            assert!(wait_exit(pid, Duration::from_secs(10)).unwrap());
            assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
            child.wait().unwrap();
        }
    }

    #[test]
    fn a_gone_pid_is_reported_as_gone() {
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        child.wait().unwrap();
        let kq = Kqueue::new().unwrap();
        assert!(!kq.watch_exit(pid).unwrap());
    }

    #[test]
    fn appends_to_a_watched_file_are_seen() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("wine.log");
        std::fs::write(&p, b"first\n").unwrap();
        let fd = open_evtonly(&p).unwrap();
        let kq = Kqueue::new().unwrap();
        kq.watch_vnode(fd.as_fd(), VnodeEvents::LOG_TAIL).unwrap();
        assert!(kq.wait(Some(Duration::ZERO)).unwrap().is_empty());
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(b"metal-HUD: 1\n").unwrap();
        f.flush().unwrap();
        let evs = kq.wait(Some(Duration::from_secs(5))).unwrap();
        let Some(Event::Vnode { fd: got, events }) = evs.first().copied() else {
            panic!("{evs:?}")
        };
        assert_eq!(got, fd.as_raw_fd());
        assert!(events.intersects(VnodeEvents::WRITE | VnodeEvents::EXTEND));
        // Edge-triggered: nothing more until the next write.
        assert!(kq.wait(Some(Duration::ZERO)).unwrap().is_empty());
        std::fs::remove_file(&p).unwrap();
        let evs = kq.wait(Some(Duration::from_secs(5))).unwrap();
        assert!(
            evs.iter().any(
                |e| matches!(e, Event::Vnode { events, .. } if events.contains(VnodeEvents::DELETE))
            ),
            "{evs:?}"
        );
        kq.unwatch_vnode(fd.as_fd()).unwrap();
    }
}
