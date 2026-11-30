//! The app binary's crash handling before any window exists (ARCHITECTURE §16.4 "A Rust panic hook
//! in the app and the CLI writes `crash/<ts>.log`"). Debug builds only: `WINTOMAC_DEBUG_PANIC=1`
//! panics on purpose right after the hook is installed, so no window ever opens.
#![forbid(unsafe_code)]
#![cfg(debug_assertions)]

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Runs the app binary with `env`, killing it after a deadline.
fn run_app(env: &[(&str, &Path)], extra: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wintomac-app"));
    cmd.env_remove("WINTOMAC_FAKE_CORE")
        .env_remove("WINTOMAC_SELFTEST")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn wintomac-app");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if child.try_wait().expect("wait").is_some() {
            return child.wait_with_output().expect("output");
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("wintomac-app did not exit within 30 s");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn app_panic_writes_a_crash_log() {
    let home = std::env::temp_dir().join(format!("wtm-app-crash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let out = run_app(
        &[("WINTOMAC_HOME", &home)],
        &[("WINTOMAC_DEBUG_PANIC", "1")],
    );
    assert!(!out.status.success(), "the deliberate panic exited 0");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("crash report written to"), "{stderr}");
    let crash = home.join("logs").join("crash");
    let logs: Vec<_> = std::fs::read_dir(&crash)
        .unwrap_or_else(|e| panic!("{}: {e}", crash.display()))
        .filter_map(Result::ok)
        .collect();
    assert_eq!(logs.len(), 1, "{logs:?}");
    let text = std::fs::read_to_string(logs[0].path()).expect("read crash log");
    assert!(text.contains("app: wintomac-app"), "{text}");
    assert!(
        text.contains("WINTOMAC_DEBUG_PANIC=1: deliberate panic"),
        "{text}"
    );
    std::fs::remove_dir_all(&home).expect("clean up");
}

#[test]
fn app_refuses_a_quoted_tilde_data_root() {
    let out = run_app(&[("WINTOMAC_HOME", Path::new("~/wintomac-test"))], &[]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("literal '~'"), "{stderr}");
}
