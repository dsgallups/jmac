//! `cargo xtask recipes import-protonfixes` and `cargo xtask protondb` (WP-4.3) on a scratch dev
//! dir: each refuses, without the network, inputs that are not the pinned ones, and bad usage.
//!
//! Owner: WP-4.3 (MILESTONES "M4 Wave 0", the G3 table). The runs over the real inputs in
//! `$DEV/downloads` are WP-4.3's accept lines, not tests: `cargo xtask protondb --check` and
//! `cargo xtask recipes import-protonfixes --dry-run "$DEV/downloads/umu-protonfixes"`.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// `xtask <args>` with an isolated dev dir, no inherited dev lock, and a hard deadline.
fn xtask(dev: &Path, args: &[&str], deadline_secs: u64) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_xtask"));
    cmd.args(args).env("WINTOMAC_DEV", dev);
    for v in [
        "WINTOMAC_DEV_WINE_LOCK",
        "WINTOMAC_DEV_GUI_LOCK",
        "WINTOMAC_DEV_WINE_LOCK_HELD",
        "WINTOMAC_DEV_GUI_LOCK_HELD",
    ] {
        cmd.env_remove(v);
    }
    let start = Instant::now();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn xtask");
    while child.try_wait().expect("try_wait").is_none() {
        if start.elapsed() > Duration::from_secs(deadline_secs) {
            let _ = child.kill();
            panic!("xtask {args:?} exceeded {deadline_secs}s");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().expect("output")
}

/// Without the pinned dump in the dev dir, `protondb` names it and `--fetch`, writes nothing and
/// fetches nothing (no `--fetch` given).
#[test]
fn protondb_names_a_missing_input_and_writes_nothing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = xtask(tmp.path(), &["protondb", "--check"], 60);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(
        err.contains("reports_nov1_2026.tar.gz") && err.contains("--fetch"),
        "{err}"
    );
    assert_eq!(std::fs::read_dir(tmp.path()).expect("read_dir").count(), 0);
    let out = xtask(tmp.path(), &["protondb", "--bogus"], 60);
    assert_eq!(out.status.code(), Some(2));
}

/// A directory that `--fetch` did not unpack from the pinned archive is refused before anything
/// is parsed.
#[test]
fn import_protonfixes_refuses_an_unpinned_checkout() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path().join("checkout");
    std::fs::create_dir_all(dir.join("gamefixes-steam")).expect("mkdir");
    let dir_s = dir.to_str().expect("utf-8");
    let out = xtask(
        tmp.path(),
        &["recipes", "import-protonfixes", "--dry-run", dir_s],
        60,
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains(".wtm-source"), "{err}");
    let out = xtask(tmp.path(), &["recipes", "import-protonfixes"], 60);
    assert_eq!(out.status.code(), Some(2));
}
