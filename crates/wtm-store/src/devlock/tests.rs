//! Tests of the dev lock protocol. Every test works in its own temp dir; none touches the real
//! `$DEV/gui.lock` or `$DEV/wine.lock`. Test names start with `lock_` (MILESTONES WP-0.1 accept).

use super::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::process::Output;

/// A host with a paused, virtual clock: `sleep` advances time instantly and counts the calls.
struct FakeHost {
    boot: u64,
    pid: u32,
    alive: RefCell<HashSet<u32>>,
    clock: Cell<SystemTime>,
    sleeps: Cell<u32>,
    slept: Cell<Duration>,
    env: HashMap<String, OsString>,
    #[allow(clippy::type_complexity)]
    on_sleep: RefCell<Option<Box<dyn FnMut(u32)>>>,
}

impl FakeHost {
    /// Boot time = the real one (so fresh directories are "this boot"); our pid is alive.
    fn new() -> Self {
        let boot = SystemHost::new().boot_time().expect("kern.boottime");
        let pid = 4_000_001;
        FakeHost {
            boot,
            pid,
            alive: RefCell::new(HashSet::from([pid])),
            clock: Cell::new(SystemTime::now()),
            sleeps: Cell::new(0),
            slept: Cell::new(Duration::ZERO),
            env: HashMap::new(),
            on_sleep: RefCell::new(None),
        }
    }

    fn with_env(mut self, k: &str, v: impl Into<OsString>) -> Self {
        self.env.insert(k.to_string(), v.into());
        self
    }

    fn set_alive(&self, pid: u32, alive: bool) {
        if alive {
            self.alive.borrow_mut().insert(pid);
        } else {
            self.alive.borrow_mut().remove(&pid);
        }
    }
}

impl Host for FakeHost {
    fn boot_time(&self) -> Result<u64, LockError> {
        Ok(self.boot)
    }
    fn pid_alive(&self, pid: u32) -> bool {
        self.alive.borrow().contains(&pid)
    }
    fn now(&self) -> SystemTime {
        self.clock.get()
    }
    fn sleep(&self, d: Duration) {
        self.clock.set(self.clock.get() + d);
        self.slept.set(self.slept.get() + d);
        self.sleeps.set(self.sleeps.get() + 1);
        if let Some(f) = self.on_sleep.borrow_mut().as_mut() {
            f(self.sleeps.get());
        }
    }
    fn pid(&self) -> u32 {
        self.pid
    }
    fn env(&self, key: &str) -> Option<OsString> {
        self.env.get(key).cloned()
    }
}

fn opts() -> AcquireOptions {
    AcquireOptions {
        poll: POLL_INTERVAL,
        max_wait: MAX_WAIT,
        worktree: "/Users/test/repo wt".into(),
        cmd: "cargo nextest run".into(),
    }
}

fn lock_in(dir: &Path, name: &str) -> LockPath {
    LockPath::new(name, dir.join(format!("{name}.lock"))).expect("lock path")
}

fn set_mtime(path: &Path, t: SystemTime) {
    let f = fs::File::open(path).expect("open for mtime");
    f.set_modified(t).expect("set mtime");
}

fn write_owner_file(lock: &LockPath, owner: &Owner) {
    fs::write(lock.owner_file(), owner.render()).expect("write owner");
}

fn real_boot() -> u64 {
    SystemHost::new().boot_time().expect("kern.boottime")
}

/// A pid that was alive a moment ago and is now dead (reaped).
fn dead_pid() -> u32 {
    let mut child = Command::new("/usr/bin/true").spawn().expect("spawn true");
    let pid = child.id();
    child.wait().expect("wait true");
    pid
}

