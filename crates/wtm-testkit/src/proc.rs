//! Deadline-bounded child processes (ARCHITECTURE §19: every child gets a Rust deadline; a hang is
//! a failure). Children run in their own process group, so a deadline kill takes their whole tree.

use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::Pid;
use std::io::Read;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often a waiting loop polls a child.
pub const POLL: Duration = Duration::from_millis(5);

/// The result of [`run_captured`].
#[derive(Debug)]
pub struct Captured {
    /// `None` when the deadline fired and the child was killed.
    pub status: Option<ExitStatus>,
    pub stdout: String,
    pub stderr: String,
    pub elapsed: Duration,
}

impl Captured {
    pub fn success(&self) -> bool {
        self.status.is_some_and(|s| s.success())
    }

    pub fn timed_out(&self) -> bool {
        self.status.is_none()
    }

    /// The exit code, or `128 + signal` for a signalled child, or `None` after a timeout.
    pub fn code(&self) -> Option<i32> {
        self.status.map(exit_code)
    }
}

/// `code()`, or `128 + signal` when a signal ended the process.
pub fn exit_code(s: ExitStatus) -> i32 {
    s.code()
        .or_else(|| s.signal().map(|n| 128 + n))
        .unwrap_or(-1)
}

/// How long output is still collected after the child exits. A detached grandchild (a Wine
/// helper, a daemonized wineserver) may keep the pipes open for its whole life; the capture never
/// waits for it.
const DRAIN_GRACE: Duration = Duration::from_millis(500);

/// Runs `cmd` with stdin `/dev/null`, capturing stdout and stderr, in its own process group;
/// kills the group with SIGKILL at `deadline`.
pub fn run_captured(cmd: &mut Command, deadline: Duration) -> std::io::Result<Captured> {
    let start = Instant::now();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let out = Drain::start(child.stdout.take());
    let err = Drain::start(child.stderr.take());
    let status = wait_deadline(&mut child, deadline)?;
    let until = Instant::now() + DRAIN_GRACE;
    Ok(Captured {
        status,
        stdout: out.finish(until),
        stderr: err.finish(until),
        elapsed: start.elapsed(),
    })
}

/// A pipe drained on a thread into a shared buffer.
struct Drain {
    buf: Arc<Mutex<Vec<u8>>>,
    done: Arc<AtomicBool>,
}

impl Drain {
    fn start<R: Read + Send + 'static>(r: Option<R>) -> Drain {
        let d = Drain {
            buf: Arc::new(Mutex::new(Vec::new())),
            done: Arc::new(AtomicBool::new(r.is_none())),
        };
        if let Some(mut r) = r {
            let (buf, done) = (d.buf.clone(), d.done.clone());
            std::thread::spawn(move || {
                let mut chunk = [0u8; 8192];
                loop {
                    match r.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .extend_from_slice(&chunk[..n]),
                    }
                }
                done.store(true, Ordering::Release);
            });
        }
        d
    }

    /// Waits for EOF until `until`, then returns what was read.
    fn finish(self, until: Instant) -> String {
        while !self.done.load(Ordering::Acquire) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        let b = self.buf.lock().unwrap_or_else(|p| p.into_inner());
        String::from_utf8_lossy(&b).into_owned()
    }
}

/// Waits for `child` until `deadline`; on timeout kills its process group (the child was spawned
/// with `process_group(0)`) and the child itself with SIGKILL, reaps it, and returns `None`.
pub fn wait_deadline(child: &mut Child, deadline: Duration) -> std::io::Result<Option<ExitStatus>> {
    let start = Instant::now();
    loop {
        if let Some(s) = child.try_wait()? {
            return Ok(Some(s));
        }
        if start.elapsed() >= deadline {
            kill_tree(child.id(), Signal::SIGKILL);
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(POLL);
    }
}

/// Sends `sig` to the process group led by `pid` and to `pid` itself.
pub fn kill_tree(pid: u32, sig: Signal) {
    if let Ok(p) = i32::try_from(pid)
        && p > 0
    {
        let _ = killpg(Pid::from_raw(p), sig);
        let _ = kill(Pid::from_raw(p), sig);
    }
}

/// Sends `sig` to one pid (ignoring errors).
pub fn signal(pid: i32, sig: Signal) {
    if pid > 0 {
        let _ = kill(Pid::from_raw(pid), sig);
    }
}

/// Microseconds since the epoch now (the unit of `ProcRef::start_time`).
pub fn now_micros() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_and_reports_codes() {
        let r = run_captured(
            Command::new("/bin/sh").args(["-c", "echo out; echo err >&2; exit 3"]),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(r.code(), Some(3));
        assert_eq!(r.stdout.trim(), "out");
        assert_eq!(r.stderr.trim(), "err");
        assert!(!r.success() && !r.timed_out());
    }

    #[test]
    fn deadline_kills_the_whole_group() {
        let start = Instant::now();
        // The shell prints its background grandchild's pid before both sleep.
        let r = run_captured(
            Command::new("/bin/sh").args(["-c", "sleep 30 & echo $!; sleep 30"]),
            Duration::from_millis(500),
        )
        .unwrap();
        assert!(r.timed_out());
        assert_eq!(r.code(), None);
        assert!(start.elapsed() < Duration::from_secs(5));
        let grandchild: u32 = r.stdout.trim().parse().unwrap_or_else(|e| {
            panic!("no grandchild pid in {:?}: {e}", r.stdout);
        });
        // The group kill reached the grandchild too (launchd reaps the orphan; allow a moment).
        let gone = Instant::now();
        while crate::leaks::is_live(grandchild) && gone.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !crate::leaks::is_live(grandchild),
            "background grandchild {grandchild} survived the deadline kill"
        );
    }
}
