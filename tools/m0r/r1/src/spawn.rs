//! `r1 run`: the DirectShim launch (ARCHITECTURE §7.4 steps 5–9, cut down to what R1 measures).
//!
//! 1. Start `wineserver -f -p<linger>` with the plan env and wait for its socket (§7.2).
//! 2. `posix_spawn` the shim's loader (`<App>.app/Contents/MacOS/<slug>`) with exactly the plan env,
//!    in its own process group, stdin `/dev/null`, stderr appended to `wine.log` (§7.3).
//! 3. Watch: stdout lines with timestamps (the test app's `PASS`/`FAIL` line marks its last frame),
//!    LaunchServices identity (`lsappinfo`), frontmost state, exit status, and the server's exit.
//! 4. Enforce a hard deadline: SIGKILL the process group, then `wineserver -k`.
//!
//! The exit linger is `exit_ms - verdict_ms`: from the line printed after the last frame to the
//! loader's exit (S04 saw 15 s once, in 1 of 7 bundled fullscreen runs).

use crate::envfile::{self, EnvList};
use crate::kv::Kv;
use crate::lsapp::{self, AppInfo};
use crate::proc::{self, exit_parts, kill_group, wait_until};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct RunOpts {
    pub env_file: PathBuf,
    pub out: PathBuf,
    pub cwd: PathBuf,
    pub bundle_id: Option<String>,
    /// `Some(linger)` starts `wineserver -f -p<linger>` first; `None` lets the loader start it.
    pub server_linger: Option<u32>,
    pub deadline: Duration,
    /// After the loader exits, how long to keep watching LaunchServices and the server.
    pub tail: Duration,
    /// A-lite only: `open -b <bundle id>` once registered (what a Dock click does).
    pub kick: bool,
    pub screen_locked: bool,
    pub program: PathBuf,
    pub args: Vec<String>,
}

#[derive(Default)]
struct Shared {
    verdict_line: Option<String>,
    verdict_ms: Option<u64>,
    warn_line: Option<String>,
    app: Kv,
    exited_at: Option<Instant>,
}

#[derive(Default)]
struct LsResult {
    seen_ms: Option<u64>,
    info: Option<AppInfo>,
    gone_after_exit_ms: Option<u64>,
    front_samples: u32,
    front_hits: u32,
    first_front_ms: Option<u64>,
    kicks: u32,
}

fn ms(d: Duration) -> u64 {
    d.as_millis() as u64
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(ms)
        .unwrap_or(0)
}

/// Wine's server socket for a prefix: `/tmp/.wine-<uid>/server-<dev>-<inode>/socket` (hex).
pub fn server_socket(prefix: &Path) -> Result<PathBuf, String> {
    let md = fs::metadata(prefix).map_err(|e| format!("prefix {}: {e}", prefix.display()))?;
    Ok(PathBuf::from(format!(
        "/tmp/.wine-{}/server-{:x}-{:x}/socket",
        md.uid(),
        md.dev() as u64,
        md.ino()
    )))
}

fn append_file(p: &Path) -> Result<File, String> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .map_err(|e| format!("{}: {e}", p.display()))
}

fn wine_command(program: &Path, args: &[String], env: &EnvList, cwd: &Path) -> Command {
    let mut c = Command::new(program);
    c.args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .current_dir(cwd)
        .stdin(Stdio::null())
        .process_group(0);
    c
}

/// `wineserver -k` with the plan env, bounded.
pub fn kill_server(env: &EnvList, cwd: &Path) {
    let Some(ws) = envfile::get(env, "WINESERVER") else {
        return;
    };
    if let Ok(mut c) = wine_command(Path::new(ws), &["-k".into()], env, cwd)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        && wait_until(&mut c, Instant::now() + Duration::from_secs(15)).is_none()
    {
        kill_group(c.id());
        let _ = c.wait();
    }
}

/// Splits `key=value` output of the test apps (`[a-z0-9_]+=…`).
fn app_kv(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once('=')?;
    let ok = !k.is_empty()
        && k.len() <= 40
        && k.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    ok.then_some((k, v))
}

