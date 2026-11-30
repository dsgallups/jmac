//! The host's macOS version (the dappermint lane needs 26.0, §8.2).

use crate::error::RuntimeError;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use wtm_model::MacVersion;

/// How long `sysctl` may take.
const DEADLINE: Duration = Duration::from_secs(5);

/// `kern.osproductversion` (`26.6.2`), read with `/usr/sbin/sysctl` under a deadline.
pub fn host_macos() -> Result<MacVersion, RuntimeError> {
    let out = bounded_output(
        Command::new("/usr/sbin/sysctl").args(["-n", "kern.osproductversion"]),
        DEADLINE,
    )?;
    out.trim()
        .parse()
        .map_err(|e: wtm_model::MacVersionError| RuntimeError::Io(e.to_string()))
}

/// Runs `cmd` to completion within `deadline` (killed at the deadline) and returns its stdout.
pub(crate) fn bounded_output(
    cmd: &mut Command,
    deadline: Duration,
) -> Result<String, RuntimeError> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| RuntimeError::Io(format!("spawn {cmd:?}: {e}")))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RuntimeError::Io(format!(
                    "{cmd:?} hit its {deadline:?} deadline"
                )));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(RuntimeError::Io(format!("wait {cmd:?}: {e}"))),
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| RuntimeError::Io(format!("read {cmd:?}: {e}")))?;
    if !out.status.success() {
        return Err(RuntimeError::Io(format!("{cmd:?} exited {}", out.status)));
    }
    String::from_utf8(out.stdout).map_err(|e| RuntimeError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_macs_version() {
        let v = host_macos().unwrap();
        assert!(v >= MacVersion::FLOOR, "{v}");
    }

    #[test]
    fn a_hung_child_is_killed_at_its_deadline() {
        let e = bounded_output(
            Command::new("/bin/sleep").arg("30"),
            Duration::from_millis(100),
        )
        .unwrap_err();
        assert!(e.to_string().contains("deadline"), "{e}");
    }
}
