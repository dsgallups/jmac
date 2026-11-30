//! `frontmost-host`: the AppKit half of `wtm_testkit::frontmost` (ARCHITECTURE §19, R13, T5).
//!
//! Launched with `open` inside `frontmost-host.app`, it becomes a regular, frontmost app, starts
//! the case command, and when the trigger fires yields activation to the target app and asks it
//! to activate, §7.4 step 8, through the product's own wrappers (`wtm_sys::activation::yield_to`
//! then `activate`: `yieldActivationToApplication:` and `activateFromApplication:options:`; never
//! `open -b`), so R13 exercises the product's code (contract-changes "WP-1.4" item 3). It then
//! records whether the target became frontmost (`activation::frontmost_pid`), waits for the case
//! to exit (bounded by the deadline; the case's process group is killed at the deadline) and
//! writes the result file. Safe `objc2` bindings and `wtm-sys` only; no `unsafe`.
#![forbid(unsafe_code)]

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use wtm_model::FocusState;
use wtm_testkit::frontmost::{HostArgs, HostResult, Target, Trigger};

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSEventMask, NSRunningApplication,
};
use objc2_foundation::{NSDate, NSString};
use wtm_sys::activation;

/// How long the target has to become frontmost after the hand-off.
const ACTIVATION_WAIT: Duration = Duration::from_secs(5);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = match HostArgs::parse(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("frontmost-host: {e}");
            std::process::exit(2);
        }
    };
    let result = run(&args);
    let tmp = args.result.with_extension("tmp");
    let written =
        std::fs::write(&tmp, result.to_kv()).and_then(|()| std::fs::rename(&tmp, &args.result));
    if let Err(e) = written {
        eprintln!(
            "frontmost-host: cannot write {}: {e}",
            args.result.display()
        );
        std::process::exit(1);
    }
}

fn spawn_case(args: &HostArgs) -> std::io::Result<Child> {
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&args.case_log)?;
    let err = log.try_clone()?;
    let mut cmd = Command::new(&args.case[0]);
    cmd.args(&args.case[1..])
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err);
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd.spawn()
}

/// Delivers pending AppKit events for up to `slice` (a manual run loop on the main thread).
fn pump(app: &NSApplication, slice: Duration) {
    let mode = NSString::from_str("kCFRunLoopDefaultMode");
    let until = NSDate::dateWithTimeIntervalSinceNow(slice.as_secs_f64());
    while let Some(ev) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
        NSEventMask::Any,
        Some(&until),
        &mode,
        true,
    ) {
        app.sendEvent(&ev);
    }
    app.updateWindows();
}

/// The target's pid once it is a running application that has finished launching.
fn find_target(args: &HostArgs, case_pid: u32) -> Option<i32> {
    let pid = match &args.target {
        Target::CasePid => i32::try_from(case_pid).ok()?,
        Target::PidFile(p) => std::fs::read_to_string(p).ok()?.trim().parse().ok()?,
        Target::BundleId(b) => {
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(b))
                .iter()
                .next()?
                .processIdentifier()
        }
    };
    activation::is_running_app(pid).then_some(pid)
}

/// Writes `host_pid=`/`case_pid=` to `frontmost::pids_path`, so a launcher whose deadline passed
/// can end this app and its case (best effort; the result file stays the real output).
fn record_pids(args: &HostArgs, r: &HostResult) {
    let mut text = format!("host_pid={}\n", r.host_pid);
    if let Some(c) = r.case_pid {
        text.push_str(&format!("case_pid={c}\n"));
    }
    let _ = std::fs::write(wtm_testkit::frontmost::pids_path(&args.result), text);
}

fn kill_case(child: &mut Child) {
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;
    if let Ok(p) = i32::try_from(child.id()) {
        let _ = killpg(Pid::from_raw(p), Signal::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn run(args: &HostArgs) -> HostResult {
    let start = Instant::now();
    let mut r = HostResult {
        host_pid: std::process::id(),
        ..HostResult::default()
    };
    let Some(mtm) = MainThreadMarker::new() else {
        r.error = Some("not on the main thread".into());
        return r;
    };
    record_pids(args, &r);
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.finishLaunching();
    app.activate();
    pump(&app, Duration::from_millis(200));

    let mut child = match spawn_case(args) {
        Ok(c) => c,
        Err(e) => {
            r.error = Some(format!("cannot start the case: {e}"));
            return r;
        }
    };
    r.case_pid = Some(child.id());
    record_pids(args, &r);
    let mut yielded_at: Option<Instant> = None;
    loop {
        pump(&app, Duration::from_millis(50));
        if yielded_at.is_none() {
            let fired = match &args.trigger {
                Trigger::Launched => true,
                Trigger::File(p) => p.exists(),
                Trigger::Delay(d) => start.elapsed() >= *d,
            };
            if fired && let Some(target) = find_target(args, child.id()) {
                r.target_pid = Some(target);
                match activation::yield_to(mtm, target).and_then(|()| activation::activate(target))
                {
                    Ok(_) => {
                        r.yielded = true;
                        yielded_at = Some(Instant::now());
                    }
                    // It quit or is still launching: try again on the next turn.
                    Err(activation::ActivationError::NoTarget(_)) => {}
                    // Not a regular app after all: nothing to yield. Stop trying; the result
                    // says why.
                    Err(e) => {
                        r.error = Some(format!("hand-off to pid {target}: {e}"));
                        yielded_at = Some(Instant::now());
                    }
                }
            }
        } else if !r.activated
            && let (Some(t), Some(at)) = (r.target_pid, yielded_at)
        {
            if activation::frontmost_pid() == Some(t) {
                r.activated = true;
                r.focus = Some(FocusState::Frontmost);
            } else if at.elapsed() >= ACTIVATION_WAIT && r.focus.is_none() {
                r.focus = Some(if wtm_testkit::host::screen_locked().unwrap_or(true) {
                    FocusState::ScreenLocked
                } else {
                    FocusState::UserActiveElsewhere
                });
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                r.case_exit = Some(wtm_testkit::proc::exit_code(status));
                break;
            }
            Ok(None) => {}
            Err(e) => {
                r.error = Some(format!("wait for the case: {e}"));
                kill_case(&mut child);
                break;
            }
        }
        if start.elapsed() >= args.deadline {
            r.error = Some(format!(
                "deadline of {:?} passed; the case was killed",
                args.deadline
            ));
            kill_case(&mut child);
            break;
        }
    }
    if r.focus.is_none() {
        r.focus = Some(if wtm_testkit::host::screen_locked().unwrap_or(true) {
            FocusState::ScreenLocked
        } else if r.yielded {
            FocusState::UserActiveElsewhere
        } else {
            FocusState::Cli
        });
    }
    r.elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    r
}
