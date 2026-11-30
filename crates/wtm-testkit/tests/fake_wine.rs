//! The `fake-wine`/`fake-wineserver` binaries behave like the parts of Wine the T1 tests need
//! (MILESTONES WP-0.4 task 3): exit N, hang, children carrying `WINEPREFIX`, `metal-HUD:` lines,
//! `err:sync:msync_init`, the WineDbg hang, the server's linger and `-k`, and server death.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use wtm_testkit::fakewine::{OWNER_ENV, StateDir, owner_value};
use wtm_testkit::fixtures;
use wtm_testkit::leaks::LeakSweep;
use wtm_testkit::proc;
use wtm_testkit::script;

const WINE: &str = env!("CARGO_BIN_EXE_fake-wine");
const SERVER: &str = env!("CARGO_BIN_EXE_fake-wineserver");

struct Pfx {
    _dir: tempfile::TempDir,
    pfx: PathBuf,
}

impl Pfx {
    fn new() -> Pfx {
        let dir = tempfile::tempdir().unwrap();
        let pfx = dir.path().join("pfx");
        Pfx { _dir: dir, pfx }
    }

    fn cmd(&self, prog: &str, msync: bool) -> Command {
        let mut c = Command::new(prog);
        c.env_clear()
            .env("WINEPREFIX", &self.pfx)
            .env("WINESERVER", SERVER)
            .env("WINEDLLOVERRIDES", "winemenubuilder.exe=d;winedbg.exe=d")
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null());
        // A fake this test starts ends with it (pid 17182 hung on after its test aborted).
        if let Some(me) = owner_value() {
            c.env(OWNER_ENV, me);
        }
        if msync {
            c.env("WINEMSYNC", "1");
        }
        c
    }

    fn wine(&self, args: &[&str]) -> Output {
        bounded(self.cmd(WINE, true).args(args), Duration::from_secs(20))
    }

    fn state(&self) -> StateDir {
        StateDir::new(&self.pfx)
    }

    fn kill(&self) {
        let _ = bounded(self.cmd(SERVER, true).arg("-k"), Duration::from_secs(10));
    }
}

impl Drop for Pfx {
    /// Never panics: a panic here, while a failed test unwinds, aborts the test before the rest
    /// of its cleanup runs.
    fn drop(&mut self) {
        let _ = proc::run_captured(self.cmd(SERVER, true).arg("-k"), Duration::from_secs(10));
    }
}

