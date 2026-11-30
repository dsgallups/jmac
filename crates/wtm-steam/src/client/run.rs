//! One bounded run of `steam.exe`: spawn it through `PrefixProcesses::spawn` (class `Steam`),
//! then watch Steam's own logs, our log of its Wine output and the registry until the goal, a
//! failure signature, the client's exit, the budget, or cancellation. The caller stops the
//! prefix afterwards; a run never leaves the client running on its own except when it reached
//! `Ready` and the caller keeps it.
//!
//! Valve's login window does not by itself mean the user must sign in: the current client shows
//! it while a remembered login logs on (2026-11-28, the dev prefix: the window at 14:32:22,
//! `[Logged On` at 14:32:23), and never writes it hidden again. Such a login can take 20 s and
//! more behind the window (2026-11-22: 21-22 s from the window to `[Logged On`, 20 s of it
//! waiting for the network). So a run keeps asking the registry while the window is up, and the
//! window waits for the user only once it stays up without a logon ([`waits_for_user`]): the
//! client says it waits for credentials (a signed-out client: at once), its login said it was on
//! its way and `ClientTimings::login_progress` ran out, or it said neither and
//! `ClientTimings::auto_login` ran out. The run's budget bounds every one of these waits.

use super::{ClientPrefix, ClientTimings, SteamClient, stamp};
use crate::health::{self, LineTail, RunSignals, SteamFiles, registry};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use wtm_model::{
    CoreError, DosPath, EnvSet, EnvSource, Hive, JobCx, LaunchModel, Linger, Millis, ProcClass,
    ProcessSpec, Program, Qos, ReadyProbe, RegCmd, RegData, RegOp, STEAM_EXE_DOS, SessionIo,
    SignatureId, UnixPath, WEBHELPER_IN_PROCESS_GPU, WineTool,
};

/// What a run waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Goal {
    /// Provisioning: Valve's login window waiting for the user (plus a grace for
    /// `steamui_login.txt`), or a client that is already logged on (a remembered login, which
    /// may show the window for a moment).
    LoginWindow,
    /// A start: `ActiveUser != 0`. A login window that waits for the user ([`waits_for_user`])
    /// ends the run unless the user is to log in.
    Ready { wait_for_login: bool },
}

/// How long a login window that says it waits for credentials stays up before the run ends with
/// it (`steamui_login.txt` has the client version by then).
const CREDENTIALS_SETTLE: Duration = Duration::from_millis(500);