/// Runs a command with a hard deadline (tests never hang).
fn run_bounded(cmd: &mut Command, secs: u64) -> Output {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let start = Instant::now();
    while child.try_wait().expect("try_wait").is_none() {
        if start.elapsed() > Duration::from_secs(secs) {
            let _ = child.kill();
            panic!("command exceeded its {secs}s deadline: {cmd:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().expect("output")
}

/// The transitional shell functions, verbatim from docs/MILESTONES.md "Safety rules".
const SHELL_FUNCS: &str = r#"
wtm_lock() {   # $1 = gui | wine. Waits at most 30 min; reclaims a lock left by an earlier boot or a dead pid.
  local d="$DEV/$1.lock" boot legacy waited=0 opid oboot
  boot=$(sysctl -n kern.boottime | sed -E 's/^[{] sec = ([0-9]+),.*/\1/')   # tv_sec of "{ sec = N, usec = M } <date>"
  legacy=$(sysctl -n kern.boottime | sed -E 's/.*sec = ([0-9]+).*/\1/')     # usec: what copies of the pre-CCR-0R.3-1 snippet wrote as "boot"
  until mkdir "$d" 2>/dev/null; do
    if [ "$(stat -f %m "$d" 2>/dev/null || echo "$boot")" -lt "$boot" ]; then
      rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # left over from before this boot
    fi
    if [ -f "$d.owner" ] && read -r opid oboot _ < "$d.owner" && { [ "$oboot" = "$boot" ] || [ "$oboot" = "$legacy" ]; } && ! kill -0 "$opid" 2>/dev/null; then
      rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # owner died
    fi
    sleep 5; waited=$((waited + 5))
    if [ "$waited" -ge 1800 ]; then echo "lock $1 held for 30 min by: $(cat "$d.owner" 2>/dev/null)" >&2; return 1; fi
  done
  echo "$$ $boot $PWD" > "$d.owner"
}
wtm_unlock() { rm -f "$DEV/$1.lock.owner"; rmdir "$DEV/$1.lock" 2>/dev/null; }
"#;

fn bash(dev: &Path, script: &str) -> Output {
    run_bounded(
        Command::new("/bin/bash")
            .arg("-c")
            .arg(format!("{SHELL_FUNCS}\n{script}"))
            .env("DEV", dev)
            .current_dir(dev),
        30,
    )
}

#[test]
fn lock_acquire_writes_owner_and_release_removes_both() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    let guard = acquire(&lock, &opts(), &host, &mut |_| panic!("must not wait")).expect("acquire");
    assert!(lock.dir().is_dir());
    let owner =
        Owner::parse(&fs::read_to_string(lock.owner_file()).expect("owner")).expect("parse");
    assert_eq!(owner.pid, host.pid);
    assert_eq!(owner.boot, host.boot);
    assert_eq!(owner.worktree, "/Users/test/repo wt");
    assert_eq!(owner.cmd.as_deref(), Some("cargo nextest run"));
    assert!(owner.started.is_some());
    assert_eq!(&owner, guard.owner());
    assert!(
        matches!(inspect(&lock, &host).expect("inspect"), LockState::Held { owner: Some(o), .. } if o.pid == host.pid)
    );
    guard.release().expect("release");
    assert!(!lock.dir().exists());
    assert!(!lock.owner_file().exists());
    assert_eq!(inspect(&lock, &host).expect("inspect"), LockState::Free);
    assert_eq!(host.sleeps.get(), 0);
}

#[test]
fn lock_guard_drop_releases() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "gui");
    {
        let _g = acquire(&lock, &opts(), &host, &mut |_| {}).expect("acquire");
        assert!(lock.dir().is_dir());
    }
    assert!(!lock.dir().exists());
    assert!(!lock.owner_file().exists());
}

#[test]
fn lock_parent_dir_is_created() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = LockPath::new("wine", tmp.path().join("not/yet/there/wine.lock")).expect("path");
    let g = acquire(&lock, &opts(), &host, &mut |_| {}).expect("acquire");
    assert!(lock.dir().is_dir());
    g.release().expect("release");
}

#[test]
fn lock_mkdir_interop_plain_mkdir_holder_blocks_until_rmdir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "gui");
    // A plain `mkdir "$DEV/gui.lock"` user: no owner file.
    let out = run_bounded(Command::new("/bin/mkdir").arg(lock.dir()), 10);
    assert!(out.status.success());
    let state = inspect(&lock, &host).expect("inspect");
    assert!(
        matches!(state, LockState::Held { owner: None, .. }),
        "{state:?}"
    );
    assert!(try_acquire(&lock, &opts(), &host).expect("try").is_none());
    // While waiting, the plain user runs `rmdir`; we get the lock on the next poll.
    let dir = lock.dir().to_path_buf();
    *host.on_sleep.borrow_mut() = Some(Box::new(move |n| {
        if n == 2 {
            let out = run_bounded(Command::new("/bin/rmdir").arg(&dir), 10);
            assert!(out.status.success());
        }
    }));
    let g = acquire(&lock, &opts(), &host, &mut |_| {}).expect("acquire");
    assert_eq!(host.sleeps.get(), 2);
    assert_eq!(host.slept.get(), Duration::from_secs(10));
    // And our lock blocks a plain mkdir user.
    let out = run_bounded(Command::new("/bin/mkdir").arg(lock.dir()), 10);
    assert!(
        !out.status.success(),
        "plain mkdir must fail while we hold the lock"
    );
    g.release().expect("release");
    let out = run_bounded(Command::new("/bin/mkdir").arg(lock.dir()), 10);
    assert!(out.status.success(), "plain mkdir succeeds after release");
}