fn bounded(cmd: &mut Command, d: Duration) -> Output {
    let r = proc::run_captured(cmd, d).unwrap();
    assert!(!r.timed_out(), "timed out: {cmd:?}\n{}", r.stderr);
    Output {
        status: r.status.unwrap(),
        stdout: r.stdout.into_bytes(),
        stderr: r.stderr.into_bytes(),
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn until(what: &str, d: Duration, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < d, "{what} did not happen within {d:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn fake_wine_exit_codes_scripts_and_testapps() {
    let p = Pfx::new();
    let o = p.wine(&["C:\\x\\app.exe", "--fake", "print:hi;exit:7"]);
    assert_eq!(o.status.code(), Some(7));
    assert!(text(&o).contains("hi"));
    // The prefix was created on first use, and a server started.
    assert!(p.pfx.join("drive_c/windows/system32").is_dir());
    assert!(p.state().live_server().is_some());
    let o = p.wine(&["hello64.exe"]);
    assert!(text(&o).contains("PASS hello"), "{}", text(&o));
    let o = p.wine(&["C:\\t\\d3d11tri.exe", "--frames", "100"]);
    let t = text(&o);
    assert!(
        t.contains("PASS d3d11") && t.contains("metal-HUD: 100,"),
        "{t}"
    );
    let o = p.wine(&[
        "nowindow.exe",
        "--seconds",
        "1",
        "--interval-ms",
        "200",
        "--exit",
        "4",
    ]);
    assert_eq!(o.status.code(), Some(4));
    assert!(text(&o).contains("nowindow: alive 5"), "{}", text(&o));
    // WP-4.2 R11: the hidden window is reported and never shown; a bad size is refused as the
    // program refuses it.
    let o = p.wine(&[
        "nowindow.exe",
        "--hidden-window",
        "800x600",
        "--seconds",
        "1",
        "--quiet",
    ]);
    assert_eq!(o.status.code(), Some(0));
    let t = text(&o);
    assert!(
        t.contains("hidden_window=800x600") && !t.contains("fake-window"),
        "{t}"
    );
    let o = p.wine(&["nowindow.exe", "--hidden-window", "800"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        text(&o).contains("FAIL nowindow bad --hidden-window 800"),
        "{}",
        text(&o)
    );
    let o = p.wine(&["cmd", "/c", "exit", "9"]);
    assert_eq!(o.status.code(), Some(9));
    let o = p.wine(&["C:\\x\\app.exe", "--fake", "env:WINEPREFIX"]);
    assert!(text(&o).contains(&format!("WINEPREFIX={}", p.pfx.display())));
}

#[test]
fn fake_wine_refuses_a_missing_or_relative_prefix() {
    let o = bounded(
        Command::new(WINE).env_clear().arg("hello64.exe"),
        Duration::from_secs(10),
    );
    assert_eq!(o.status.code(), Some(1));
    let o = bounded(
        Command::new(WINE)
            .env_clear()
            .env("WINEPREFIX", "~/x")
            .arg("hello64.exe"),
        Duration::from_secs(10),
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("not an absolute path"));
}

#[test]
fn fake_wine_enforces_the_msync_invariant() {
    let p = Pfx::new();
    assert!(p.wine(&["cmd", "/c", "exit", "0"]).status.success());
    let s = p.state().live_server().unwrap();
    assert!(s.msync);
    let o = bounded(
        p.cmd(WINE, false).args(["cmd", "/c", "exit", "0"]),
        Duration::from_secs(10),
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains(script::MSYNC_CLIENT_OFF), "{}", text(&o));
    let o = p.wine(&["C:\\x\\a.exe", "--fake", "msync-error"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("err:sync:msync_init"));
}

#[test]
fn fake_wineserver_banner_linger_and_kill() {
    let p = Pfx::new();
    std::fs::create_dir_all(&p.pfx).unwrap();
    let log = p.pfx.parent().unwrap().join("server.log");
    let f = std::fs::File::create(&log).unwrap();
    let mut server = p
        .cmd(SERVER, true)
        .args(["-f", "-p1"])
        .stderr(f)
        .spawn()
        .unwrap();
    until("the banner", Duration::from_secs(5), || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains(script::MSYNC_BANNER)
    });
    assert_eq!(p.state().live_server().unwrap().pid, server.id());
    // No clients: it lingers ~1 s and exits on its own.
    let status = proc::wait_deadline(&mut server, Duration::from_secs(5)).unwrap();
    assert!(status.is_some_and(|s| s.success()));
    assert!(p.state().read_server().is_none());
    // `-k` kills the server and every client, including detached children.
    let o = p.wine(&["C:\\x\\a.exe", "--fake", "child:hang;exit:0"]);
    assert!(o.status.success());
    until("the child to register", Duration::from_secs(5), || {
        !p.state().live_clients().is_empty()
    });
    let o = bounded(p.cmd(SERVER, true).arg("-k"), Duration::from_secs(10));
    assert!(o.status.success(), "{}", text(&o));
    until("the clients to go", Duration::from_secs(5), || {
        p.state().live_clients().is_empty()
    });
    assert!(p.state().live_server().is_none());
    // `-k` with no server fails, like the real one.
    let o = bounded(p.cmd(SERVER, true).arg("-k"), Duration::from_secs(10));
    assert!(!o.status.success());
}

/// The pid holding Wine's server lock of `pfx` (the record lock on byte 0 of `<server
/// dir>/lock`), as `wineserver -k` and `wtm_prefix::server::server_pid` ask for it.
fn server_lock_owner(pfx: &Path) -> Option<u32> {
    use nix::fcntl::{FcntlArg, fcntl};
    use nix::libc;
    let lock = wtm_testkit::fakewine::server_dir(pfx)?.join("lock");
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock)
        .ok()?;
    let mut fl = libc::flock {
        l_start: 0,
        l_len: 1,
        l_pid: 0,
        l_type: libc::F_WRLCK,
        l_whence: libc::c_short::try_from(libc::SEEK_SET).ok()?,
    };
    fcntl(&f, FcntlArg::F_GETLK(&mut fl)).ok()?;
    if fl.l_type == libc::F_UNLCK {
        return None;
    }
    u32::try_from(fl.l_pid).ok().filter(|p| *p > 0)
}

/// The opt-in server lock (`SERVER_LOCK_FILE` above the prefix; sitting block 1.2 (k)): the
/// server holds Wine's server lock while it runs, a second server for the prefix exits 2, and
/// the lock is free once the server is gone (`-k`, or its linger). Without the file a server
/// takes no lock.
#[test]
fn fake_wineserver_holds_wines_server_lock_when_asked() {
    use wtm_testkit::fakewine::{SERVER_LOCK_FILE, remove_server_dirs, server_dir};
    let p = Pfx::new();
    std::fs::create_dir_all(&p.pfx).unwrap();
    let dir = server_dir(&p.pfx).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let start = |linger: &str| {
        p.cmd(SERVER, true)
            .args(["-f", linger])
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };

    // Not asked: a server runs, and nobody holds the lock (there is no server dir at all).
    let mut plain = start("-p1");
    until("the server", Duration::from_secs(5), || {
        p.state().live_server().is_some()
    });
    assert_eq!(server_lock_owner(&p.pfx), None);
    assert!(!dir.exists());
    let status = proc::wait_deadline(&mut plain, Duration::from_secs(5)).unwrap();
    assert!(status.is_some_and(|s| s.success()));

    // Asked: the server is the lock's owner for as long as it runs, and a second server for the
    // prefix exits 2.
    let file = p.pfx.parent().unwrap().join(SERVER_LOCK_FILE);
    std::fs::write(&file, "").unwrap();
    let held = |server: &std::process::Child| {
        let pid = server.id();
        until("the server's lock", Duration::from_secs(5), || {
            server_lock_owner(&p.pfx) == Some(pid)
        });
        until("the server's state", Duration::from_secs(5), || {
            p.state().live_server().is_some_and(|s| s.pid == pid)
        });
    };
    let mut server = start("-p30");
    held(&server);
    let mut second = start("-p30");
    let status = proc::wait_deadline(&mut second, Duration::from_secs(5)).unwrap();
    assert_eq!(status.and_then(|s| s.code()), Some(2));
    assert_eq!(server_lock_owner(&p.pfx), Some(server.id()));

    // `-k` ends it, the lock is free, and the next server takes it and gives it back when its
    // linger ends.
    let o = bounded(p.cmd(SERVER, true).arg("-k"), Duration::from_secs(10));
    assert!(o.status.success(), "{}", text(&o));
    let _ = server.wait();
    assert_eq!(server_lock_owner(&p.pfx), None);
    let mut server = start("-p1");
    held(&server);
    let status = proc::wait_deadline(&mut server, Duration::from_secs(5)).unwrap();
    assert!(status.is_some_and(|s| s.success()));
    assert_eq!(server_lock_owner(&p.pfx), None);

    // The lock alone refuses a server: another process holds it (a server the state file does
    // not name), and the fake exits 2 without writing its state.
    let mut holder = Command::new("/usr/bin/perl")
        .arg("-e")
        .arg(
            r#"use Fcntl; open(my $f, "+<", $ARGV[0]) or die; my $l = pack("qqiss", 0, 1, 0, F_WRLCK, SEEK_SET); fcntl($f, F_SETLK, $l) or die "lock: $!"; $| = 1; print "locked\n"; sleep 60;"#,
        )
        .arg(dir.join("lock"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Read as _;
        let mut buf = [0u8; 7];
        holder
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut buf)
            .unwrap();
        assert_eq!(&buf, b"locked\n");
    }
    assert_eq!(server_lock_owner(&p.pfx), Some(holder.id()));
    let mut refused = start("-p30");
    let status = proc::wait_deadline(&mut refused, Duration::from_secs(5)).unwrap();
    assert_eq!(status.and_then(|s| s.code()), Some(2));
    assert!(p.state().read_server().is_none());
    holder.kill().unwrap();
    let _ = holder.wait();

    // Like Wine, the servers left their directory behind; each noted it in the file, for the
    // test to remove.
    assert!(dir.join("lock").is_file());
    let noted = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        noted.lines().collect::<Vec<_>>(),
        [dir.to_str().unwrap(); 2],
        "the two servers that took the lock"
    );
    remove_server_dirs(&file);
    assert!(!dir.exists());
}

/// Starts `n` clients (`exit:0`) at once in `p`'s cold prefix and asserts each exits 0 well within
/// the detached start's 10 s deadline: a client whose server start lost the race to another's
/// waited out that deadline and exited 1.
fn clients_at_once(p: &Pfx, n: usize, round: &str) {
    let barrier = std::sync::Barrier::new(n);
    let results: Vec<(Output, Duration)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..n)
            .map(|_| {
                let mut cmd = p.cmd(WINE, true);
                cmd.args(["C:\\x\\a.exe", "--fake", "exit:0"]);
                let barrier = &barrier;
                s.spawn(move || {
                    barrier.wait();
                    let t = Instant::now();
                    let o = bounded(&mut cmd, Duration::from_secs(20));
                    (o, t.elapsed())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for (i, (o, elapsed)) in results.iter().enumerate() {
        assert_eq!(
            o.status.code(),
            Some(0),
            "{round}, client {i} after {elapsed:?}\n{}",
            text(o)
        );
        assert!(
            *elapsed < Duration::from_secs(9),
            "{round}, client {i} took {elapsed:?}\n{}",
            text(o)
        );
    }
}

#[test]
fn fake_wine_clients_started_at_once_in_a_cold_prefix_all_succeed() {
    // Without the server lock. Each round is checked before the next starts, so a lost race fails
    // the test after one deadline rather than running into nextest's timeout.
    for round in 0..10 {
        let p = Pfx::new();
        clients_at_once(&p, 4, &format!("round {round}"));
    }

    // With the server lock: the losers' children exit 2 at the lock.
    use wtm_testkit::fakewine::{SERVER_LOCK_FILE, remove_server_dirs, server_dir};
    let p = Pfx::new();
    std::fs::create_dir_all(&p.pfx).unwrap();
    let dir = server_dir(&p.pfx).unwrap();
    let _ = std::fs::remove_dir_all(&dir); // a stale dir of a reused inode
    let file = p.pfx.parent().unwrap().join(SERVER_LOCK_FILE);
    std::fs::write(&file, "").unwrap();
    clients_at_once(&p, 4, "the lock round");
    let server = p.state().read_server().map(|s| s.pid);
    p.kill();
    if let Some(pid) = server {
        until("the server's exit", Duration::from_secs(10), || {
            !wtm_testkit::locks::pid_alive(pid)
        });
    }
    remove_server_dirs(&file);
    assert!(!dir.exists());
}

#[test]
fn fake_wine_children_carry_the_prefix_and_are_swept_by_cwd() {
    let p = Pfx::new();
    let o = p.wine(&["C:\\x\\a.exe", "--fake", "child:hang;exit:0"]);
    let t = text(&o);
    let pid: u32 = t
        .lines()
        .find_map(|l| l.strip_prefix("fake-child pid="))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or_else(|| panic!("{t}"));
    // The child outlives its parent, carries WINEPREFIX, and its cwd is inside the prefix.
    let env = bounded(
        Command::new("/bin/ps").args(["-wwE", "-o", "command=", "-p", &pid.to_string()]),
        Duration::from_secs(10),
    );
    assert!(
        text(&env).contains(&format!("WINEPREFIX={}", p.pfx.display())),
        "{}",
        text(&env)
    );
    let sweep = LeakSweep::new().prefix(&p.pfx);
    let r = sweep.scan().unwrap();
    assert!(r.pids().contains(&pid), "{r}");
    p.kill();
    assert!(sweep.settle(Duration::from_secs(5)).unwrap().is_clean());
}

#[test]
fn fake_wine_crash_exits_or_hangs_in_winedbg() {
    let p = Pfx::new();
    // winedbg.exe=d (the base overrides): the crash exits 5 at once.
    let o = p.wine(&["crashtest.exe"]);
    assert_eq!(o.status.code(), Some(script::CRASH_EXIT));
    assert!(text(&o).contains("Unhandled page fault"));
    // Without it, WineDbg "attaches" and the process hangs until killed.
    let r = proc::run_captured(
        p.cmd(WINE, true)
            .env("WINEDLLOVERRIDES", "winemenubuilder.exe=d")
            .arg("crashtest.exe"),
        Duration::from_millis(800),
    )
    .unwrap();
    assert!(r.timed_out(), "{}", r.stderr);
    assert!(r.stderr.contains("starting debugger"));
    let r = proc::run_captured(
        p.cmd(WINE, true)
            .args(["C:\\x\\a.exe", "--fake", "winedbg-hang"]),
        Duration::from_millis(500),
    )
    .unwrap();
    assert!(r.timed_out());
}

#[test]
fn fake_wine_registry_and_script_overrides() {
    let p = Pfx::new();
    let o = p.wine(&[
        "reg",
        "add",
        "HKCU\\Software\\Valve\\Steam\\ActiveProcess",
        "/v",
        "ActiveUser",
        "/t",
        "REG_DWORD",
        "/d",
        "0x2a",
        "/f",
    ]);
    assert!(o.status.success(), "{}", text(&o));
    let o = p.wine(&[
        "reg",
        "query",
        "HKEY_CURRENT_USER\\Software\\Valve\\Steam\\ActiveProcess",
        "/v",
        "ActiveUser",
    ]);
    assert!(text(&o).contains("REG_DWORD    0x2a"), "{}", text(&o));
    let o = p.wine(&["reg", "query", "HKCU\\Software\\Nope"]);
    assert_eq!(o.status.code(), Some(1));
    // A per-program override replaces wineboot's behaviour.
    std::fs::write(p.state().dir.join("script"), "wineboot exit:3\n").unwrap();
    assert_eq!(p.wine(&["wineboot", "-u"]).status.code(), Some(3));
}

#[test]
fn fake_wineserver_death_orphans_its_clients() {
    let p = Pfx::new();
    std::fs::create_dir_all(p.pfx.join(".fake-wine")).unwrap();
    std::fs::write(p.pfx.join(".fake-wine/server-script"), "die-after-ms 300\n").unwrap();
    let log = p.pfx.parent().unwrap().join("client.log");
    let f = std::fs::File::create(&log).unwrap();
    let mut client = p
        .cmd(WINE, true)
        .args(["C:\\x\\game.exe", "--fake", "hang"])
        .stderr(f)
        .spawn()
        .unwrap();
    until(
        "the orphan's server_register_wait flood",
        Duration::from_secs(5),
        || {
            std::fs::read_to_string(&log)
                .unwrap_or_default()
                .contains(script::SERVER_REGISTER_WAIT)
        },
    );
    // The orphan keeps running after its server died; the wait times out and kills it.
    let status = proc::wait_deadline(&mut client, Duration::from_millis(100)).unwrap();
    assert!(status.is_none(), "the orphan exited on its own: {status:?}");
}

// ---------------------------------------------------------------------------------------------
// Fakes end with the test they belong to (R8). Each test below re-runs itself in two roles, so the
// fake sits in the tree it has under nextest: this test → a copy of this binary named `cargo` (the
// "runner") → this binary again (the "test" the fake belongs to) → `sh` (a host that exits once
// the fake has found its test, or at once) → the fake. Killing the "test" with SIGKILL, as nextest
// kills a timed-out test, must end the fake: its fakes run in their own process groups, out of
// nextest's reach.

const ROLE: &str = "WTM_FAKE_OWNER_ROLE";
const PFX: &str = "WTM_FAKE_OWNER_PFX";
const ORIG: &str = "WTM_FAKE_OWNER_ORIG";
const SCRIPT: &str = "WTM_FAKE_OWNER_SCRIPT";
const WINESERVER: &str = "WTM_FAKE_OWNER_WINESERVER";
const HOST: &str = "WTM_FAKE_OWNER_HOST";
/// What a fake prints as it ends because its test is gone.
const OWNER_GONE_LINE: &str = "the test it belongs to is gone";

/// How the "test"'s host `sh` starts the fake, and when the host exits. A host that waits a fixed
/// time is not enough: an exec can stall for 10-20 s under load, and a fake that looks for its test
/// after its host has gone finds pid 1.
enum Host {
    /// Starts the fake and exits once it has registered with the prefix, by when it has looked
    /// for its test.
    Registered,
    /// Starts the fake and exits once this file exists.
    After(PathBuf),
    /// Exits at once. The fake is exec'd only once this file exists, from a runtime tree the
    /// "test" lays out with `fixtures::install_fake_runtime_tree` (`WINESERVER` the tree's, as
    /// `PrefixEnv` sets it).
    TreeExecAfter(PathBuf),
}

impl Host {
    fn encode(&self) -> String {
        match self {
            Host::Registered => "registered".to_owned(),
            Host::After(f) => format!("after:{}", f.display()),
            Host::TreeExecAfter(f) => format!("tree-exec-after:{}", f.display()),
        }
    }

    fn decode(s: &str) -> Host {
        if let Some(f) = s.strip_prefix("after:") {
            Host::After(f.into())
        } else if let Some(f) = s.strip_prefix("tree-exec-after:") {
            Host::TreeExecAfter(f.into())
        } else {
            assert_eq!(s, "registered");
            Host::Registered
        }
    }
}

fn role_args(test: &str) -> [&str; 4] {
    ["--exact", test, "--nocapture", "--test-threads=1"]
}

/// `sh` that waits, bounded (60 s), until the path the shell word `path` names exists.
fn sh_wait(path: &str) -> String {
    format!("i=0; while [ ! -e {path} ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done")
}

/// Plays the role this process was started in, if any (the caller then returns at once). The
/// "runner" starts the "test" from the original binary (not named like a runner) and waits for it.
/// The "test" starts the fake on `$WTM_FAKE_OWNER_SCRIPT` from `sh` as `$WTM_FAKE_OWNER_HOST` says,
/// with the fake's output in `<pfx>.log`, writes the fake's pid to `<pfx>.pid` once `sh` is gone,
/// and lives until killed.
fn owner_role(test: &str) -> bool {
    match std::env::var(ROLE).as_deref() {
        Ok("runner") => {
            let mut t = Command::new(std::env::var(ORIG).unwrap())
                .args(role_args(test))
                .env(ROLE, "test")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let _ = t.wait();
            true
        }
        Ok("test") => {
            let pfx = PathBuf::from(std::env::var(PFX).unwrap());
            let script = std::env::var(SCRIPT).unwrap();
            let log = pfx.with_extension("log");
            let fake =
                |wine: &Path| format!("'{}' 'C:\\x\\game.exe' --fake '{script}'", wine.display());
            let out = format!(">'{}' 2>&1", log.display());
            let mut server = PathBuf::from(std::env::var(WINESERVER).unwrap());
            let sh = match Host::decode(&std::env::var(HOST).unwrap()) {
                Host::Registered => format!(
                    "{} {out} & pid=$!; echo $pid; {}",
                    fake(Path::new(WINE)),
                    sh_wait(&format!("'{}/.fake-wine/clients/'\"$pid\"", pfx.display()))
                ),
                Host::After(f) => format!(
                    "{} {out} & echo $!; {}",
                    fake(Path::new(WINE)),
                    sh_wait(&format!("'{}'", f.display()))
                ),
                Host::TreeExecAfter(go) => {
                    let rt = fixtures::sikarugir(&pfx.parent().unwrap().join("data"));
                    let tree = fixtures::install_fake_runtime_tree(
                        rt.root.as_path(),
                        &rt.spec,
                        &fixtures::FakeWineBins::new(WINE, SERVER),
                    )
                    .unwrap();
                    server = rt.wineserver.as_path().to_path_buf();
                    let wine = tree.join(rt.spec.layout.bin.as_str()).join("wine");
                    format!(
                        "({}; exec {}) {out} & echo $!",
                        sh_wait(&format!("'{}'", go.display())),
                        fake(&wine)
                    )
                }
            };
            let o = Command::new("/bin/sh")
                .env_clear()
                .env("WINEPREFIX", &pfx)
                .env("WINESERVER", &server)
                .env("WINEDLLOVERRIDES", "winemenubuilder.exe=d;winedbg.exe=d")
                .env("WINEMSYNC", "1")
                .env("PATH", "/usr/bin:/bin")
                .args(["-c", &sh])
                .stdin(Stdio::null())
                .output()
                .unwrap();
            let tmp = pfx.with_extension("pid.tmp");
            std::fs::write(&tmp, String::from_utf8_lossy(&o.stdout).trim()).unwrap();
            std::fs::rename(&tmp, pfx.with_extension("pid")).unwrap();
            std::thread::sleep(Duration::from_secs(120));
            true
        }
        _ => false,
    }
}

/// The outer side of an owner tree.
struct OwnerTree {
    runner: std::process::Child,
    /// The process `sh` started for the fake; its host is gone once [`OwnerTree::start`] returns.
    fake: u32,
    fake_ref: Option<wtm_model::ProcRef>,
    log: PathBuf,
}

impl OwnerTree {
    /// Starts the tree of `test` on `p`, the fake running `script` with `wineserver` as its
    /// `WINESERVER` and started as `host` says, and returns once the fake's host is gone.
    fn start(test: &str, p: &Pfx, script: &str, wineserver: &Path, host: &Host) -> OwnerTree {
        let runner = p.pfx.parent().unwrap().join("bin/cargo");
        std::fs::create_dir_all(runner.parent().unwrap()).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), &runner).unwrap();
        let runner = Command::new(&runner)
            .args(role_args(test))
            .env(ROLE, "runner")
            .env(PFX, &p.pfx)
            .env(ORIG, std::env::current_exe().unwrap())
            .env(SCRIPT, script)
            .env(WINESERVER, wineserver)
            .env(HOST, host.encode())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid_file = p.pfx.with_extension("pid");
        until("the test's fake", Duration::from_secs(90), || {
            std::fs::read_to_string(&pid_file).is_ok_and(|s| !s.trim().is_empty())
        });
        let fake: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        OwnerTree {
            runner,
            fake,
            fake_ref: wtm_sys::procinfo::proc_ref(i32::try_from(fake).unwrap()).ok(),
            log: p.pfx.with_extension("log"),
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// The "test" (the runner's child), while it runs.
    fn test_pid(&self) -> Option<u32> {
        let runner = i32::try_from(self.runner.id()).ok()?;
        wtm_sys::procinfo::all_pids()
            .unwrap_or_default()
            .into_iter()
            .find(|q| wtm_sys::procinfo::info(*q).is_ok_and(|i| i.ppid == runner))
            .and_then(|q| u32::try_from(q).ok())
    }

    /// Kills the "test" as nextest kills a timed-out test: SIGKILL, nothing cleans up.
    fn kill_test(&mut self) {
        let test = self.test_pid().expect("the runner's test process");
        proc::kill_tree(test, nix::sys::signal::Signal::SIGKILL);
        let _ = self.runner.wait();
    }
}

/// Ends what is left of the tree, the fake included, so a failed test leaves nothing running.
impl Drop for OwnerTree {
    fn drop(&mut self) {
        if matches!(self.runner.try_wait(), Ok(None)) {
            if let Some(test) = self.test_pid() {
                proc::kill_tree(test, nix::sys::signal::Signal::SIGKILL);
            }
            let _ = self.runner.kill();
            let _ = self.runner.wait();
        }
        if let Some(r) = self.fake_ref
            && wtm_sys::procinfo::is_same_process(&r)
        {
            proc::signal(r.pid, nix::sys::signal::Signal::SIGKILL);
        }
    }
}

/// Creates its file when dropped, so a process waiting for it never outlives a failed test.
struct GoFile(PathBuf);

impl Drop for GoFile {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.0, "");
    }
}

/// A hung fake ends once the test it belongs to is gone, but not when only its host goes (a game
/// outlives its host and is re-adopted).
#[test]
fn a_hung_fake_ends_with_the_test_it_belongs_to() {
    const TEST: &str = "a_hung_fake_ends_with_the_test_it_belongs_to";
    if owner_role(TEST) {
        return;
    }
    let p = Pfx::new();
    let mut tree = OwnerTree::start(TEST, &p, "hang", Path::new(SERVER), &Host::Registered);
    // Its host (`sh`) is gone; the fake runs on while its test lives.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        wtm_testkit::locks::pid_alive(tree.fake),
        "a fake outlives its host"
    );
    tree.kill_test();
    until("the orphaned fake ends", Duration::from_secs(10), || {
        !wtm_testkit::locks::pid_alive(tree.fake)
    });
    assert!(tree.log().contains(OWNER_GONE_LINE), "{}", tree.log());
    until("its server lingers out", Duration::from_secs(15), || {
        p.state().live_server().is_none()
    });
}

/// The same when the test dies while its fake is still starting (four fakes of a loaded nextest
/// run were left hanging for hours). Starting a server can take seconds, and a fake that looks for
/// its test only after that finds itself under pid 1. Here the fake's wineserver is a wrapper that
/// waits for a go file: the test is killed while the fake waits in it, with the fake's host already
/// gone, and only then does the server start. The host exits once the wrapper runs, so the fake
/// that looks for its test as it starts finds it, and one that looks only after the server
/// started (int/m4 up to `2912aba`) does not.
#[test]
fn a_fake_killed_while_starting_its_server_still_ends_with_its_test() {
    const TEST: &str = "a_fake_killed_while_starting_its_server_still_ends_with_its_test";
    if owner_role(TEST) {
        return;
    }
    let p = Pfx::new();
    let dir = p.pfx.parent().unwrap();
    let started = dir.join("server-started");
    let go = GoFile(dir.join("server-go"));
    let wrapper = dir.join("wineserver");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\n: >'{}'\n{}\nexec '{SERVER}' \"$@\"\n",
            started.display(),
            sh_wait(&format!("'{}'", go.0.display()))
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut tree = OwnerTree::start(TEST, &p, "hang", &wrapper, &Host::After(started.clone()));
    assert!(started.exists(), "the host exits once the wrapper runs");
    assert!(
        p.state().live_server().is_none(),
        "the wrapper holds the server back"
    );
    tree.kill_test();
    drop(go);
    until("the fake ends", Duration::from_secs(30), || {
        !wtm_testkit::locks::pid_alive(tree.fake)
    });
    assert!(tree.log().contains(OWNER_GONE_LINE), "{}", tree.log());
    until("its server lingers out", Duration::from_secs(15), || {
        p.state().live_server().is_none()
    });
}

/// A scripted child ends with the test too, although it starts after its parent's host is gone
/// (so the walk up from the child stops at its parent, now under pid 1) and its parent exits
/// straight after: the parent hands the child its test (`WTM_FAKE_OWNER`).
#[test]
fn a_child_of_a_fake_ends_with_the_test_after_its_parent_exits() {
    const TEST: &str = "a_child_of_a_fake_ends_with_the_test_after_its_parent_exits";
    if owner_role(TEST) {
        return;
    }
    let p = Pfx::new();
    let mut tree = OwnerTree::start(
        TEST,
        &p,
        "sleep:5000;child:hang;exit:0",
        Path::new(SERVER),
        &Host::Registered,
    );
    assert!(
        !tree.log().contains("fake-child pid="),
        "the child started before its parent's host was gone: {}",
        tree.log()
    );
    until("the child starts", Duration::from_secs(30), || {
        tree.log().contains("fake-child pid=")
    });
    let child: u32 = tree
        .log()
        .lines()
        .find_map(|l| l.strip_prefix("fake-child pid="))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    until("its parent exits", Duration::from_secs(10), || {
        !wtm_testkit::locks::pid_alive(tree.fake)
    });
    std::thread::sleep(Duration::from_millis(1000));
    assert!(
        wtm_testkit::locks::pid_alive(child),
        "the child runs on while its test lives"
    );
    tree.kill_test();
    until("the child ends", Duration::from_secs(10), || {
        !wtm_testkit::locks::pid_alive(child)
    });
    assert!(tree.log().contains(OWNER_GONE_LINE), "{}", tree.log());
    until("its server lingers out", Duration::from_secs(15), || {
        p.state().live_server().is_none()
    });
}

/// A fake whose test died before the fake's `main` ran: no ancestry leads to the test any more
/// (four supervisor-spawned fakes, their env cleared, whose exec stalled for 11 s under load, hung
/// under pid 1 for hours). It finds its test through the owner marker of the runtime tree the test
/// laid out. Here the host exits at once, and the fake is exec'd from the tree only after the
/// test's SIGKILL.
#[test]
fn a_fake_that_starts_after_its_test_died_ends_through_its_tree_s_owner_marker() {
    const TEST: &str =
        "a_fake_that_starts_after_its_test_died_ends_through_its_tree_s_owner_marker";
    if owner_role(TEST) {
        return;
    }
    let p = Pfx::new();
    let go = GoFile(p.pfx.parent().unwrap().join("exec-go"));
    let mut tree = OwnerTree::start(
        TEST,
        &p,
        "hang",
        Path::new(SERVER),
        &Host::TreeExecAfter(go.0.clone()),
    );
    let waiting = wtm_sys::procinfo::info(i32::try_from(tree.fake).unwrap()).unwrap();
    assert_eq!(
        waiting.ppid, 1,
        "its host is gone: no ancestry leads to its test"
    );
    tree.kill_test();
    assert!(
        !p.pfx.join("drive_c").exists(),
        "the fake has not started yet"
    );
    drop(go);
    until("the fake ends", Duration::from_secs(60), || {
        !wtm_testkit::locks::pid_alive(tree.fake)
    });
    assert!(tree.log().contains(OWNER_GONE_LINE), "{}", tree.log());
    assert!(
        p.state().clients_dir().is_dir(),
        "the fake ran as a client: {}",
        tree.log()
    );
    until("its server lingers out", Duration::from_secs(15), || {
        p.state().live_server().is_none()
    });
}