fn stdout_reader(
    pipe: std::process::ChildStdout,
    log: File,
    t0: Instant,
    shared: Arc<Mutex<Shared>>,
    done: mpsc::Sender<()>,
) {
    let mut log = log;
    for line in BufReader::new(pipe).lines() {
        let Ok(line) = line else { break };
        let line = line.trim_end_matches('\r').to_string();
        let t = ms(t0.elapsed());
        let _ = writeln!(log, "[{t:>7}] {line}");
        let mut s = shared.lock().unwrap_or_else(|p| p.into_inner());
        if line.starts_with("PASS ") || line.starts_with("FAIL ") {
            s.verdict_line = Some(line.clone());
            s.verdict_ms = Some(t);
        } else if line.starts_with("WARN ") {
            s.warn_line = Some(line.clone());
        } else if let Some((k, v)) = app_kv(&line) {
            s.app.set(k, v);
        }
    }
    let _ = done.send(());
}

#[allow(clippy::too_many_arguments)]
fn ls_watcher(
    bundle_id: String,
    shim_pid: u32,
    t0: Instant,
    tail: Duration,
    kick: bool,
    out: PathBuf,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
) -> LsResult {
    let mut r = LsResult::default();
    let mut last_front = Instant::now() - Duration::from_secs(1);
    let mut next_kick: Vec<Duration> = Vec::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let exited_at = shared.lock().unwrap_or_else(|p| p.into_inner()).exited_at;
        let asn = lsapp::find_bundle(&bundle_id);
        match (&asn, r.seen_ms) {
            (Some(a), None) => {
                r.seen_ms = Some(ms(t0.elapsed()));
                if let Some((raw, info)) = lsapp::info(a) {
                    let _ = fs::write(out.join("lsappinfo.txt"), raw);
                    r.info = Some(info);
                }
                if kick {
                    let seen = t0.elapsed();
                    next_kick = vec![
                        seen + Duration::from_millis(400),
                        seen + Duration::from_millis(1400),
                    ];
                }
            }
            (None, Some(_)) if exited_at.is_some() => {
                if let Some(e) = exited_at {
                    r.gone_after_exit_ms = Some(ms(e.elapsed()));
                }
                break;
            }
            _ => {}
        }
        if exited_at.is_none() && r.seen_ms.is_some() {
            // Activate only a running instance: `open -b` on a stopped shim would launch the loader.
            if let Some(&k) = next_kick.first()
                && t0.elapsed() >= k
                && asn.is_some()
            {
                next_kick.remove(0);
                let _ = proc::capture(
                    "/usr/bin/open",
                    &["-b".into(), bundle_id.clone()],
                    Duration::from_secs(10),
                );
                r.kicks += 1;
            }
            if last_front.elapsed() >= Duration::from_millis(500) {
                last_front = Instant::now();
                r.front_samples += 1;
                if lsapp::front_pid() == Some(shim_pid) {
                    r.front_hits += 1;
                    r.first_front_ms.get_or_insert(ms(t0.elapsed()));
                }
            }
        }
        if let Some(e) = exited_at
            && e.elapsed() >= tail
        {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    r
}

pub fn run(o: &RunOpts) -> Result<Kv, String> {
    let env = envfile::parse(
        &fs::read_to_string(&o.env_file).map_err(|e| format!("{}: {e}", o.env_file.display()))?,
    )?;
    if !o.program.is_absolute() || !o.program.exists() {
        return Err(format!(
            "program must be an existing absolute path: {}",
            o.program.display()
        ));
    }
    envfile::sip_guard(&o.program, &env)?;
    fs::create_dir_all(&o.out).map_err(|e| format!("{}: {e}", o.out.display()))?;
    fs::write(o.out.join("env.redacted"), envfile::redacted(&env)).map_err(|e| e.to_string())?;

    let mut kv = Kv::new();
    kv.set("program", o.program.to_string_lossy());
    kv.set("args", o.args.join(" "));
    kv.set("deadline_s", o.deadline.as_secs().to_string());

    // 1. Explicit server start (§7.2): its pid, stderr and exit time are ours.
    let mut server: Option<Child> = None;
    if let Some(linger) = o.server_linger {
        let ws = envfile::get(&env, "WINESERVER").ok_or("env file lacks WINESERVER")?;
        let pfx = envfile::get(&env, "WINEPREFIX").ok_or("env file lacks WINEPREFIX")?;
        envfile::sip_guard(Path::new(ws), &env)?;
        let sock = server_socket(Path::new(pfx))?;
        let log = append_file(&o.out.join("wineserver.log"))?;
        let log2 = log.try_clone().map_err(|e| e.to_string())?;
        let ts = Instant::now();
        let mut child = wine_command(
            Path::new(ws),
            &["-f".into(), format!("-p{linger}")],
            &env,
            &o.cwd,
        )
        .stdout(log)
        .stderr(log2)
        .spawn()
        .map_err(|e| format!("spawn wineserver: {e}"))?;
        kv.set("server_pid", child.id().to_string());
        kv.set("server_linger_s", linger.to_string());
        let ready_by = ts + Duration::from_secs(10);
        loop {
            if sock.exists() {
                kv.set("server_ready_ms", ms(ts.elapsed()).to_string());
                break;
            }
            if let Ok(Some(st)) = child.try_wait() {
                kv.set("server_exit_early", format!("{st}"));
                break;
            }
            if Instant::now() >= ready_by {
                kv.set("server_ready_ms", "");
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        server = Some(child);
    }

    // 2. The DirectShim spawn (§7.4 step 5).
    let stderr = append_file(&o.out.join("wine.log"))?;
    let stdout_log = append_file(&o.out.join("stdout.log"))?;
    kv.set("spawn_unix_ms", unix_ms().to_string());
    let t0 = Instant::now();
    let mut child = wine_command(&o.program, &o.args, &env, &o.cwd)
        .stdout(Stdio::piped())
        .stderr(stderr)
        .spawn()
        .map_err(|e| format!("spawn {}: {e}", o.program.display()))?;
    let pid = child.id();
    kv.set("shim_pid", pid.to_string());

    let shared = Arc::new(Mutex::new(Shared::default()));
    let (done_tx, done_rx) = mpsc::channel();
    if let Some(pipe) = child.stdout.take() {
        let sh = shared.clone();
        thread::spawn(move || stdout_reader(pipe, stdout_log, t0, sh, done_tx));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let ls = o.bundle_id.clone().map(|bid| {
        let (sh, st, out, tail, kick) =
            (shared.clone(), stop.clone(), o.out.clone(), o.tail, o.kick);
        thread::spawn(move || ls_watcher(bid, pid, t0, tail, kick, out, sh, st))
    });

    // 3. Wait under the hard deadline.
    let status = match wait_until(&mut child, t0 + o.deadline) {
        Some(st) => {
            kv.set("deadline_hit", "0");
            Some(st)
        }
        None => {
            kv.set("deadline_hit", "1");
            kill_group(pid);
            child.wait().ok()
        }
    };
    let exited = Instant::now();
    let exit_ms = ms(exited.duration_since(t0));
    shared.lock().unwrap_or_else(|p| p.into_inner()).exited_at = Some(exited);
    kv.set("exit_ms", exit_ms.to_string());
    let (code, sig) = status.as_ref().map(exit_parts).unwrap_or((None, None));
    kv.set("exit_code", code.map(|c| c.to_string()).unwrap_or_default());
    kv.set(
        "exit_signal",
        sig.map(|s| s.to_string()).unwrap_or_default(),
    );

    // Helpers may hold the stdout pipe open; give the reader a bounded time to see EOF.
    let _ = done_rx.recv_timeout(Duration::from_secs(3));

    // 4. The server: linger, then forced (§7.5 drain).
    if let Some(mut srv) = server {
        let linger = o.server_linger.unwrap_or(3) as u64;
        let by = exited + Duration::from_secs(linger + 7);
        match wait_until(&mut srv, by) {
            Some(_) => {
                kv.set(
                    "server_gone_after_exit_ms",
                    ms(exited.elapsed()).to_string(),
                );
                kv.set("server_killed", "0");
            }
            None => {
                kill_server(&env, &o.cwd);
                if wait_until(&mut srv, Instant::now() + Duration::from_secs(5)).is_none() {
                    kill_group(srv.id());
                    let _ = srv.wait();
                }
                kv.set("server_gone_after_exit_ms", "");
                kv.set("server_killed", "1");
            }
        }
        let wslog = fs::read_to_string(o.out.join("wineserver.log")).unwrap_or_default();
        kv.set(
            "msync_banner",
            if wslog.contains("msync: up and running") {
                "1"
            } else {
                "0"
            },
        );
    }

    let lsr = match ls {
        Some(h) => {
            let r = h.join().unwrap_or_default();
            stop.store(true, Ordering::Relaxed);
            Some(r)
        }
        None => None,
    };

    let s = shared.lock().unwrap_or_else(|p| p.into_inner());
    kv.set("verdict_line", s.verdict_line.clone().unwrap_or_default());
    kv.set(
        "verdict_ms",
        s.verdict_ms.map(|v| v.to_string()).unwrap_or_default(),
    );
    kv.set("warn_line", s.warn_line.clone().unwrap_or_default());
    kv.set(
        "linger_ms",
        s.verdict_ms
            .map(|v| exit_ms.saturating_sub(v).to_string())
            .unwrap_or_default(),
    );
    for (k, v) in s.app.iter() {
        kv.set(&format!("app.{k}"), v);
    }
    drop(s);

    if let Some(r) = lsr {
        let opt = |x: Option<u64>| x.map(|v| v.to_string()).unwrap_or_default();
        kv.set("ls_seen_ms", opt(r.seen_ms));
        let i = r.info.unwrap_or_default();
        kv.set("ls_name", &i.name);
        kv.set("ls_bundle_id", i.bundle_id.clone().unwrap_or_default());
        kv.set("ls_bundle_path", i.bundle_path.clone().unwrap_or_default());
        kv.set("ls_exec_path", i.exec_path.clone().unwrap_or_default());
        kv.set("ls_type", i.app_type.clone().unwrap_or_default());
        kv.set("ls_pid", i.pid.map(|p| p.to_string()).unwrap_or_default());
        kv.set("ls_pid_match", if i.pid == Some(pid) { "1" } else { "0" });
        kv.set("ls_gone_after_exit_ms", opt(r.gone_after_exit_ms));
        kv.set("front_samples", r.front_samples.to_string());
        kv.set("front_hits", r.front_hits.to_string());
        kv.set("first_front_ms", opt(r.first_front_ms));
        kv.set("kicks", r.kicks.to_string());
        let focus = if o.screen_locked {
            "locked"
        } else if r.front_hits > 0 {
            "frontmost"
        } else {
            "user-active-elsewhere"
        };
        kv.set("focus", focus);
    }
    kv.set("kick", if o.kick { "1" } else { "0" });
    fs::write(o.out.join("run.kv"), kv.render()).map_err(|e| e.to_string())?;
    Ok(kv)
}

/// `r1 exec`: one Wine command with exactly the plan env and a deadline. Returns the exit code
/// (124 on deadline, like timeout(1)).
pub fn exec(
    env_file: &Path,
    cwd: &Path,
    deadline: Duration,
    log: Option<&Path>,
    program: &Path,
    args: &[String],
) -> Result<(i32, u64), String> {
    let env = envfile::parse(
        &fs::read_to_string(env_file).map_err(|e| format!("{}: {e}", env_file.display()))?,
    )?;
    envfile::sip_guard(program, &env)?;
    let mut cmd = wine_command(program, args, &env, cwd);
    if let Some(l) = log {
        let f = append_file(l)?;
        let f2 = f.try_clone().map_err(|e| e.to_string())?;
        cmd.stdout(f).stderr(f2);
    }
    let t0 = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("spawn {}: {e}", program.display()))?;
    let rc = match wait_until(&mut child, t0 + deadline) {
        Some(st) => {
            let (c, s) = exit_parts(&st);
            c.unwrap_or(128 + s.unwrap_or(0))
        }
        None => {
            kill_group(child.id());
            let _ = child.wait();
            124
        }
    };
    Ok((rc, ms(t0.elapsed())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("r1-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A fake "game": a script outside SIP paths so the guard does not apply (no DYLD_* anyway).
    fn fake_game(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("fakegame");
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perm = fs::metadata(&p).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
        fs::set_permissions(&p, perm).unwrap();
        p
    }

    fn opts(dir: &Path, program: PathBuf, deadline_ms: u64) -> RunOpts {
        let envf = dir.join("plan.env");
        fs::write(
            &envf,
            format!(
                "PATH=/usr/bin:/bin\nWINEPREFIX={}\nR1_MARK=yes\n",
                dir.display()
            ),
        )
        .unwrap();
        RunOpts {
            env_file: envf,
            out: dir.join("out"),
            cwd: dir.to_path_buf(),
            bundle_id: None,
            server_linger: None,
            deadline: Duration::from_millis(deadline_ms),
            tail: Duration::from_secs(1),
            kick: false,
            screen_locked: false,
            program,
            args: vec![],
        }
    }

    #[test]
    fn records_verdict_linger_and_app_keys() {
        let d = scratch("linger");
        let g = fake_game(
            &d,
            "echo api=d3d11\necho feature_level=11_1\necho \"PASS d3d11\"\nsleep 0.5\nexit 0",
        );
        let kv = run(&opts(&d, g, 10_000)).unwrap();
        assert_eq!(kv.get("verdict_line"), Some("PASS d3d11"));
        assert_eq!(kv.get("app.feature_level"), Some("11_1"));
        assert_eq!(kv.get("exit_code"), Some("0"));
        assert_eq!(kv.get("deadline_hit"), Some("0"));
        let linger = kv.get_u64("linger_ms").unwrap();
        assert!((400..3000).contains(&linger), "linger {linger}");
        // run.kv on disk equals the returned record; the env reached the child exactly.
        let disk = Kv::parse(&fs::read_to_string(d.join("out/run.kv")).unwrap());
        assert_eq!(disk, kv);
        assert!(
            fs::read_to_string(d.join("out/env.redacted"))
                .unwrap()
                .contains("R1_MARK=yes")
        );
        assert!(
            fs::read_to_string(d.join("out/stdout.log"))
                .unwrap()
                .contains("] PASS d3d11")
        );
    }

    #[test]
    fn env_is_exactly_the_plan() {
        let d = scratch("env");
        let g = fake_game(
            &d,
            "/usr/bin/env > \"$WINEPREFIX/seen.env\"; echo 'PASS env'",
        );
        run(&opts(&d, g, 10_000)).unwrap();
        let seen = fs::read_to_string(d.join("seen.env")).unwrap();
        assert!(seen.contains("R1_MARK=yes"));
        assert!(!seen.contains("HOME="), "caller env leaked: {seen}");
    }

    #[test]
    fn deadline_kills_the_process_group() {
        let d = scratch("deadline");
        let g = fake_game(&d, "sleep 30 &\nsleep 30");
        let t = Instant::now();
        let kv = run(&opts(&d, g, 500)).unwrap();
        assert!(t.elapsed() < Duration::from_secs(8));
        assert_eq!(kv.get("deadline_hit"), Some("1"));
        assert_eq!(kv.get("exit_signal"), Some("9"));
        assert_eq!(kv.get("verdict_line"), Some(""));
        assert_eq!(kv.get("linger_ms"), Some(""));
        let pid = kv.get("shim_pid").unwrap().to_string();
        thread::sleep(Duration::from_millis(100));
        let left = proc::capture(
            "/usr/bin/pgrep",
            &["-g".into(), pid],
            Duration::from_secs(5),
        )
        .unwrap_or_default();
        assert!(left.trim().is_empty(), "left: {left}");
    }

    #[test]
    fn exec_returns_code_and_enforces_deadline() {
        let d = scratch("exec");
        let envf = d.join("plan.env");
        fs::write(&envf, "PATH=/usr/bin:/bin\n").unwrap();
        let ok = fake_game(&d, "exit 7");
        assert_eq!(
            exec(&envf, &d, Duration::from_secs(5), None, &ok, &[])
                .unwrap()
                .0,
            7
        );
        let slow = fake_game(&d, "sleep 30");
        let (rc, el) = exec(&envf, &d, Duration::from_millis(300), None, &slow, &[]).unwrap();
        assert_eq!(rc, 124);
        assert!(el < 5000);
    }

    #[test]
    fn sip_guard_applies_to_run() {
        let d = scratch("sip");
        let mut o = opts(&d, PathBuf::from("/bin/echo"), 1000);
        fs::write(&o.env_file, "DYLD_FALLBACK_LIBRARY_PATH=/x\n").unwrap();
        o.args = vec!["x".into()];
        assert!(run(&o).unwrap_err().contains("SIP"));
    }

    #[test]
    fn socket_path_shape() {
        let d = scratch("sock");
        let s = server_socket(&d).unwrap().to_string_lossy().to_string();
        assert!(s.starts_with("/tmp/.wine-"), "{s}");
        assert!(s.ends_with("/socket"));
        assert!(s.contains("/server-"));
    }

    #[test]
    fn app_kv_filter() {
        assert_eq!(app_kv("fps=120.5"), Some(("fps", "120.5")));
        assert_eq!(app_kv("Some text = x"), None);
        assert_eq!(app_kv("metal-HUD: 1,2"), None);
    }
}