#[test]
fn lock_stale_by_boot_time_is_reclaimed_without_waiting() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let lock = lock_in(tmp.path(), "wine");
    fs::create_dir(lock.dir()).expect("mkdir");
    let mut host = FakeHost::new();
    host.boot = unix_secs(SystemTime::now()) + 3600; // the machine "rebooted" after the lock was made
    let alive_owner = Owner {
        pid: host.pid,
        boot: host.boot,
        worktree: "/x".into(),
        cmd: None,
        started: None,
    };
    write_owner_file(&lock, &alive_owner); // even a live-looking owner cannot save a pre-boot dir
    let state = inspect(&lock, &host).expect("inspect");
    assert!(
        matches!(
            state,
            LockState::Stale {
                reason: StaleReason::PredatesBoot,
                ..
            }
        ),
        "{state:?}"
    );
    let g = acquire(&lock, &opts(), &host, &mut |_| panic!("must not wait")).expect("acquire");
    assert_eq!(host.sleeps.get(), 0);
    assert_eq!(g.owner().pid, host.pid);
    g.release().expect("release");
}

#[test]
fn lock_stale_by_boot_time_with_real_mtime_and_real_boot() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let lock = lock_in(tmp.path(), "gui");
    fs::create_dir(lock.dir()).expect("mkdir");
    // A directory last touched before this boot, as after a forced reboot.
    let before_boot = UNIX_EPOCH + Duration::from_secs(real_boot() - 600);
    set_mtime(lock.dir(), before_boot);
    let host = SystemHost::new();
    let state = inspect(&lock, &host).expect("inspect");
    assert!(
        matches!(
            state,
            LockState::Stale {
                reason: StaleReason::PredatesBoot,
                owner: None,
                ..
            }
        ),
        "{state:?}"
    );
    assert_eq!(
        clear_stale(&lock, &host).expect("clear"),
        Some(StaleReason::PredatesBoot)
    );
    assert!(!lock.dir().exists());
}

#[test]
fn lock_owner_boot_field_never_makes_a_live_lock_stale() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    fs::create_dir(lock.dir()).expect("mkdir");
    // Boot values that do not match `kern.boottime` sec: a clock step moved it, or the owner is a
    // copy of the pre-CCR-0R.3-1 `wtm_lock`, whose greedy sed recorded the `usec` field (the
    // legacy token, e.g. 78857).
    for boot in [host.boot - 30, host.boot + 30, 78_857, 0] {
        host.set_alive(host.pid, true);
        write_owner_file(
            &lock,
            &Owner {
                pid: host.pid,
                boot,
                worktree: "/x".into(),
                cmd: None,
                started: None,
            },
        );
        let state = inspect(&lock, &host).expect("inspect");
        assert!(
            matches!(state, LockState::Held { owner: Some(_), .. }),
            "boot {boot}: {state:?}"
        );
        // Only a dead pid (or a pre-boot directory) makes it stale, whatever the boot token.
        host.set_alive(host.pid, false);
        let state = inspect(&lock, &host).expect("inspect");
        assert!(
            matches!(
                state,
                LockState::Stale {
                    reason: StaleReason::OwnerDead,
                    ..
                }
            ),
            "boot {boot}: {state:?}"
        );
    }
}

#[test]
fn lock_stale_by_dead_pid_is_reclaimed_without_waiting() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    fs::create_dir(lock.dir()).expect("mkdir");
    let other = 4_000_777;
    host.set_alive(other, true);
    write_owner_file(
        &lock,
        &Owner {
            pid: other,
            boot: host.boot,
            worktree: "/other".into(),
            cmd: Some("wine".into()),
            started: Some(1),
        },
    );
    assert!(matches!(
        inspect(&lock, &host).expect("inspect"),
        LockState::Held { .. }
    ));
    host.set_alive(other, false); // the owner crashed without unlocking
    let state = inspect(&lock, &host).expect("inspect");
    assert!(
        matches!(
            state,
            LockState::Stale {
                reason: StaleReason::OwnerDead,
                ..
            }
        ),
        "{state:?}"
    );
    let g = acquire(&lock, &opts(), &host, &mut |_| panic!("must not wait")).expect("acquire");
    assert_eq!(host.sleeps.get(), 0);
    assert_eq!(g.owner().pid, host.pid);
    g.release().expect("release");
}

