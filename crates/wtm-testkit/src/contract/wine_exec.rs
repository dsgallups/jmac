//! `WineExec` contract: bounded tool runs (ARCHITECTURE §4, §19 "a hang is a failure").

use crate::script::Script;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_model::{PrefixHandle, WineExec, WineTool};

/// What the `wine_exec` cases need.
pub trait WineExecHarness {
    fn exec(&self) -> Arc<dyn WineExec>;
    /// A handle on the harness prefix (starting its server if the implementation needs that).
    fn handle(&self) -> impl Future<Output = PrefixHandle>;
    /// A tool that exits with `code`.
    fn exits_with(&self, code: i32) -> WineTool {
        Script::exits_with(code).tool()
    }
    /// A tool that never exits on its own.
    fn hangs(&self) -> WineTool {
        Script::hangs().tool()
    }
    /// A tool that prints `text` on a line of its own.
    fn prints(&self, text: &str) -> WineTool {
        Script::prints(text).tool()
    }
    /// A tool that prints `KEY=<value>` for an environment variable.
    fn prints_env(&self, key: &str) -> WineTool {
        Script::new().env(key).tool()
    }
    /// How far past a deadline a killed tool may return (process teardown).
    fn deadline_slack(&self) -> Duration {
        Duration::from_secs(3)
    }
}

pub const CASES: &[&str] = &[
    "exit_codes_are_reported",
    "a_hang_is_killed_at_the_deadline",
    "output_lands_in_a_log_file",
    "each_run_gets_its_own_log",
    "tools_get_the_prefix_environment",
    "elapsed_is_measured",
];

const DEADLINE: Duration = Duration::from_secs(30);

fn read_log(path: &std::path::Path) -> String {
    match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => panic!("the tool log {} is not readable: {e}", path.display()),
    }
}

/// A tool's exit code is reported as is and `timed_out` stays false.
pub async fn exit_codes_are_reported<H: WineExecHarness>(h: &H) {
    let handle = h.handle().await;
    for code in [0, 7] {
        let out = h
            .exec()
            .run_tool(&handle, h.exits_with(code), DEADLINE)
            .await
            .unwrap_or_else(|e| panic!("run_tool(exit {code}): {e:?}"));
        assert_eq!(out.code, code, "{out:?}");
        assert!(!out.timed_out, "{out:?}");
    }
}

/// A tool that hangs is killed at its deadline: `timed_out`, and the call returns promptly.
pub async fn a_hang_is_killed_at_the_deadline<H: WineExecHarness>(h: &H) {
    let handle = h.handle().await;
    let deadline = Duration::from_millis(400);
    let wall = Instant::now();
    let out = h
        .exec()
        .run_tool(&handle, h.hangs(), deadline)
        .await
        .unwrap_or_else(|e| panic!("run_tool(hang): {e:?}"));
    assert!(out.timed_out, "{out:?}");
    assert!(
        out.elapsed.as_duration() >= deadline,
        "elapsed {:?} < deadline",
        out.elapsed
    );
    assert!(
        wall.elapsed() < deadline + h.deadline_slack(),
        "returned after {:?}",
        wall.elapsed()
    );
}

/// Output goes to a regular file (never a pipe) that holds what the tool printed.
pub async fn output_lands_in_a_log_file<H: WineExecHarness>(h: &H) {
    let handle = h.handle().await;
    let marker = "contract-marker-4f2a";
    let out = h
        .exec()
        .run_tool(&handle, h.prints(marker), DEADLINE)
        .await
        .unwrap_or_else(|e| panic!("run_tool(print): {e:?}"));
    assert_eq!(out.code, 0, "{out:?}");
    let meta =
        std::fs::metadata(out.log.as_path()).unwrap_or_else(|e| panic!("log {}: {e}", out.log));
    assert!(meta.is_file(), "{} is not a regular file", out.log);
    assert!(read_log(out.log.as_path()).contains(marker));
}

/// Two runs never share a log file.
pub async fn each_run_gets_its_own_log<H: WineExecHarness>(h: &H) {
    let handle = h.handle().await;
    let a = h
        .exec()
        .run_tool(&handle, h.prints("run-a"), DEADLINE)
        .await;
    let b = h
        .exec()
        .run_tool(&handle, h.prints("run-b"), DEADLINE)
        .await;
    let (a, b) = match (a, b) {
        (Ok(a), Ok(b)) => (a, b),
        other => panic!("{other:?}"),
    };
    assert_ne!(a.log, b.log);
    assert!(!read_log(a.log.as_path()).contains("run-b"));
}

/// A tool sees exactly the prefix's `WINEPREFIX` and `WINEMSYNC` (the msync invariant).
pub async fn tools_get_the_prefix_environment<H: WineExecHarness>(h: &H) {
    let handle = h.handle().await;
    for key in ["WINEPREFIX", "WINEMSYNC", "WINESERVER"] {
        let out = h
            .exec()
            .run_tool(&handle, h.prints_env(key), DEADLINE)
            .await
            .unwrap_or_else(|e| panic!("run_tool(env {key}): {e:?}"));
        let want = match handle.env().get(key) {
            Some(v) => format!("{key}={v}"),
            None => format!("{key}=<unset>"),
        };
        let log = read_log(out.log.as_path());
        assert!(
            log.lines().any(|l| l.trim() == want),
            "want {want:?} in {log:?}"
        );
    }
    assert_eq!(handle.env().get("WINEPREFIX"), Some(handle.pfx().as_str()));
}

/// `elapsed` is measured and never exceeds the wall time of the call.
pub async fn elapsed_is_measured<H: WineExecHarness>(h: &H) {
    let handle = h.handle().await;
    let wall = Instant::now();
    let out = h
        .exec()
        .run_tool(&handle, h.exits_with(0), DEADLINE)
        .await
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert!(
        out.elapsed.as_duration() <= wall.elapsed() + Duration::from_millis(5),
        "{out:?}"
    );
}