/// Whether a login window that has been up for `up`, with no logon logged after it, waits for
/// the user. Its last login step decides (`steamui_login.txt`, `health::login_in_progress`):
/// a login on its way (waiting for the network, the server or the library: a remembered login)
/// has `login_progress` to log on; otherwise a client that says it waits for credentials (a
/// signed-out client, or a remembered login that failed) waits for the user once
/// [`CREDENTIALS_SETTLE`] is up, and a window with no login step after it once `auto_login` is.
fn waits_for_user(up: Duration, s: &RunSignals, t: &ClientTimings) -> bool {
    if s.login_in_progress {
        up >= t.login_progress
    } else if s.waiting_for_credentials {
        up >= CREDENTIALS_SETTLE
    } else {
        up >= t.auto_login
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RunEnd {
    LoginWindow,
    Ready,
    /// The "wineserver died" signature (§7.6, CCR-0R.4-2).
    ServerDied(SignatureId),
    /// A broken-client signature (`killing unresponsive browser`, §7.6).
    Broken(SignatureId),
    /// The webhelper runs without `--in-process-gpu`, so Valve's window is black (§9.6). Names
    /// its exe. No restart: the client would come up the same.
    SwitchMissing(String),
    /// The client and its wineserver went away before the goal.
    Exited,
    TimedOut,
    Cancelled,
}

/// The reason recorded for a run that ended because the client and its wineserver were gone
/// before the goal. Under `WINEDEBUG=-all` (the prefix default, §11.3) a dead wineserver leaves no
/// `err:sync` line in the client's output, so a vanished server counts as a crash too.
pub(crate) const EXITED: &str = "client-exited";

/// The reason recorded for [`RunEnd::SwitchMissing`].
pub(crate) const NO_SWITCH: &str = "webhelper-without-in-process-gpu";

/// What the live webhelpers say about the switch (§9.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Switch {
    /// This probe cannot see processes.
    Blind,
    /// No browser process yet.
    NotYet,
    Present,
    /// Names the exe. Never the arguments: they carry the account's id.
    Missing(String),
}

impl Switch {
    /// The verdict on the live command lines: the browser process (no `--type=`) is the one the
    /// GPU thread must run in. `-cef-in-process-gpu` and the like do not count: only the exact
    /// switch, which is what Chromium reads.
    pub(crate) fn of(lines: &[String]) -> Switch {
        let mut verdict = Switch::NotYet;
        for line in lines {
            if line.split(' ').any(|a| a.starts_with("--type=")) {
                continue;
            }
            if !line.split(' ').any(|a| a == WEBHELPER_IN_PROCESS_GPU) {
                let lower = line.to_ascii_lowercase();
                let end = wtm_sys::procinfo::exe_end(&lower).unwrap_or(line.len());
                return Switch::Missing(line[..end].to_owned());
            }
            verdict = Switch::Present;
        }
        verdict
    }
}

async fn read_switch(host: &SteamClient, pfx: &std::path::Path) -> Switch {
    let (probe, pfx) = (host.deps().probe.clone(), pfx.to_path_buf());
    match tokio::task::spawn_blocking(move || probe.webhelpers(&pfx)).await {
        Ok(Some(lines)) => Switch::of(&lines),
        Ok(None) | Err(_) => Switch::Blind,
    }
}

/// A run that reached its goal before anyone looked: a logged-on client can be ready before its
/// webhelper is up. Waits a bounded while for one, since a start must not hand over a client
/// whose window would be black.
async fn settle_switch(
    host: &SteamClient,
    pfx: &std::path::Path,
    end: RunEnd,
    cx: &JobCx,
) -> RunEnd {
    let t = &host.deps().timings;
    let t0 = Instant::now();
    loop {
        match read_switch(host, pfx).await {
            Switch::Missing(exe) => return RunEnd::SwitchMissing(exe),
            Switch::Present | Switch::Blind => return end,
            Switch::NotYet if t0.elapsed() >= t.webhelper => {
                tracing::warn!("no steamwebhelper.exe to check for the switch");
                return end;
            }
            Switch::NotYet => {}
        }
        tokio::select! {
            () = cx.cancel.cancelled() => return RunEnd::Cancelled,
            () = tokio::time::sleep(t.poll) => {}
        }
    }
}

impl RunEnd {
    /// A failure that earns the one automatic restart (§7.6), with the reason to record.
    pub(crate) fn failure(&self) -> Option<String> {
        match self {
            RunEnd::ServerDied(s) | RunEnd::Broken(s) => Some(s.as_str().to_owned()),
            RunEnd::Exited => Some(EXITED.to_owned()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RunResult {
    pub end: RunEnd,
    pub log: PathBuf,
}

fn unix(p: PathBuf) -> Result<UnixPath, CoreError> {
    UnixPath::new(p).map_err(|e| CoreError::internal(e.to_string()))
}

/// `reg query HKCU\Software\Valve\Steam\ActiveProcess /v ActiveUser` while the server runs,
/// bounded by `tool`. `Ok(None)` when the value is not there yet.
pub(crate) async fn query_active_user(
    host: &SteamClient,
    cp: &ClientPrefix,
) -> Result<Option<u32>, CoreError> {
    query_active_process(host, cp, "ActiveUser", host.deps().timings.tool).await
}

/// `reg query HKCU\Software\Valve\Steam\ActiveProcess /v <name>` (a dword) while the server
/// runs, bounded by `bound`; `Ok(None)` when the value is not there (yet) or the query ran out of
/// time.
pub(crate) async fn query_active_process(
    host: &SteamClient,
    cp: &ClientPrefix,
    name: &str,
    bound: Duration,
) -> Result<Option<u32>, CoreError> {
    let d = host.deps();
    let handle = d.procs.attach(&cp.prefix, &cp.runtime).await?;
    let out = d
        .procs
        .run_tool(
            &handle,
            WineTool::Reg(RegCmd::Query {
                hive: Hive::User,
                key: registry::ACTIVE_PROCESS_KEY.into(),
                value: Some(name.into()),
            }),
            bound,
        )
        .await?;
    if out.timed_out {
        return Ok(None);
    }
    let text = health::read_lossy(out.log.as_path()).unwrap_or_default();
    Ok(registry::reg_query_dword(&text, name))
}

/// `fut`, unless `cx` is cancelled first (`None`). A start asks the registry with tool runs bounded
/// by `tool` (30 s), which do not watch the cancel; without this a cancel would wait for a hung
/// one, and the app's quit, which cancels its own client starts and waits a bounded while for them
/// to stop their client (decision 25 (b), finding 24), would end first. The tool run that is
/// dropped ends at its own bound, or with the prefix when the caller stops it.
pub(crate) async fn unless_cancelled<T>(
    cx: &JobCx,
    fut: impl std::future::Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        () = cx.cancel.cancelled() => None,
        v = fut => Some(v),
    }
}

/// `reg add HKCU\Software\Valve\Steam\ActiveProcess /v ActiveUser /t REG_DWORD /d 0 /f`, before a
/// client starts in a prefix no server served: nobody is logged on there, and a value an unclean
/// exit left behind would pass the readiness gate before this run's client logs on (C2 of
/// 2026-11-21). Best effort: a failure is logged and the run goes on as before. The value read
/// is never logged.
async fn clear_active_user(host: &SteamClient, handle: &wtm_model::PrefixHandle) {
    let d = host.deps();
    let tool = WineTool::Reg(RegCmd::Add {
        op: RegOp {
            hive: Hive::User,
            key: registry::ACTIVE_PROCESS_KEY.into(),
            value: "ActiveUser".into(),
            data: Some(RegData::Dword(0)),
        },
    });
    match d.procs.run_tool(handle, tool, d.timings.tool).await {
        Ok(out) if !out.timed_out && out.code == 0 => {}
        Ok(out) => tracing::warn!(
            code = out.code,
            timed_out = out.timed_out,
            "ActiveProcess\\ActiveUser was not cleared"
        ),
        Err(e) => tracing::warn!(error = %e, "ActiveProcess\\ActiveUser was not cleared"),
    }
}

/// `steam.exe <args>` (the alias, §9.6), started in the Steam folder on `C:`
/// (`drive_c/Program Files (x86)/Steam`): a working directory Wine maps to a DOS drive in a
/// Scoped Steam prefix too, which has no `z:` (contract-changes "M3 overnight: small" item 5).
pub(crate) fn client_program(files: &SteamFiles, args: &[String]) -> Result<Program, CoreError> {
    Ok(Program {
        exe: DosPath::new(STEAM_EXE_DOS).map_err(|e| CoreError::internal(e.to_string()))?,
        args: args.to_vec(),
        cwd: Some(unix(files.dir().to_path_buf())?),
    })
}

/// Starts `steam.exe <args>` and watches it (see the module docs).
pub(crate) async fn run_client(
    host: &SteamClient,
    cp: &ClientPrefix,
    label: &str,
    args: &[String],
    goal: Goal,
    budget: Duration,
    cx: &JobCx,
) -> Result<RunResult, CoreError> {
    let d = host.deps();
    let t = &d.timings;
    let id = cp.prefix.meta.id.clone();
    let pfx = cp.prefix.pfx.as_path().to_path_buf();
    let files = SteamFiles::new(&pfx);
    let base = files.baseline();
    let logs = host.logs_dir();
    tokio::fs::create_dir_all(&logs)
        .await
        .map_err(|e| CoreError::internal(format!("mkdir {}: {e}", logs.display())))?;
    let log = logs.join(format!("{}-{label}.log", stamp()));
    let mut tail = LineTail::at_end(&log);
    files
        .ensure_alias()
        .map_err(|e| CoreError::internal(format!("{}: {e}", health::STEAM_ALIAS)))?;

    d.procs.attach(&cp.prefix, &cp.runtime).await?;
    // No server before this run: no client is logged on, whatever the registry still says.
    let cold = d.probe.server(&pfx).is_none();
    // The Steam prefix lingers 30 s while its client runs (§7.2).
    let handle = d.procs.ensure_server(&id, Linger::WARM).await?;
    if cold {
        // A cancel ends the wait; the check below then ends the run.
        let _ = unless_cancelled(cx, clear_active_user(host, &handle)).await;
    }
    if cx.cancel.is_cancelled() {
        // Nothing spawned yet: the caller's stop ends the server this run started.
        return Ok(RunResult {
            end: RunEnd::Cancelled,
            log,
        });
    }
    let mut extra = EnvSet::new();
    for (k, v) in &d.catalog.env {
        extra
            .set(k.clone(), v.clone(), EnvSource::Steam)
            .map_err(|e| CoreError::internal(e.to_string()))?;
    }
    let spec = ProcessSpec {
        prefix: id.clone(),
        program: client_program(&files, args)?,
        extra_env: extra,
        launch_model: LaunchModel::Plain,
        class: ProcClass::Steam,
        qos: Qos::UserInitiated,
        log: unix(log.clone())?,
        ready: ReadyProbe::None,
        ready_deadline: Millis::from_secs(30),
    };
    let io = SessionIo {
        dir: unix(logs.clone())?,
        events: cx.events.clone(),
        cancel: cx.cancel.child_token(),
    };
    let t0 = Instant::now();
    d.procs.spawn(spec, &io).await?;
    let sigs = &d.catalog.signatures;
    // Since when Valve's login window has been up with no logon logged after it.
    let mut login_up: Option<Instant> = None;
    let mut next_reg = Instant::now() + t.reg_poll;
    let mut next_switch = Instant::now() + t.reg_poll;
    let mut switch_checked = false;
    let mut gone_since: Option<Instant> = None;
    let end = loop {
        let chunk = tail.next_chunk();
        if let Some(sig) = sigs.server_died_in(&chunk) {
            break RunEnd::ServerDied(sig);
        }
        let s = files.signals(&base, sigs);
        if let Some(sig) = s.broken {
            break RunEnd::Broken(sig);
        }
        // Once per run, on the first webhelper: nothing else fails if the switch stops arriving.
        if !switch_checked && Instant::now() >= next_switch {
            next_switch = Instant::now() + t.reg_poll;
            match read_switch(host, &pfx).await {
                Switch::Missing(exe) => break RunEnd::SwitchMissing(exe),
                Switch::Present | Switch::Blind => switch_checked = true,
                Switch::NotYet => {}
            }
        }
        // A window that goes (hidden, or a logon logged after it) starts this over: a
        // bootstrapper restart brings the next client's window up hidden first.
        if s.login_window {
            login_up.get_or_insert_with(Instant::now);
        } else {
            login_up = None;
        }
        let waits = login_up.is_some_and(|up| waits_for_user(up.elapsed(), &s, t));
        let server_up = d.probe.server(&pfx).is_some();
        // Readiness: the registry, asked while the server is up, the login window or not (a
        // remembered login logs on behind it). Provisioning asks only once the client UI is up
        // (`Client version:` written): the bootstrap is left alone until then.
        let wants_ready = match goal {
            Goal::Ready { .. } => true,
            Goal::LoginWindow => s.client_version.is_some(),
        };
        if wants_ready && server_up && Instant::now() >= next_reg {
            next_reg = Instant::now() + t.reg_poll;
            match unless_cancelled(cx, query_active_user(host, cp)).await {
                None => break RunEnd::Cancelled,
                Some(Ok(Some(user))) if user != 0 => break RunEnd::Ready,
                Some(_) => {}
            }
        }
        match goal {
            Goal::LoginWindow => {
                // With the client version in `steamui_login.txt`, or its grace run out.
                if let Some(up) = login_up
                    && waits
                    && (s.client_version.is_some() || up.elapsed() >= t.login_grace)
                {
                    break RunEnd::LoginWindow;
                }
            }
            Goal::Ready { wait_for_login } => {
                if waits && !wait_for_login {
                    break RunEnd::LoginWindow;
                }
                if wait_for_login {
                    // The window stays up for the user: another show raises it meanwhile
                    // instead of waiting for this run's call (`super::start_lock`).
                    super::start_lock(&pfx).set_window_waits(waits);
                }
            }
        }
        // The client is gone when its prefix has had no wineserver for a while (the bootstrapper
        // restarts itself between stages, so a single gap is not an exit).
        if server_up {
            gone_since = None;
        } else if t0.elapsed() > Duration::from_secs(5) {
            let g = *gone_since.get_or_insert_with(Instant::now);
            if g.elapsed() >= Duration::from_secs(3) {
                break RunEnd::Exited;
            }
        }
        if t0.elapsed() >= budget {
            break RunEnd::TimedOut;
        }
        tokio::select! {
            () = cx.cancel.cancelled() => break RunEnd::Cancelled,
            () = tokio::time::sleep(t.poll) => {}
        }
    };
    let end = match end {
        RunEnd::LoginWindow | RunEnd::Ready if !switch_checked => {
            settle_switch(host, &pfx, end, cx).await
        }
        other => other,
    };
    Ok(RunResult { end, log })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// The host directory a prefix's `<letter>:` link leads to.
    fn drive(pfx: &Path, letter: &str) -> PathBuf {
        let link = pfx.join("dosdevices").join(letter);
        let to = std::fs::read_link(&link).unwrap();
        std::fs::canonicalize(pfx.join("dosdevices").join(to)).unwrap()
    }

    /// A login window waits for the user when the client says it waits for credentials (after a
    /// short settle), once a login on its way had `login_progress` to log on, or once a window
    /// with no login step had the whole `auto_login` grace.
    #[test]
    fn client_run_a_login_window_waits_for_the_user_only_once_it_stays_up() {
        let t = ClientTimings::default();
        assert_eq!(t.auto_login, super::super::AUTO_LOGIN_GRACE);
        assert_eq!(t.login_progress, super::super::LOGIN_PROGRESS_LIMIT);
        assert!(
            t.login_progress > t.ready,
            "a start's budget ends a login on its way first"
        );
        let auto = RunSignals {
            login_window: true,
            ..RunSignals::default()
        };
        let signed_out = RunSignals {
            waiting_for_credentials: true,
            ..auto.clone()
        };
        let on_its_way = RunSignals {
            login_in_progress: true,
            ..auto.clone()
        };
        let ms = Duration::from_millis;
        let s = Duration::from_secs;
        assert!(!waits_for_user(ms(0), &signed_out, &t));
        assert!(waits_for_user(CREDENTIALS_SETTLE, &signed_out, &t));
        assert!(
            !waits_for_user(ms(1200), &auto, &t),
            "the window of an auto-login"
        );
        assert!(!waits_for_user(t.auto_login - ms(1), &auto, &t));
        assert!(waits_for_user(t.auto_login, &auto, &t));
        // 2026-11-22 in the dev prefix: 21-22 s from the window to `[Logged On`, 20 s of it
        // waiting for the network.
        assert!(
            !waits_for_user(s(22), &on_its_way, &t),
            "a slow remembered login"
        );
        assert!(!waits_for_user(t.login_progress - ms(1), &on_its_way, &t));
        assert!(waits_for_user(t.login_progress, &on_its_way, &t));
        // A login on its way after the user signed in at the window (credentials earlier).
        let signed_in = RunSignals {
            waiting_for_credentials: true,
            ..on_its_way.clone()
        };
        assert!(!waits_for_user(s(22), &signed_in, &t));
    }

    /// fix/m3-small item 5, a regression guard (`client_program` was pulled out of `run_client`
    /// unchanged): the client's spawn spec starts it inside a mapped drive, the Steam folder on
    /// `C:`, which a Scoped Steam prefix (no `z:`) maps too; Wine then never prints "could not
    /// open working directory" for it.
    #[test]
    fn the_client_starts_in_its_folder_on_c() {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        let files = SteamFiles::new(&pfx);
        std::fs::create_dir_all(files.dir()).unwrap();
        std::fs::create_dir_all(pfx.join("dosdevices")).unwrap();
        std::os::unix::fs::symlink("../drive_c", pfx.join("dosdevices/c:")).unwrap();
        let p = client_program(&files, &["-silent".into()]).unwrap();
        assert_eq!(p.exe.as_str(), STEAM_EXE_DOS);
        assert_eq!(p.args, ["-silent"]);
        let cwd = std::fs::canonicalize(p.cwd.expect("a cwd").as_path()).unwrap();
        assert!(cwd.starts_with(drive(&pfx, "c:")), "{cwd:?}");
        assert!(cwd.ends_with("Program Files (x86)/Steam"), "{cwd:?}");
    }
}
