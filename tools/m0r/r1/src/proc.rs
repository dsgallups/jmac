//! Child-process helpers. Every child gets a deadline (CLAUDE.md hard rule 6, ARCHITECTURE §19).

use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(10);

/// Waits for `child` until `deadline` has elapsed. Returns the status, or `None` on timeout (the
/// child is still running; the caller decides how to kill it).
pub fn wait_until(child: &mut Child, deadline: Instant) -> Option<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Some(st),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(POLL);
    }
}

/// SIGKILLs a whole process group (`kill -KILL -- -<pgid>`). The leader was spawned with
/// `process_group(0)`, so its pgid equals its pid.
pub fn kill_group(pgid: u32) {
    let _ = Command::new("/bin/kill")
        .args(["-KILL", "--", &format!("-{pgid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Runs `program args`, returns its stdout. Killed and reported as an error after `limit`.
pub fn capture(program: &str, args: &[String], limit: Duration) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn {program}: {e}"))?;
    let mut out = child.stdout.take().ok_or("no stdout pipe")?;
    let reader = thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    match wait_until(&mut child, Instant::now() + limit) {
        Some(_) => Ok(reader.join().unwrap_or_default()),
        None => {
            let _ = child.kill();
            let _ = child.wait();
            Err(format!("{program} exceeded {}s", limit.as_secs()))
        }
    }
}

/// A child's exit as `(code, signal)`.
pub fn exit_parts(st: &ExitStatus) -> (Option<i32>, Option<i32>) {
    use std::os::unix::process::ExitStatusExt;
    (st.code(), st.signal())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    #[test]
    fn capture_returns_stdout() {
        let out = capture("/bin/echo", &["hi".into()], Duration::from_secs(5)).unwrap();
        assert_eq!(out, "hi\n");
    }

    #[test]
    fn capture_enforces_deadline() {
        let t = Instant::now();
        let err = capture("/bin/sleep", &["5".into()], Duration::from_millis(200)).unwrap_err();
        assert!(err.contains("exceeded"));
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn kill_group_ends_leader_and_children() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "/bin/sleep 30 & /bin/sleep 30; wait"])
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id();
        thread::sleep(Duration::from_millis(200));
        kill_group(pid);
        let st = wait_until(&mut child, Instant::now() + Duration::from_secs(5)).expect("exited");
        assert_eq!(exit_parts(&st).1, Some(9));
        // The background sleep shared the group, so nothing with that pgid is left.
        thread::sleep(Duration::from_millis(100));
        let left = capture(
            "/usr/bin/pgrep",
            &["-g".into(), pid.to_string()],
            Duration::from_secs(5),
        )
        .unwrap_or_default();
        assert!(left.trim().is_empty(), "left in group: {left}");
    }
}
