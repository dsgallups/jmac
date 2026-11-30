//! Size caps for every child log a PrefixHost opens (ARCHITECTURE §7.7, CCR-0R.4-2 item 3).
//!
//! **The enforcement (decided here, recorded in `docs/design/interfaces/wtm-supervisor.md`).**
//! Children write straight to an `O_APPEND` file (§7.3) and keep running when wintomac quits, so a
//! capping pipe would change the spawn model (a child would get `SIGPIPE` once wintomac is gone).
//! Instead a **size watchdog** checks every registered log once a second; a log over its cap is
//! cut back to its head (the first half of the cap: start-up lines and the first errors, where the
//! signatures are) with `ftruncate`, and a marker line records how much was dropped. A child's
//! `O_APPEND` writes then continue at the new end, so the file holds the head, the marker and the
//! most recent output, and never grows past the cap by more than one second of output. The orphan
//! flood of a dead wineserver (16.9 GB in ~5 min, [M WP-0R.4]) is also cut short at its source:
//! the session watcher sees `server_register_wait` and the server-death sweep kills the orphans.
//!
//! While wintomac is not running nobody enforces the cap; re-adoption at the next start resumes it.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// `wine.log` of a session (§7.7: 50 MB).
pub const SESSION_LOG_CAP: u64 = 50 * 1024 * 1024;
/// Every other child log (tools, wineservers, spawned processes such as the Steam client).
pub const CHILD_LOG_CAP: u64 = 20 * 1024 * 1024;

/// What one enforcement pass did to a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capped {
    /// Bytes dropped by this pass.
    pub dropped: u64,
    /// The size the file was cut back to (head + marker).
    pub kept: u64,
}

/// Cuts `path` back to `cap / 2` bytes plus a marker when it is larger than `cap`.
pub fn enforce(path: &Path, cap: u64) -> io::Result<Option<Capped>> {
    let len = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if len <= cap {
        return Ok(None);
    }
    let head = cap / 2;
    let f = std::fs::OpenOptions::new().write(true).open(path)?;
    f.set_len(head)?;
    drop(f);
    let dropped = len - head;
    let mut a = std::fs::OpenOptions::new().append(true).open(path)?;
    // One write: `write!` writes piece by piece, and a child flooding the same `O_APPEND` file
    // lands between the pieces (T1 `t1_wine_log_is_capped_and_the_writer_carries_on` lost the
    // marker that way, about one parallel run in five).
    let marker =
        format!("\n--- wintomac: log capped at {cap} bytes; {dropped} bytes dropped ---\n");
    a.write_all(marker.as_bytes())?;
    let kept = std::fs::metadata(path).map(|m| m.len()).unwrap_or(head);
    Ok(Some(Capped { dropped, kept }))
}

/// The logs under watch.
#[derive(Debug, Default)]
pub struct LogCaps {
    logs: Mutex<Vec<(PathBuf, u64)>>,
}

impl LogCaps {
    pub fn new() -> LogCaps {
        LogCaps::default()
    }

    /// Watches `path` with `cap` (idempotent; a later cap replaces an earlier one).
    pub fn watch(&self, path: &Path, cap: u64) {
        let mut v = self.logs.lock().unwrap_or_else(|p| p.into_inner());
        match v.iter_mut().find(|(p, _)| p == path) {
            Some(e) => e.1 = cap,
            None => v.push((path.to_path_buf(), cap)),
        }
    }

    /// Stops watching `path` (after one last pass).
    pub fn unwatch(&self, path: &Path) {
        let cap = {
            let mut v = self.logs.lock().unwrap_or_else(|p| p.into_inner());
            let cap = v.iter().find(|(p, _)| p == path).map(|(_, c)| *c);
            v.retain(|(p, _)| p != path);
            cap
        };
        if let Some(cap) = cap {
            let _ = enforce(path, cap);
        }
    }

    pub fn watched(&self) -> usize {
        self.logs.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    /// One pass over every watched log; returns what was cut.
    pub fn enforce_all(&self) -> Vec<(PathBuf, Capped)> {
        let logs = self.logs.lock().unwrap_or_else(|p| p.into_inner()).clone();
        logs.into_iter()
            .filter_map(|(p, cap)| enforce(&p, cap).ok().flatten().map(|c| (p, c)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_append_writer_keeps_writing_after_the_cut() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("wine.log");
        // The child's O_APPEND descriptor stays open across the cut, as a real child's does.
        let mut child = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&p)
            .unwrap();
        child.write_all(b"HEAD-LINE\n").unwrap();
        child.write_all(&vec![b'x'; 5000]).unwrap();
        let caps = LogCaps::new();
        caps.watch(&p, 1000);
        caps.watch(&p, 1000);
        assert_eq!(caps.watched(), 1);
        let cut = caps.enforce_all();
        assert_eq!(cut.len(), 1);
        let c = cut[0].1;
        assert_eq!(c.dropped, 5010 - 500);
        child.write_all(b"\nTAIL-LINE\n").unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("HEAD-LINE\n"));
        assert!(text.contains("--- wintomac: log capped at 1000 bytes; 4510 bytes dropped ---"));
        assert!(text.ends_with("TAIL-LINE\n"), "{text:?}");
        assert!(text.len() < 1000);
        // Under the cap: untouched.
        assert!(enforce(&p, 10_000).unwrap().is_none());
        assert!(enforce(&d.path().join("missing"), 1).unwrap().is_none());
        caps.unwatch(&p);
        assert_eq!(caps.watched(), 0);
    }
}