#[test]
fn lock_stale_by_dead_pid_on_the_real_host() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = SystemHost::new();
    let lock = lock_in(tmp.path(), "wine");
    fs::create_dir(lock.dir()).expect("mkdir");
    let pid = dead_pid();
    assert!(!pid_alive(pid));
    assert!(pid_alive(std::process::id()));
    assert!(
        pid_alive(1),
        "launchd is another user's process: EPERM counts as alive"
    );
    assert!(!pid_alive(0));
    write_owner_file(
        &lock,
        &Owner {
            pid,
            boot: host.boot_time().expect("boot"),
            worktree: "/gone".into(),
            cmd: None,
            started: None,
        },
    );
    let start = Instant::now();
    let g = acquire(&lock, &opts(), &host, &mut |_| panic!("must not wait")).expect("acquire");
    assert!(start.elapsed() < POLL_INTERVAL, "reclaimed without a poll");
    assert_eq!(g.owner().pid, std::process::id());
    g.release().expect("release");
}

#[test]
fn lock_live_owner_times_out_after_30_min_on_a_paused_clock() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    fs::create_dir(lock.dir()).expect("mkdir");
    let holder = 4_000_555;
    host.set_alive(holder, true);
    write_owner_file(
        &lock,
        &Owner {
            pid: holder,
            boot: host.boot,
            worktree: "/Users/x/wt-holder".into(),
            cmd: Some("cargo xtask it".into()),
            started: Some(1),
        },
    );
    let mut reports = Vec::new();
    let err = acquire(&lock, &opts(), &host, &mut |ev| reports.push(ev.waited))
        .expect_err("must time out");
    // 30 min of 5 s polls, all on the virtual clock: the test itself takes milliseconds.
    assert_eq!(host.sleeps.get(), 360);
    assert_eq!(host.slept.get(), MAX_WAIT);
    // Told on the first wait and then once a minute.
    assert_eq!(reports.len(), 30);
    assert_eq!(reports[0], Duration::ZERO);
    assert_eq!(reports[1], Duration::from_secs(60));
    match &err {
        LockError::TimedOut { waited, owner, .. } => {
            assert_eq!(*waited, MAX_WAIT);
            assert!(owner.contains("pid 4000555"), "{owner}");
            assert!(owner.contains("/Users/x/wt-holder"), "{owner}");
        }
        e => panic!("unexpected error {e:?}"),
    }
    let msg = err.to_string();
    assert!(
        msg.starts_with("lock wine held for 30 min by: pid 4000555"),
        "{msg}"
    );
    // The lock is untouched.
    assert!(lock.dir().is_dir());
    assert!(lock.owner_file().is_file());
}

#[test]
fn lock_released_while_waiting_is_taken_on_the_next_poll() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "gui");
    let holder = 4_000_556;
    host.set_alive(holder, true);
    fs::create_dir(lock.dir()).expect("mkdir");
    write_owner_file(
        &lock,
        &Owner {
            pid: holder,
            boot: host.boot,
            worktree: String::new(),
            cmd: None,
            started: None,
        },
    );
    let (dir, file) = (lock.dir().to_path_buf(), lock.owner_file());
    *host.on_sleep.borrow_mut() = Some(Box::new(move |n| {
        if n == 3 {
            fs::remove_file(&file).expect("rm owner");
            fs::remove_dir(&dir).expect("rmdir");
        }
    }));
    let g = acquire(&lock, &opts(), &host, &mut |_| {}).expect("acquire");
    assert_eq!(host.slept.get(), Duration::from_secs(15));
    g.release().expect("release");
}

#[test]
fn lock_try_acquire_returns_none_when_held() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    let g = acquire(&lock, &opts(), &host, &mut |_| {}).expect("acquire");
    assert!(try_acquire(&lock, &opts(), &host).expect("try").is_none());
    assert_eq!(host.sleeps.get(), 0);
    g.release().expect("release");
    let g2 = try_acquire(&lock, &opts(), &host)
        .expect("try")
        .expect("free now");
    g2.release().expect("release");
}

