//! End-to-end tests of `cargo xtask with-lock` and `cargo xtask locks`, run against the built
//! binary with `WINTOMAC_DEV` pointing at a temp dir, so the real `$DEV/gui.lock` and
//! `$DEV/wine.lock` are never touched. Test names start with `lock_` (MILESTONES WP-0.1 accept).
#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const LOCK_VARS: [&str; 4] = [
    "WINTOMAC_DEV_WINE_LOCK",
    "WINTOMAC_DEV_GUI_LOCK",
    "WINTOMAC_DEV_WINE_LOCK_HELD",
    "WINTOMAC_DEV_GUI_LOCK_HELD",
];

/// `xtask <args>` with an isolated dev dir and a hard deadline.
fn xtask(dev: &Path, args: &[&str], deadline_secs: u64) -> (Output, Duration) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_xtask"));
    cmd.args(args).env("WINTOMAC_DEV", dev);
    for v in LOCK_VARS {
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
    let out = child.wait_with_output().expect("output");
    (out, start.elapsed())
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The value of `key=` in `key=value` output, asserting it appears exactly once.
fn value(out: &str, key: &str) -> String {
    let prefix = format!("{key}=");
    let hits: Vec<&str> = out
        .lines()
        .filter_map(|l| l.strip_prefix(&prefix))
        .collect();
    assert_eq!(hits.len(), 1, "{key} in:\n{out}");
    hits[0].to_string()
}

fn has_key(out: &str, key: &str) -> bool {
    out.lines().any(|l| l.starts_with(&format!("{key}=")))
}

fn boot_time() -> u64 {
    let out = Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.boottime"])
        .output()
        .expect("sysctl");
    let s = String::from_utf8_lossy(&out.stdout);
    let rest = &s[s.find("sec = ").expect("sec") + 6..];
    rest.chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .expect("boot")
}

fn dead_pid() -> u32 {
    let mut c = Command::new("/usr/bin/true").spawn().expect("true");
    let pid = c.id();
    c.wait().expect("wait");
    pid
}

#[test]
fn lock_with_lock_holds_the_lock_for_the_command_and_releases_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dev = tmp.path();
    let script = r#"test -d "$WINTOMAC_DEV/wine.lock" || exit 9
read -r opid oboot wt < "$WINTOMAC_DEV/wine.lock.owner"
test "$opid" = "$PPID" || exit 10
test "$WINTOMAC_DEV_WINE_LOCK_HELD" = "$opid" || exit 11
grep -q '^cmd=/bin/sh -c ' "$WINTOMAC_DEV/wine.lock.owner" || exit 12
echo inside-ok"#;
    let (out, _) = xtask(
        dev,
        &["with-lock", "wine", "--", "/bin/sh", "-c", script],
        30,
    );
    assert!(out.status.success(), "{}\n{}", stdout(&out), stderr(&out));
    assert_eq!(stdout(&out).trim(), "inside-ok");
    assert!(
        !dev.join("wine.lock").exists(),
        "released after the command"
    );
    assert!(!dev.join("wine.lock.owner").exists());
}

#[test]
fn lock_with_lock_propagates_the_exit_code() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (out, _) = xtask(
        tmp.path(),
        &["with-lock", "gui", "--", "/bin/sh", "-c", "exit 7"],
        30,
    );
    assert_eq!(out.status.code(), Some(7));
    assert!(!tmp.path().join("gui.lock").exists());
    // Killed by a signal: 128 + N.
    let (out, _) = xtask(
        tmp.path(),
        &["with-lock", "gui", "--", "/bin/sh", "-c", "kill -TERM $$"],
        30,
    );
    assert_eq!(out.status.code(), Some(128 + 15));
    assert!(!tmp.path().join("gui.lock").exists());
}

#[test]
fn lock_with_lock_missing_command_exits_127_and_releases() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (out, _) = xtask(
        tmp.path(),
        &["with-lock", "wine", "--", "/nonexistent/wine"],
        30,
    );
    assert_eq!(out.status.code(), Some(127), "{}", stderr(&out));
    assert!(!tmp.path().join("wine.lock").exists());
}

