//! nf-stub: spike launcher placed in `Foo.app/Contents/MacOS/` (CFBundleExecutable).
//!
//! Reads `Contents/Resources/launch.conf` (key=value lines, `#` comments):
//!   mode=exec|spawn        exec(): replace this process (same PID, same LaunchServices entry)
//!                          spawn: posix_spawn a child and wait for it, then exit with its status
//!   program=PATH           `@bundle` expands to the .app root
//!   arg=VALUE              repeated, in order
//!   env=KEY=VALUE          repeated; `@bundle` expands in the value
//!   cwd=PATH
//!   log=PATH               stub events + child stdout/stderr (LaunchServices drops stdio)
//!   pre_exec_delay_ms=N    sleep N ms before exec/spawn
//!   wait_game_ms=N         before exec/spawn, poll the notify key
//!                          com.apple.system.game_mode_status_changed until it is non-zero
//!                          (gamepolicyd has identified this process as a game) or N ms pass
//!
//! std only, so it builds offline. Not production code.
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

unsafe extern "C" {
    fn notify_register_check(name: *const std::ffi::c_char, out_token: *mut i32) -> u32;
    fn notify_get_state(token: i32, state: *mut u64) -> u32;
}

/// Polls the Game Mode notify key; returns (state, waited).
fn wait_game(max: Duration) -> (u64, Duration) {
    let t0 = Instant::now();
    let mut tok = 0i32;
    let name = c"com.apple.system.game_mode_status_changed";
    if unsafe { notify_register_check(name.as_ptr(), &mut tok) } != 0 {
        return (u64::MAX, Duration::ZERO);
    }
    loop {
        let mut st = 0u64;
        unsafe { notify_get_state(tok, &mut st) };
        if st != 0 || t0.elapsed() >= max {
            return (st, t0.elapsed());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn main() {
    let exe = std::env::current_exe().expect("current_exe");
    // .../Foo.app/Contents/MacOS/nf-stub -> .../Foo.app
    let bundle: PathBuf = exe.ancestors().nth(3).expect("bundle root").to_path_buf();
    let b = bundle.to_string_lossy().to_string();
    let conf_path = bundle.join("Contents/Resources/launch.conf");
    let conf = std::fs::read_to_string(&conf_path).unwrap_or_else(|e| {
        eprintln!("nf-stub: cannot read {}: {e}", conf_path.display());
        std::process::exit(2)
    });

    let (mut mode, mut program, mut cwd, mut log) = ("spawn".to_string(), String::new(), None, None);
    let (mut args, mut envs) = (Vec::<String>::new(), Vec::<(String, String)>::new());
    let (mut delay_ms, mut wait_ms) = (0u64, 0u64);
    for line in conf.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.replace("@bundle", &b);
        match k {
            "mode" => mode = v,
            "program" => program = v,
            "arg" => args.push(v),
            "env" => {
                if let Some((ek, ev)) = v.split_once('=') {
                    envs.push((ek.to_string(), ev.to_string()));
                }
            }
            "cwd" => cwd = Some(v),
            "log" => log = Some(v),
            "pre_exec_delay_ms" => delay_ms = v.parse().unwrap_or(0),
            "wait_game_ms" => wait_ms = v.parse().unwrap_or(0),
            _ => {}
        }
    }

    let mut logf: Option<File> =
        log.as_ref().and_then(|p| OpenOptions::new().create(true).append(true).open(p).ok());
    let mut say = |s: String| {
        if let Some(f) = logf.as_mut() {
            let _ = writeln!(f, "[nf-stub {:.3}] {s}", now());
        }
    };
    say(format!(
        "pid={} ppid={} mode={mode} exe={} program={program} args={args:?}",
        std::process::id(),
        std::os::unix::process::parent_id(),
        exe.display()
    ));

    let mut cmd = Command::new(&program);
    cmd.args(&args);
    for (k, v) in &envs {
        cmd.env(k, v);
    }
    if let Some(c) = &cwd {
        cmd.current_dir(c);
    }
    if let Some(p) = &log {
        if let (Ok(o), Ok(e)) = (
            OpenOptions::new().create(true).append(true).open(p),
            OpenOptions::new().create(true).append(true).open(p),
        ) {
            cmd.stdout(Stdio::from(o)).stderr(Stdio::from(e));
        }
    }

    if wait_ms > 0 {
        let (st, waited) = wait_game(Duration::from_millis(wait_ms));
        say(format!("game_mode_status={st} after {} ms", waited.as_millis()));
    }
    if delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(delay_ms));
        say(format!("slept {delay_ms} ms"));
    }

    if mode == "exec" {
        say("exec now".into());
        let err = cmd.exec();
        say(format!("exec failed: {err}"));
        std::process::exit(127);
    }
    let t0 = now();
    match cmd.spawn() {
        Ok(mut child) => {
            say(format!("spawned child pid={}", child.id()));
            let st = child.wait();
            say(format!("child exited {st:?} after {:.2}s", now() - t0));
            std::process::exit(st.ok().and_then(|s| s.code()).unwrap_or(1));
        }
        Err(e) => {
            say(format!("spawn failed: {e}"));
            std::process::exit(127);
        }
    }
}