#[test]
fn lock_leftover_owner_file_does_not_steal_a_plain_mkdir_lock() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "gui");
    // An earlier holder's owner file, left behind by a plain `rmdir`, names a dead pid…
    write_owner_file(
        &lock,
        &Owner {
            pid: 4_000_999,
            boot: host.boot,
            worktree: "/old".into(),
            cmd: None,
            started: None,
        },
    );
    set_mtime(
        &lock.owner_file(),
        SystemTime::now() - Duration::from_secs(3600),
    );
    // …and a plain mkdir user now holds the lock.
    fs::create_dir(lock.dir()).expect("mkdir");
    let state = inspect(&lock, &host).expect("inspect");
    assert!(
        matches!(state, LockState::Held { owner: None, .. }),
        "{state:?}"
    );
    assert_eq!(clear_stale(&lock, &host).expect("clear"), None);
    assert!(lock.dir().is_dir());
}

#[test]
fn lock_release_refuses_when_the_owner_changed() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    let g = acquire(&lock, &opts(), &host, &mut |_| {}).expect("acquire");
    // Someone reclaimed it (wrongly) and took it over.
    write_owner_file(
        &lock,
        &Owner {
            pid: 4_000_123,
            boot: host.boot,
            worktree: "/thief".into(),
            cmd: None,
            started: Some(5),
        },
    );
    assert!(matches!(g.release(), Err(LockError::NotOwner(_))));
    assert!(
        lock.dir().is_dir(),
        "a lock that is not ours is left in place"
    );
    assert!(lock.owner_file().is_file());
}

#[test]
fn lock_reentrant_when_the_held_env_names_the_live_owner() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let base = FakeHost::new();
    let pid = base.pid;
    let dev = tmp.path().join("dev");
    let host = base
        .with_env("WINTOMAC_DEV", dev.as_os_str())
        .with_env("WINTOMAC_DEV_WINE_LOCK_HELD", pid.to_string());
    let lock = LockPath::for_kind(LockKind::Wine, &host).expect("path");
    assert_eq!(lock.dir(), dev.join("wine.lock"));
    // Without a holder the env var means nothing: a normal acquisition.
    let outer = acquire(&lock, &opts(), &host, &mut |_| {}).expect("outer");
    assert!(!outer.is_reentrant());
    // A nested acquisition (a child of the holder) does not wait for itself.
    let inner = acquire(&lock, &opts(), &host, &mut |_| panic!("must not wait")).expect("inner");
    assert!(inner.is_reentrant());
    inner.release().expect("inner release is a no-op");
    assert!(lock.dir().is_dir(), "the outer holder still holds it");
    outer.release().expect("outer release");
    assert!(!lock.dir().exists());
}

#[test]
fn lock_reentrancy_env_naming_someone_else_does_not_bypass_the_lock() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let base = FakeHost::new();
    let host = base
        .with_env("WINTOMAC_DEV", tmp.path().as_os_str())
        .with_env("WINTOMAC_DEV_WINE_LOCK_HELD", "4000321");
    let lock = LockPath::for_kind(LockKind::Wine, &host).expect("path");
    fs::create_dir(lock.dir()).expect("mkdir");
    host.set_alive(4_000_654, true);
    write_owner_file(
        &lock,
        &Owner {
            pid: 4_000_654,
            boot: host.boot,
            worktree: "/x".into(),
            cmd: None,
            started: None,
        },
    );
    assert!(try_acquire(&lock, &opts(), &host).expect("try").is_none());
}

#[test]
fn lock_shareable_holder_is_joined_in_process_but_plain_acquire_still_waits() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    let no_wait = AcquireOptions {
        max_wait: Duration::ZERO,
        ..opts()
    };
    let case = acquire_shareable(&lock, &opts(), &host, &mut |_| panic!("must not wait"))
        .expect("case lock");
    assert!(case.is_shareable() && !case.is_reentrant());
    assert!(held_shareable_in_process(&lock, &host));
    // DirectWineExec inside the case: re-enters at once (no 30-minute wait on itself).
    let exec =
        acquire_or_join(&lock, &opts(), &host, &mut |_| panic!("must not wait")).expect("join");
    assert!(exec.is_reentrant() && !exec.is_shareable());
    // The same path spelled through a symlinked parent joins too.
    let alias = tmp.path().join("alias");
    std::os::unix::fs::symlink(tmp.path(), &alias).expect("symlink");
    let via_alias = lock_in(&alias, "wine");
    let exec2 = acquire_or_join(&via_alias, &no_wait, &host, &mut |_| {}).expect("join alias");
    assert!(exec2.is_reentrant());
    // A plain acquisition (another case on another thread) does not join: it waits.
    assert!(try_acquire(&lock, &opts(), &host).expect("try").is_none());
    assert!(matches!(
        acquire_shareable(&lock, &no_wait, &host, &mut |_| {}),
        Err(LockError::TimedOut { .. })
    ));
    exec.release().expect("joined release is a no-op");
    exec2.release().expect("joined release is a no-op");
    assert!(lock.dir().is_dir(), "the case still holds it");
    case.release().expect("case release");
    assert!(!lock.dir().exists());
    assert!(!held_shareable_in_process(&lock, &host));
    // With no shareable holder, acquire_or_join is a plain exclusive acquisition.
    let solo = acquire_or_join(&lock, &opts(), &host, &mut |_| {}).expect("solo");
    assert!(!solo.is_reentrant());
    assert!(matches!(
        acquire_or_join(&lock, &no_wait, &host, &mut |_| {}),
        Err(LockError::TimedOut { .. })
    ));
    solo.release().expect("solo release");
    assert_eq!(host.sleeps.get(), 0);
}