#[test]
fn lock_with_lock_timeout_kills_the_command_and_exits_124() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (out, took) = xtask(
        tmp.path(),
        &[
            "with-lock",
            "wine",
            "--timeout",
            "1",
            "--",
            "/bin/sleep",
            "60",
        ],
        30,
    );
    assert_eq!(out.status.code(), Some(124), "{}", stderr(&out));
    assert!(took < Duration::from_secs(15), "took {took:?}");
    assert!(!tmp.path().join("wine.lock").exists());
}

/// Whether `pid` is alive (and not a zombie), per `ps`.
fn alive(pid: u32) -> bool {
    let out = Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    let stat = String::from_utf8_lossy(&out.stdout);
    out.status.success() && !stat.trim().is_empty() && !stat.trim().starts_with('Z')
}

/// The pid a script wrote to `file` (the background child it left behind).
fn read_pid(file: &Path) -> u32 {
    fs::read_to_string(file)
        .expect("pid file")
        .trim()
        .parse()
        .expect("pid")
}

/// The reviewer's repro: on `--timeout`, the whole process group goes before the lock does, so a
/// background child of the command never outlives the lock.
#[test]
fn lock_with_lock_timeout_kills_the_whole_group_before_releasing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let pidf = tmp.path().join("bg.pid");
    let script = format!(
        "/bin/sleep 60 > /dev/null 2>&1 & echo $! > '{}'; /bin/sleep 60",
        pidf.display()
    );
    let (out, took) = xtask(
        tmp.path(),
        &[
            "with-lock",
            "wine",
            "--timeout",
            "2",
            "--",
            "/bin/bash",
            "-c",
            &script,
        ],
        40,
    );
    assert_eq!(out.status.code(), Some(124), "{}", stderr(&out));
    assert!(took < Duration::from_secs(20), "took {took:?}");
    let bg = read_pid(&pidf);
    assert!(!alive(bg), "the background sleep {bg} outlived with-lock");
    assert!(!tmp.path().join("wine.lock").exists());
}

/// A command that exits normally but leaves a child in its group: the child is ended before the
/// lock is released.
#[test]
fn lock_with_lock_ends_what_the_command_left_in_its_group() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let pidf = tmp.path().join("bg.pid");
    let script = format!(
        "/bin/sleep 60 > /dev/null 2>&1 & echo $! > '{}'; exit 0",
        pidf.display()
    );
    let (out, took) = xtask(
        tmp.path(),
        &["with-lock", "gui", "--", "/bin/bash", "-c", &script],
        40,
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(took < Duration::from_secs(15), "took {took:?}");
    assert!(!alive(read_pid(&pidf)));
    assert!(!tmp.path().join("gui.lock").exists());
}

/// `kill -INT` of with-lock (no terminal to deliver Ctrl-C to the group) reaches the command.
#[test]
fn lock_with_lock_forwards_sigint_to_the_group() {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["with-lock", "gui", "--", "/bin/sleep", "60"])
        .env("WINTOMAC_DEV", tmp.path())
        .env_remove("WINTOMAC_DEV_GUI_LOCK")
        .env_remove("WINTOMAC_DEV_GUI_LOCK_HELD")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    let start = Instant::now();
    while !tmp.path().join("gui.lock.owner").exists() {
        assert!(start.elapsed() < Duration::from_secs(20), "no lock taken");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    kill(
        Pid::from_raw(i32::try_from(child.id()).expect("pid")),
        Signal::SIGINT,
    )
    .expect("kill");
    let status = loop {
        if let Some(s) = child.try_wait().expect("try_wait") {
            break s;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "SIGINT was swallowed"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(128 + 2));
    assert!(!tmp.path().join("gui.lock").exists());
}

#[test]
fn lock_nested_with_lock_is_reentrant() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let me = env!("CARGO_BIN_EXE_xtask");
    // Without re-entrancy the inner call would wait 30 min for its own parent.
    let (out, took) = xtask(
        tmp.path(),
        &[
            "with-lock",
            "wine",
            "--",
            me,
            "with-lock",
            "wine",
            "--max-wait",
            "0",
            "--",
            "/usr/bin/true",
        ],
        30,
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(took < Duration::from_secs(5), "took {took:?}");
    assert!(!tmp.path().join("wine.lock").exists());
}

#[test]
fn lock_with_lock_gives_up_after_max_wait_and_names_the_owner() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dev = tmp.path();
    fs::create_dir(dev.join("wine.lock")).expect("mkdir");
    // Held by this (live) test process.
    fs::write(
        dev.join("wine.lock.owner"),
        format!(
            "{} {} /Users/x/holder-wt\ncmd=cargo xtask it\n",
            std::process::id(),
            boot_time()
        ),
    )
    .expect("owner");
    let (out, _) = xtask(
        dev,
        &[
            "with-lock",
            "wine",
            "--max-wait",
            "0",
            "--",
            "/usr/bin/true",
        ],
        30,
    );
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.contains("lock wine held for 0 min by: pid"), "{err}");
    assert!(err.contains("/Users/x/holder-wt"), "{err}");
    assert!(dev.join("wine.lock").is_dir(), "a live lock is left alone");
}

