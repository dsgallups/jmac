//! The way out a normal quit takes: `terminate:` (Cmd-Q, the Quit menu item, Dock Quit), which ends
//! the process inside the event loop. The `quit` self-test starts a session that only a stop can
//! end and sends the app that message, on FakeCore, in a real `NSApplication` (S05 §3).
#![forbid(unsafe_code)]

use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// The suite's own watchdog is 105 s; a healthy run takes a few seconds. (`quit::QUIT_BOUND` is
/// 120 s since decision 25 (b), almost all of it the Steam client step, which a self-test never
/// runs: it has no idle core.)
const DEADLINE: Duration = Duration::from_secs(120);

fn run_quit_suite(home: &std::path::Path) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_wintomac-app"))
        .env("WINTOMAC_FAKE_CORE", "1")
        .env("WINTOMAC_SELFTEST", "quit")
        .env("WINTOMAC_HOME", home)
        .env_remove("WINTOMAC_SELFTEST_EXE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn wintomac-app");
    let deadline = Instant::now() + DEADLINE;
    loop {
        if child.try_wait().expect("wait").is_some() {
            return child.wait_with_output().expect("output");
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("wintomac-app did not exit within {DEADLINE:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Status 0 is AppKit's `exit(0)` after `applicationWillTerminate:`: a loop that returns, the
/// watchdog's included, is status 1. The line is the verdict.
#[test]
fn terminate_stops_a_live_session_before_the_process_ends() {
    let home = tempfile::tempdir().expect("tempdir");
    let out = run_quit_suite(home.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    let report = stdout
        .lines()
        .find_map(|l| l.strip_prefix("SELFTEST "))
        .unwrap_or_else(|| panic!("no SELFTEST line:\n{stdout}\n{stderr}"));
    let report: serde_json::Value = serde_json::from_str(report).expect("the line is JSON");
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["checks"][0]["detail"], "asked=1 left=0", "{report}");
}