#[test]
fn lock_join_never_reenters_a_reclaimed_lock() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    let case = acquire_shareable(&lock, &opts(), &host, &mut |_| {}).expect("case lock");
    // Someone reclaimed the lock and holds it now.
    host.set_alive(4_000_777, true);
    write_owner_file(
        &lock,
        &Owner {
            pid: 4_000_777,
            boot: host.boot,
            worktree: "/other".into(),
            cmd: None,
            started: Some(1),
        },
    );
    let no_wait = AcquireOptions {
        max_wait: Duration::ZERO,
        ..opts()
    };
    assert!(matches!(
        acquire_or_join(&lock, &no_wait, &host, &mut |_| {}),
        Err(LockError::TimedOut { .. })
    ));
    assert!(matches!(case.release(), Err(LockError::NotOwner(_))));
    assert!(lock.dir().is_dir(), "the new holder's lock is left alone");
}

#[test]
fn lock_kept_guard_stays_held_until_its_process_is_gone() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    let g = acquire_shareable(&lock, &opts(), &host, &mut |_| {}).expect("acquire");
    assert_eq!(g.keep(), lock.dir());
    assert!(lock.dir().is_dir() && lock.owner_file().is_file());
    assert!(
        !held_shareable_in_process(&lock, &host),
        "kept is not shared"
    );
    assert!(try_acquire(&lock, &opts(), &host).expect("try").is_none());
    // The holder's process exits: the lock is stale and the next waiter reclaims it at once.
    let mut next = FakeHost::new();
    next.pid = 4_000_002;
    next.set_alive(host.pid, false);
    next.set_alive(next.pid, true);
    let g2 = acquire(&lock, &opts(), &next, &mut |_| panic!("must not wait")).expect("reclaim");
    assert_eq!(g2.owner().pid, 4_000_002);
    g2.release().expect("release");
}

/// A joined guard (a `DirectWineExec` inside a case) that kept the lock because processes
/// outlived SIGKILL makes the case keep it too, instead of releasing it beside them.
#[test]
fn lock_joined_keep_makes_the_shareable_holder_keep_the_lock() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    let case = acquire_shareable(&lock, &opts(), &host, &mut |_| {}).expect("case lock");
    let exec = acquire_or_join(&lock, &opts(), &host, &mut |_| {}).expect("join");
    assert!(exec.is_joined() && !case.is_joined());
    assert!(!case.keep_requested());
    assert_eq!(exec.keep(), lock.dir());
    assert!(case.keep_requested());
    assert!(matches!(case.release(), Err(LockError::Kept(_))));
    assert!(lock.dir().is_dir() && lock.owner_file().is_file());
    assert!(!held_shareable_in_process(&lock, &host));
    // Dropping a shareable holder whose joiner asked to keep does not release either.
    let lock2 = lock_in(tmp.path(), "wine2");
    let case2 = acquire_shareable(&lock2, &opts(), &host, &mut |_| {}).expect("case lock");
    let _ = acquire_or_join(&lock2, &opts(), &host, &mut |_| {})
        .expect("join")
        .keep();
    drop(case2);
    assert!(lock2.dir().is_dir());
}