#[test]
fn lock_with_lock_reclaims_a_lock_with_a_dead_owner() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dev = tmp.path();
    fs::create_dir(dev.join("gui.lock")).expect("mkdir");
    fs::write(
        dev.join("gui.lock.owner"),
        format!("{} {} /old\n", dead_pid(), boot_time()),
    )
    .expect("owner");
    let (out, took) = xtask(dev, &["with-lock", "gui", "--", "/usr/bin/true"], 30);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        took < Duration::from_secs(5),
        "reclaimed without waiting a poll: {took:?}"
    );
    assert!(!dev.join("gui.lock").exists());
}

#[test]
fn lock_with_lock_rejects_an_unknown_lock_and_a_missing_command() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (out, _) = xtask(tmp.path(), &["with-lock", "net", "--", "/usr/bin/true"], 30);
    assert_eq!(out.status.code(), Some(2));
    let (out, _) = xtask(tmp.path(), &["with-lock", "wine"], 30);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn lock_locks_reports_free_held_and_stale_and_clears_stale() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dev = tmp.path();
    let (out, _) = xtask(dev, &["locks"], 30);
    assert!(out.status.success());
    let s = stdout(&out);
    assert_eq!(value(&s, "boot_time"), boot_time().to_string());
    assert_eq!(value(&s, "gui.state"), "free");
    assert_eq!(value(&s, "wine.state"), "free");
    assert_eq!(
        value(&s, "gui.path"),
        dev.join("gui.lock").display().to_string()
    );

    // gui: held by a live owner; wine: stale (dead owner).
    fs::create_dir(dev.join("gui.lock")).expect("mkdir");
    fs::write(
        dev.join("gui.lock.owner"),
        format!(
            "{} {} /Users/x/wt with space\ncmd=cargo xtask it --fullscreen\nstarted=1793600000\n",
            std::process::id(),
            boot_time()
        ),
    )
    .expect("owner");
    fs::create_dir(dev.join("wine.lock")).expect("mkdir");
    let dead = dead_pid();
    fs::write(
        dev.join("wine.lock.owner"),
        format!("{dead} {} /old\n", boot_time()),
    )
    .expect("owner");
    let (out, _) = xtask(dev, &["locks"], 30);
    assert!(out.status.success());
    let s = stdout(&out);
    assert_eq!(value(&s, "gui.state"), "held");
    assert_eq!(value(&s, "gui.owner_pid"), std::process::id().to_string());
    assert_eq!(value(&s, "gui.owner_worktree"), "/Users/x/wt with space");
    assert_eq!(value(&s, "gui.owner_cmd"), "cargo xtask it --fullscreen");
    assert_eq!(value(&s, "gui.owner_started"), "1793600000");
    assert!(value(&s, "gui.age_s").parse::<u64>().is_ok());
    assert!(!has_key(&s, "gui.stale_reason"));
    assert_eq!(value(&s, "wine.state"), "stale");
    assert_eq!(value(&s, "wine.stale_reason"), "owner-dead");
    assert_eq!(value(&s, "wine.owner_pid"), dead.to_string());
    assert!(
        !has_key(&s, "wine.cleared"),
        "plain `locks` changes nothing"
    );
    assert!(dev.join("wine.lock").is_dir());

    let (out, _) = xtask(dev, &["locks", "--clear-stale"], 30);
    assert!(out.status.success());
    let s = stdout(&out);
    assert_eq!(value(&s, "wine.cleared"), "yes");
    assert!(!has_key(&s, "gui.cleared"), "a held lock is not touched");
    assert!(!dev.join("wine.lock").exists());
    assert!(!dev.join("wine.lock.owner").exists());
    assert!(dev.join("gui.lock").is_dir());

    // A plain mkdir holder (no owner file).
    fs::create_dir(dev.join("wine.lock")).expect("mkdir");
    let (out, _) = xtask(dev, &["locks"], 30);
    let s = stdout(&out);
    assert_eq!(value(&s, "wine.state"), "held");
    assert_eq!(value(&s, "wine.owner"), "none");
}

