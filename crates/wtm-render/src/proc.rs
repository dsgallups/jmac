//! Bounded runs of the system tools this crate drives (`hdiutil`, `codesign`, `ditto`): stdin
//! closed, output captured, a hard deadline after which the tool is killed (CLAUDE.md hard rule 6:
//! every child process is bounded). These are tools, not games, so they do not go through
//! `wtm-sys::spawn`.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A finished tool run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Why a tool did not finish.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("{tool}: {source}")]
    Spawn {
        tool: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{tool} did not finish within {secs} s and was killed")]
    Timeout { tool: String, secs: u64 },
}

/// Runs `program args…` with a deadline.
pub fn run(
    program: &Path,
    args: &[&std::ffi::OsStr],
    deadline: Duration,
) -> Result<ToolOutput, ToolError> {
    let tool = program.display().to_string();
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| ToolError::Spawn {
            tool: tool.clone(),
            source,
        })?;
    // Drain both pipes on threads so a chatty tool never blocks on a full pipe.
    let drain = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut s);
            }
            String::from_utf8_lossy(&s).into_owned()
        })
    };
    let out = drain(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let err = drain(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ToolError::Timeout {
                    tool,
                    secs: deadline.as_secs(),
                });
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(source) => return Err(ToolError::Spawn { tool, source }),
        }
    };
    Ok(ToolOutput {
        success: status.success(),
        code: status.code(),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn captures_output_and_status() {
        let o = run(
            Path::new("/bin/sh"),
            &[
                OsStr::new("-c"),
                OsStr::new("echo out; echo err >&2; exit 3"),
            ],
            Duration::from_secs(10),
        )
        .unwrap();
        assert!(!o.success);
        assert_eq!(o.code, Some(3));
        assert_eq!(o.stdout, "out\n");
        assert_eq!(o.stderr, "err\n");
    }

    #[test]
    fn kills_at_the_deadline() {
        let t = Instant::now();
        let e = run(
            Path::new("/bin/sleep"),
            &[OsStr::new("30")],
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(matches!(e, ToolError::Timeout { .. }), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(run(Path::new("/nonexistent/tool"), &[], Duration::from_secs(1)).is_err());
    }
}