#[test]
fn lock_reclaim_mutex_serialises_reclaimers() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "wine");
    fs::create_dir(lock.dir()).expect("mkdir");
    write_owner_file(
        &lock,
        &Owner {
            pid: 4_000_998,
            boot: host.boot,
            worktree: "/dead".into(),
            cmd: None,
            started: None,
        },
    );
    // Another process is reclaiming right now.
    let mutex = sibling(lock.dir(), ".reclaim");
    fs::create_dir(&mutex).expect("mutex");
    assert_eq!(reclaim(&lock, &host).expect("reclaim"), Reclaim::Busy);
    assert!(lock.dir().is_dir());
    // A reclaimer that crashed long ago does not block forever.
    set_mtime(&mutex, SystemTime::now() - Duration::from_secs(600));
    assert_eq!(reclaim(&lock, &host).expect("reclaim"), Reclaim::Reclaimed);
    assert!(!lock.dir().exists());
    assert!(!lock.owner_file().exists());
    assert!(!mutex.exists());
    // Re-checked under the mutex: a lock that is no longer stale is left alone.
    let g = acquire(&lock, &opts(), &host, &mut |_| {}).expect("acquire");
    assert_eq!(reclaim(&lock, &host).expect("reclaim"), Reclaim::NotStale);
    assert!(lock.dir().is_dir());
    g.release().expect("release");
}

#[test]
fn lock_path_that_is_a_file_is_an_error_not_a_hang() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeHost::new();
    let lock = lock_in(tmp.path(), "gui");
    fs::write(lock.dir(), b"oops").expect("file");
    assert!(matches!(
        inspect(&lock, &host),
        Err(LockError::NotADirectory(_))
    ));
    assert!(matches!(
        acquire(&lock, &opts(), &host, &mut |_| {}),
        Err(LockError::NotADirectory(_))
    ));
    assert_eq!(host.sleeps.get(), 0);
}

#[test]
fn lock_paths_reject_a_quoted_tilde_and_relative_paths() {
    let err = LockPath::new("gui", "~/Library/Application Support/wintomac-dev/gui.lock")
        .expect_err("quoted tilde");
    assert!(err.to_string().contains("$HOME"), "{err}");
    assert!(LockPath::new("gui", "relative/gui.lock").is_err());
    let host = FakeHost::new().with_env("WINTOMAC_DEV", "~/dev");
    assert!(LockPath::for_kind(LockKind::Gui, &host).is_err());
}

#[test]
fn lock_paths_resolve_from_home_dev_and_overrides() {
    let host = FakeHost::new().with_env("HOME", "/Users/someone");
    let gui = LockPath::for_kind(LockKind::Gui, &host).expect("gui");
    assert_eq!(
        gui.dir(),
        Path::new("/Users/someone/Library/Application Support/wintomac-dev/gui.lock")
    );
    assert_eq!(
        gui.owner_file(),
        Path::new("/Users/someone/Library/Application Support/wintomac-dev/gui.lock.owner")
    );
    let host = FakeHost::new()
        .with_env("HOME", "/Users/someone")
        .with_env("WINTOMAC_DEV", "/tmp/devroot")
        .with_env("WINTOMAC_DEV_WINE_LOCK", "/tmp/elsewhere/wine.lock");
    assert_eq!(
        LockPath::for_kind(LockKind::Gui, &host).expect("gui").dir(),
        Path::new("/tmp/devroot/gui.lock")
    );
    assert_eq!(
        LockPath::for_kind(LockKind::Wine, &host)
            .expect("wine")
            .dir(),
        Path::new("/tmp/elsewhere/wine.lock")
    );
    let nohome = FakeHost::new();
    assert!(matches!(
        LockPath::for_kind(LockKind::Gui, &nohome),
        Err(LockError::NoHome)
    ));
}