#[test]
fn stub_subcommands_exit_3_until_implemented() {
    let tmp = tempfile::tempdir().expect("tempdir");
    // The M4 stubs (`bench compare`: WP-4.4; `recipes import-protonfixes`, `protondb`: WP-4.3)
    // are checked in their owners' own files, `m4_bench_stub.rs` and `m4_compat_stubs.rs` (M4
    // contracts C10), so filling them never edits this one.
    // `keyhelper` is implemented (WP-1.8a); it builds into $DEV, so it is not run here.
    // `release` is implemented (WP-3.8) and builds the release app; humans run it, never a
    // test (its own unit tests package a fake app; `release_rejects_unknown_arguments` below).
    let args = ["catalog"];
    let (out, _) = xtask(tmp.path(), &args, 30);
    assert_eq!(out.status.code(), Some(3), "{args:?}: {}", stderr(&out));
    assert!(stderr(&out).contains("not implemented yet"), "{args:?}");
}

/// `cargo xtask release` refuses an unknown argument before it does anything (exit 1, no build).
#[test]
fn release_rejects_unknown_arguments() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (out, _) = xtask(tmp.path(), &["release", "--dmg"], 30);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("unknown argument"),
        "{}",
        stderr(&out)
    );
}

/// Starts `xtask with-lock wine -- <script>` in the background and waits until the lock is held.
fn spawn_with_lock(dev: &Path, script: &str) -> std::process::Child {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_xtask"));
    cmd.args(["with-lock", "wine", "--", "/bin/sh", "-c", script])
        .env("WINTOMAC_DEV", dev);
    for v in LOCK_VARS {
        cmd.env_remove(v);
    }
    let child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn xtask");
    let start = Instant::now();
    while !dev.join("started").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the command never started"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    child
}

fn signal(pid: u32, sig: &str) {
    let ok = Command::new("/bin/kill")
        .args([format!("-{sig}"), pid.to_string()])
        .status()
        .expect("kill")
        .success();
    assert!(ok, "kill -{sig} {pid}");
}

