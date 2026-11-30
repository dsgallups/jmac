//! The real `wintomac` binary: help, exit codes, `WINTOMAC_FAKE_CORE=1`, the crash hook, and
//! the data-root rules. Every run gets a scratch `WINTOMAC_HOME` and a hard deadline.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(30);

fn wintomac(home: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wintomac"));
    cmd.args(args)
        .env("WINTOMAC_HOME", home)
        .env_remove("WINTOMAC_FAKE_CORE")
        .env_remove("WINTOMAC_DEBUG_PANIC")
        .env_remove("WINTOMAC_DEV_WINE_LOCK")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn wintomac");
    let start = Instant::now();
    loop {
        if child.try_wait().expect("wait").is_some() {
            return child.wait_with_output().expect("output");
        }
        if start.elapsed() > DEADLINE {
            let _ = child.kill();
            panic!("wintomac {args:?} ran past {DEADLINE:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn binary_help_lists_every_command_and_exits_0() {
    let tmp = tempfile::tempdir().unwrap();
    let o = wintomac(tmp.path(), &["--help"], &[]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    for c in [
        "doctor",
        "artifacts",
        "template",
        "prefix",
        "game",
        "plan",
        "run",
        "sessions",
        "canary",
        "steam",
        "storage",
        "library-folder",
        "update",
        "uninstall",
        "d3dmetal",
        "recipe",
        "export",
        "export-prepare",
        "bench",
        "replay",
        "diag",
    ] {
        assert!(
            out.lines()
                .any(|l| l.trim_start().starts_with(&format!("{c} "))),
            "{c} missing from --help:\n{out}"
        );
    }
}

/// WP-4.5.10: the command is jmac in help, usage and `--version`, also when the dev binary
/// (`target/debug/wintomac`) runs it; usage errors name it the same way.
#[test]
fn binary_help_usage_and_version_say_jmac() {
    let tmp = tempfile::tempdir().unwrap();
    let help = stdout(&wintomac(tmp.path(), &["--help"], &[]));
    assert!(
        help.starts_with("jmac: Windows games on Apple Silicon"),
        "{help}"
    );
    assert!(help.contains("Usage: jmac [OPTIONS] <COMMAND>"), "{help}");
    assert!(!help.contains("wintomac"), "{help}");
    let sub = stdout(&wintomac(tmp.path(), &["doctor", "--help"], &[]));
    assert!(sub.contains("Usage: jmac doctor"), "{sub}");
    let v = wintomac(tmp.path(), &["--version"], &[]);
    assert_eq!(v.status.code(), Some(0));
    assert_eq!(
        stdout(&v).trim(),
        format!("jmac {}", env!("CARGO_PKG_VERSION"))
    );
    let bad = wintomac(tmp.path(), &["no-such-command"], &[]);
    assert_eq!(bad.status.code(), Some(2));
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(
        err.contains("Usage: jmac <COMMAND>") || err.contains("Usage: jmac [OPTIONS]"),
        "{err}"
    );
    assert!(!err.contains("wintomac"), "{err}");
}

/// WP-0.3's accept line was `wintomac canary; test $? -eq 3`. Since WP-1.7 the product binary
/// runs the canaries (its supervisor is wired, WP-1.5); on a data root without the matrix's
/// runtime it refuses at once (`not_found`, exit 1), before any job, store or Wine process.
#[test]
fn binary_canary_on_an_empty_root_names_the_missing_runtime() {
    let tmp = tempfile::tempdir().unwrap();
    let o = wintomac(tmp.path(), &["canary"], &[]);
    assert_eq!(
        o.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        stdout(&o).starts_with("error=not_found\n"),
        "{}",
        stdout(&o)
    );
    // The message gives the step; the CLI prints the runtime's id in the detail (stderr).
    assert!(
        stdout(&o).contains("install the game engine first"),
        "{}",
        stdout(&o)
    );
    assert!(
        String::from_utf8_lossy(&o.stderr)
            .contains("jmac: detail: runtime/sikarugir-11.0_1 is not installed"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(
        std::fs::read_dir(tmp.path()).unwrap().count(),
        0,
        "nothing written"
    );
}

#[test]
fn binary_usage_errors_exit_2() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [&["frobnicate"][..], &["run"][..], &[][..]] {
        let o = wintomac(tmp.path(), args, &[]);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn binary_runs_on_fake_core() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = [("WINTOMAC_FAKE_CORE", "1")];
    let o = wintomac(tmp.path(), &["doctor", "--json"], &fake);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(
        out.contains("\"staging_leftovers\":0") && out.contains("\"leaks\":0"),
        "{out}"
    );
    let o = wintomac(
        tmp.path(),
        &["artifacts", "install", "component/depotdownloader-3.4.0"],
        &fake,
    );
    assert_eq!(o.status.code(), Some(0));
    assert!(stdout(&o).contains("state=installed\n"));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("[job 1]"),
        "job progress goes to stderr"
    );
    let o = wintomac(
        tmp.path(),
        &[
            "run",
            "--exe",
            "testapps/bin/nowindow.exe",
            "--timeout",
            "90",
        ],
        &fake,
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("\noutcome=no_window\n"));
}

/// A literal `~` in `WINTOMAC_HOME` (a quoted "~/…") is refused, never created.
#[test]
fn binary_refuses_a_quoted_tilde_data_root() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wintomac"));
    let o = cmd
        .args(["doctor"])
        .current_dir(tmp.path())
        .env(
            "WINTOMAC_HOME",
            "~/Library/Application Support/wintomac-dev/home",
        )
        .env_remove("WINTOMAC_FAKE_CORE")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stdout(&o).starts_with("error=invalid_input\n"),
        "{}",
        stdout(&o)
    );
    assert!(!tmp.path().join("~").exists());
}

/// The panic hook writes `crash/<ts>.log` under the data root's logs (debug builds only: the
/// trigger is compiled out of release builds).
#[cfg(debug_assertions)]
#[test]
fn binary_panic_writes_a_crash_log() {
    let tmp = tempfile::tempdir().unwrap();
    let o = wintomac(tmp.path(), &["doctor"], &[("WINTOMAC_DEBUG_PANIC", "1")]);
    assert_eq!(o.status.code(), Some(101), "a panic exits 101");
    let dir = tmp.path().join("logs/crash");
    let logs: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(logs.len(), 1, "{logs:?}");
    let name = logs[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.ends_with("Z.log") && name.len() == "20261102T001127.078Z.log".len(),
        "{name}"
    );
    let text = std::fs::read_to_string(&logs[0]).unwrap();
    assert!(text.contains("app: wintomac-cli\n"), "{text}");
    assert!(text.contains("deliberate panic"), "{text}");
    assert!(text.contains("backtrace:"), "{text}");
    assert!(
        !text.contains("WINTOMAC_HOME"),
        "no environment in crash logs"
    );
}

/// The paths whose entry differs between two [`tree_state`]s (added, removed or changed).
fn changed<K: Ord + Clone, V: PartialEq>(
    a: &std::collections::BTreeMap<K, V>,
    b: &std::collections::BTreeMap<K, V>,
) -> Vec<K> {
    let mut out: Vec<K> = a
        .iter()
        .filter(|(k, v)| b.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect();
    out.extend(b.keys().filter(|k| !a.contains_key(*k)).cloned());
    out
}

/// Every entry under `root` (directories included): kind, length, file bytes and mtime.
fn tree_state(
    root: &Path,
) -> std::collections::BTreeMap<std::path::PathBuf, (bool, u64, Vec<u8>, std::time::SystemTime)> {
    let mut out = std::collections::BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let m = std::fs::symlink_metadata(&p).unwrap();
            let bytes = if m.is_file() {
                std::fs::read(&p).unwrap()
            } else {
                Vec::new()
            };
            if m.is_dir() {
                todo.push(p.clone());
            }
            out.insert(p, (m.is_dir(), m.len(), bytes, m.modified().unwrap()));
        }
    }
    out
}

/// Finding 32: `doctor --leaks` on a root that has a store runs neither the start-up recovery
/// (`Core::start`) nor the progress listener's start-up, so it migrates, cleans and marks nothing:
/// the staging leftover is counted, not wiped, and every entry is as it was. No exit-code assert:
/// another worktree's Wine run would be a leak here.
#[test]
fn binary_doctor_leaks_leaves_an_existing_root_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    wintomac(tmp.path(), &["doctor", "--leaks", "--reindex"], &[]);
    assert!(tmp.path().join("state.sqlite").is_file());
    let left = tmp.path().join("staging/01J0-left");
    std::fs::create_dir_all(&left).unwrap();
    let before = tree_state(tmp.path());
    let o = wintomac(tmp.path(), &["doctor", "--leaks"], &[]);
    assert!(
        stdout(&o).contains("staging_leftovers=1\n"),
        "{}",
        stdout(&o)
    );
    assert!(left.is_dir(), "the leftover is still there");
    assert_eq!(
        changed(&before, &tree_state(tmp.path())),
        Vec::<std::path::PathBuf>::new()
    );
    let o = wintomac(tmp.path(), &["--json", "doctor", "--leaks"], &[]);
    assert!(
        stdout(&o).contains("\"staging_leftovers\":1"),
        "{}",
        stdout(&o)
    );
    assert_eq!(
        changed(&before, &tree_state(tmp.path())),
        Vec::<std::path::PathBuf>::new()
    );
}