#[test]
fn lock_owner_file_format_matches_the_shell_functions() {
    // What `wtm_lock` writes: "$$ $boot $PWD" (PWD may contain spaces).
    let o = Owner::parse("51234 1793578287 /Users/user/Library/Application Support/x\n")
        .expect("parse shell owner");
    assert_eq!(o.pid, 51234);
    assert_eq!(o.boot, 1_793_578_287);
    assert_eq!(o.worktree, "/Users/user/Library/Application Support/x");
    assert_eq!(o.cmd, None);
    assert!(Owner::parse("").is_none());
    assert!(Owner::parse("abc 1 /x").is_none());
    assert!(Owner::parse("12").is_none());
    let bare = Owner::parse("12 34").expect("no worktree");
    assert_eq!(bare.worktree, "");
    // What we write round-trips and keeps a shell-readable first line.
    let ours = Owner {
        pid: 77,
        boot: 1_793_578_287,
        worktree: "/a b/c".into(),
        cmd: Some("cargo xtask with-lock wine -- sh -c 'x\ny'".into()),
        started: Some(1_793_600_000),
    };
    let text = ours.render();
    assert!(text.starts_with("77 1793578287 /a b/c\n"), "{text}");
    let back = Owner::parse(&text).expect("round trip");
    assert_eq!(
        back.cmd.as_deref(),
        Some("cargo xtask with-lock wine -- sh -c 'x y'")
    );
    assert_eq!(back.started, ours.started);
    let tmp = tempfile::tempdir().expect("tempdir");
    let f = tmp.path().join("o");
    fs::write(&f, &text).expect("write");
    let out = run_bounded(
        Command::new("/bin/bash")
            .arg("-c")
            .arg(r#"read -r opid oboot _ < "$1"; echo "$opid|$oboot""#)
            .arg("bash")
            .arg(&f),
        10,
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "77|1793578287");
}

#[test]
fn lock_boottime_parser() {
    assert_eq!(
        parse_boottime("{ sec = 1793578287, usec = 78857 } Sun Nov  1 19:11:27 2026\n"),
        Some(1_793_578_287)
    );
    assert_eq!(parse_boottime("garbage"), None);
    let real = real_boot();
    let now = unix_secs(SystemTime::now());
    assert!(real > 1_600_000_000 && real <= now, "boot {real} now {now}");
}

/// Kills (and reaps) a child when dropped, so a failing assertion never leaks a process.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn lock_shell_wtm_lock_interop() {
    use std::io::{BufRead as _, BufReader};
    let tmp = tempfile::tempdir().expect("tempdir");
    let dev = tmp.path();
    let host = SystemHost::new();
    let lock = lock_in(dev, "wine");

    // 1. A live shell holder (the documented `wtm_lock`, verbatim) is respected: it is held, a
    //    try fails and `clear_stale` leaves it alone. Since CCR-0R.3-1 its owner file records
    //    kern.boottime sec, the same boot value we write.
    let mut shell = KillOnDrop(
        Command::new("/bin/bash")
            .arg("-c")
            .arg(format!(
                "{SHELL_FUNCS}\nwtm_lock wine && echo $$ && exec sleep 60"
            ))
            .env("DEV", dev)
            .current_dir(dev)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn bash"),
    );
    let mut line = String::new();
    BufReader::new(shell.0.stdout.take().expect("stdout"))
        .read_line(&mut line)
        .expect("read pid");
    let shell_pid: u32 = line.trim().parse().expect("pid");
    let state = inspect(&lock, &host).expect("inspect");
    match &state {
        LockState::Held { owner: Some(o), .. } => {
            assert_eq!(o.pid, shell_pid);
            assert_eq!(
                o.boot,
                real_boot(),
                "the fixed shell sed picks sec, not usec"
            );
        }
        s => panic!("expected a held shell lock, got {s:?}"),
    }
    assert!(try_acquire(&lock, &opts(), &host).expect("try").is_none());
    assert_eq!(clear_stale(&lock, &host).expect("clear"), None);
    assert!(lock.dir().is_dir());

    // 2. The shell holder dies without unlocking (a crash): the dead pid makes it stale and we
    //    take it at once.
    drop(shell);
    let state = inspect(&lock, &host).expect("inspect");
    assert!(
        matches!(
            state,
            LockState::Stale {
                reason: StaleReason::OwnerDead,
                ..
            }
        ),
        "{state:?}"
    );
    let g = acquire(&lock, &opts(), &host, &mut |_| panic!("must not wait")).expect("acquire");

    // 3. While we hold it, the shell's own staleness test sees a live owner, so `wtm_lock` would
    //    wait rather than steal it; a plain mkdir fails.
    let out = bash(
        dev,
        r#"d="$DEV/wine.lock"
           mkdir "$d" 2>/dev/null && echo stolen
           read -r opid oboot _ < "$d.owner"
           if kill -0 "$opid" 2>/dev/null; then echo live; fi"#,
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "live",
        "{out:?}"
    );

    // 4. After we release it, the shell takes it at once and `wtm_unlock` frees it.
    g.release().expect("release");
    let out = bash(
        dev,
        "wtm_lock wine && test -d \"$DEV/wine.lock\" && wtm_unlock wine && echo ok",
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok", "{out:?}");
    assert_eq!(inspect(&lock, &host).expect("inspect"), LockState::Free);
}