fn wait_bounded(child: &mut std::process::Child, secs: u64) -> std::process::ExitStatus {
    let start = Instant::now();
    loop {
        if let Some(s) = child.try_wait().expect("try_wait") {
            return s;
        }
        if start.elapsed() > Duration::from_secs(secs) {
            let _ = child.kill();
            panic!("xtask did not exit within {secs}s");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn lock_with_lock_forwards_sigterm_and_still_releases() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dev = tmp.path();
    let mut child = spawn_with_lock(
        dev,
        r#"trap 'exit 42' TERM; touch "$WINTOMAC_DEV/started"; while :; do sleep 0.05; done"#,
    );
    assert!(dev.join("wine.lock").is_dir());
    signal(child.id(), "TERM");
    let status = wait_bounded(&mut child, 20);
    assert_eq!(
        status.code(),
        Some(42),
        "the command saw the forwarded SIGTERM"
    );
    assert!(
        !dev.join("wine.lock").exists(),
        "released after the command exited"
    );
}

#[test]
fn lock_with_lock_survives_sigint_until_the_command_exits() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dev = tmp.path();
    // SIGINT is forwarded to the command's group; this command ignores it and finishes its work,
    // and with-lock keeps the lock until it has.
    let mut child = spawn_with_lock(
        dev,
        r#"trap '' INT; touch "$WINTOMAC_DEV/started"; sleep 1; test -d "$WINTOMAC_DEV/wine.lock" && exit 5"#,
    );
    signal(child.id(), "INT");
    let status = wait_bounded(&mut child, 20);
    assert_eq!(
        status.code(),
        Some(5),
        "with-lock kept the lock until the command exited"
    );
    assert!(!dev.join("wine.lock").exists());
}

/// A stand-in for a Wine process an earlier holder left behind: a copy of `/bin/sleep` named
/// `wineserver` under the dev dir (the wine lock's scope matches images ending in `/wineserver`
/// under the lock's directory), ad-hoc re-signed so macOS runs the copy. Killed on drop.
struct FakeLeftover(std::process::Child);

impl FakeLeftover {
    fn start(dev: &Path) -> FakeLeftover {
        let bin = dev.join("runtime/bin");
        fs::create_dir_all(&bin).expect("mkdir");
        let exe = bin.join("wineserver");
        fs::copy("/bin/sleep", &exe).expect("copy sleep");
        let signed = Command::new("/usr/bin/codesign")
            .args(["-f", "-s", "-"])
            .arg(&exe)
            .output()
            .expect("codesign");
        assert!(signed.status.success(), "{signed:?}");
        let child = Command::new(&exe)
            .arg("120")
            .stdin(Stdio::null())
            .spawn()
            .expect("spawn fake wineserver");
        let fake = FakeLeftover(child);
        // Wait until lsof sees its image, as with-lock's scan will.
        let start = Instant::now();
        loop {
            let out = Command::new("/usr/sbin/lsof")
                .args(["-w", "-n", "-P", "-a", "-d", "txt", "-Fn", "-p"])
                .arg(fake.0.id().to_string())
                .output()
                .expect("lsof");
            if String::from_utf8_lossy(&out.stdout).contains("/wineserver") {
                return fake;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "fake never seen");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for FakeLeftover {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Finding 25, the default: the wine lock refuses to run beside an earlier holder's leftovers
/// (after its 30 s quiet wait), runs nothing, gives the lock back and names the opt-in flag.
#[test]
fn lock_with_lock_wine_refuses_beside_leftovers_and_names_the_flag() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dev = tmp.path();
    let fake = FakeLeftover::start(dev);
    let (out, _) = xtask(
        dev,
        &[
            "with-lock",
            "wine",
            "--",
            "/bin/sh",
            "-c",
            r#"touch "$WINTOMAC_DEV/ran""#,
        ],
        120,
    );
    let err = stderr(&out);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(!dev.join("ran").exists(), "the command must not run");
    assert!(err.contains("although the Wine lock was free"), "{err}");
    assert!(err.contains("pass --allow-leftover-wine"), "{err}");
    assert!(!dev.join("wine.lock").exists(), "released again");
    assert!(alive(fake.0.id()), "a refusal kills nothing");
}

/// Finding 25, the opt-in: `--allow-leftover-wine` takes the lock beside the leftovers at once,
/// says so, runs the command, and neither waits for nor kills what it found (not ours).
#[test]
fn lock_with_lock_allow_leftover_wine_runs_the_command_and_spares_the_leftovers() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dev = tmp.path();
    let fake = FakeLeftover::start(dev);
    let (out, took) = xtask(
        dev,
        &[
            "with-lock",
            "wine",
            "--allow-leftover-wine",
            "--",
            "/bin/sh",
            "-c",
            r#"test -d "$WINTOMAC_DEV/wine.lock" && touch "$WINTOMAC_DEV/ran""#,
        ],
        60,
    );
    let err = stderr(&out);
    assert!(out.status.success(), "{err}");
    assert!(dev.join("ran").exists(), "the command ran under the lock");
    assert!(
        err.contains(
            "--allow-leftover-wine: taking the Wine lock although Wine processes are running"
        ),
        "{err}"
    );
    assert!(err.contains(&format!("[pid {} ", fake.0.id())), "{err}");
    assert!(err.contains("left alone, not ours"), "{err}");
    assert!(alive(fake.0.id()), "the leftover was not killed");
    assert!(took < Duration::from_secs(25), "no quiet wait: {took:?}");
    assert!(
        !dev.join("wine.lock").exists(),
        "released after the command"
    );
}
