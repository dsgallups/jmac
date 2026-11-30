//! `handoff_probe`: the attended-lite check of `wtm_sys::activation` (MILESTONES WP-1.4 task 3,
//! ARCHITECTURE §7.4 step 8, R13). It takes focus, so it runs only in a window the user approved
//! (docs/ATTENDED_QUEUE.md), with the screen unlocked.
//!
//! ```sh
//! WTM_ATTENDED=1 cargo run -p wtm-sys --example handoff_probe
//! ```
//!
//! Attended run 1 (row 10) showed two things a probe must not do, and this one does neither:
//!
//! - **exec an Apple platform app's executable.** macOS killed Calculator, started that way by
//!   the probe, with SIGKILL "Code Signature Invalid" (most likely the launch constraints of
//!   platform apps, which want launchd as the parent [I]). The target is now started through
//!   LaunchServices.
//! - **expect a CLI-spawned process to become frontmost.** Activation is cooperative on macOS
//!   14+: a process that a terminal (or an agent) starts cannot take focus from the app in front.
//!   The probe now runs as its own small app bundle, launched with `open` like `frontmost-host`,
//!   and confirms it is frontmost before it calls `hand_off`; if it is not, `hand_off` is not
//!   called and the verdict is `INCONCLUSIVE`, never a `FAIL` of `hand_off`.
//!
//! **The CLI half** (no arguments): refuses without `WTM_ATTENDED=1` or on a locked screen (exit
//! 2, `focus=locked`); writes `handoff-probe-<pid>/wintomac-handoff-probe.app` next to its own
//! executable (a clone of it, `Info.plist`, ad hoc signature); runs
//! `open -n -W -a <bundle> --args --in-bundle <result> --hand-back <frontmost pid>` bounded by
//! [`RUN_DEADLINE`] (on a timeout it kills the bundle's process and its target by their recorded
//! pids); prints the bundle's `key=value` result; unregisters and deletes the bundle; and exits
//! with the verdict's code.
//!
//! **The app half** (`--in-bundle`), in order:
//!
//! 1. Becomes a regular (Dock) app and waits until it is frontmost (LaunchServices activated the
//!    launch; one cooperative `activate()` otherwise), the way the wintomac app is when the user
//!    clicks Play.
//! 2. Starts Calculator through LaunchServices (`NSWorkspace openApplicationAtURL:configuration:
//!    completionHandler:`, a new instance, `activates = NO`), takes its pid from the completion
//!    handler, and waits until it has finished launching. Calculator stays a harmless Cocoa
//!    target: no Wine, no GPU.
//! 3. Confirms it is still frontmost, then calls `activation::hand_off(calculator)` on the main
//!    thread (yield, then `activateFromApplication:options:`), never `open -b`, and waits until
//!    `frontmost_pid()` is Calculator.
//! 4. Ends its Calculator instance (`terminate`, then `forceTerminate`), and once it is in front
//!    again hands activation back to the app that was frontmost before (a second `hand_off`).
//!
//! Output keys: `frontmost_before=`, `probe_pid=`, `can_yield=`, `self_frontmost_ms=`,
//! `target_pid=` (or `target_error=`), `launched_via=launchservices`, `target_launched_ms=`,
//! `self_frontmost_at_handoff=`, `handoff=`, `target_frontmost_ms=`, `focus=`, `target_ended=`,
//! `handback=`, `handback_ms=`, `reason=` (not PASS), and `verdict=PASS|FAIL|INCONCLUSIVE`
//! (exit 0, 1, 3).

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSEventMask, NSRunningApplication, NSWorkspace,
    NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{NSDate, NSError, NSString};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wtm_model::Qos;
use wtm_sys::activation;

/// The probe bundle's identity.
const BUNDLE_ID: &str = "io.github.dsgallups.wintomac.handoff-probe";
const BUNDLE_NAME: &str = "wintomac-handoff-probe.app";
const EXECUTABLE: &str = "handoff_probe";
/// The target app, started through LaunchServices only.
const TARGET_ID: &str = "com.apple.calculator";
/// The app half's arguments.
const IN_BUNDLE: &str = "--in-bundle";
const HAND_BACK: &str = "--hand-back";
/// Each wait of the app half.
const WAIT: Duration = Duration::from_secs(10);
/// The whole bundle run (the app half's waits add up to well under this).
const RUN_DEADLINE: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Pass,
    /// `hand_off` ran from a frontmost probe and the target did not come to the front.
    Fail,
    /// `hand_off` was not exercised (the probe never got the front, or the target never ran).
    Inconclusive,
}

impl Verdict {
    fn key(self) -> &'static str {
        match self {
            Verdict::Pass => "PASS",
            Verdict::Fail => "FAIL",
            Verdict::Inconclusive => "INCONCLUSIVE",
        }
    }

    fn from_key(s: &str) -> Option<Verdict> {
        [Verdict::Pass, Verdict::Fail, Verdict::Inconclusive]
            .into_iter()
            .find(|v| v.key() == s)
    }

    fn exit(self) -> ExitCode {
        match self {
            Verdict::Pass => ExitCode::SUCCESS,
            Verdict::Fail => ExitCode::from(1),
            Verdict::Inconclusive => ExitCode::from(3),
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let after = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
    };
    match after(IN_BUNDLE) {
        Some(result) => {
            let hand_back = after(HAND_BACK).and_then(|p| p.parse::<i32>().ok());
            in_bundle(Path::new(result), hand_back.filter(|p| *p > 0))
        }
        None if args.is_empty() => cli(),
        None => {
            eprintln!("usage: WTM_ATTENDED=1 cargo run -p wtm-sys --example handoff_probe");
            ExitCode::from(2)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The CLI half.

/// Removes the probe bundle (unregistered from LaunchServices first) when dropped.
struct BundleDir {
    dir: PathBuf,
    bundle: PathBuf,
}

impl Drop for BundleDir {
    fn drop(&mut self) {
        if self.bundle.exists()
            && let Err(e) = wtm_sys::lsregister::unregister(&self.bundle)
        {
            eprintln!("unregistering {}: {e}", self.bundle.display());
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn info_plist() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleIdentifier</key>
	<string>{BUNDLE_ID}</string>
	<key>CFBundleName</key>
	<string>handoff probe</string>
	<key>CFBundleExecutable</key>
	<string>{EXECUTABLE}</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleVersion</key>
	<string>1</string>
	<key>CFBundleShortVersionString</key>
	<string>0.1.0</string>
	<key>LSMinimumSystemVersion</key>
	<string>15.0</string>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
	<key>NSHighResolutionCapable</key>
	<true/>
</dict>
</plist>
"#
    )
}

/// `<dir>/wintomac-handoff-probe.app` around a clone of this executable, signed ad hoc. Under the
/// target directory, not a temp dir (LaunchServices does not list bundles there, `lsregister`).
fn write_bundle(dir: &Path) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let bundle = dir.join(BUNDLE_NAME);
    let macos = bundle.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).map_err(|e| format!("mkdir {}: {e}", macos.display()))?;
    std::fs::write(bundle.join("Contents/Info.plist"), info_plist())
        .map_err(|e| format!("Info.plist: {e}"))?;
    wtm_sys::clonefile::clone_or_copy(&exe, &macos.join(EXECUTABLE))
        .map_err(|e| format!("copy {}: {e}", exe.display()))?;
    wtm_sys::codesign::sign_adhoc(&bundle, None).map_err(|e| format!("codesign: {e}"))?;
    Ok(bundle)
}

/// The pids the app half recorded (`probe_pid=`, `target_pid=`), to end them after a timeout.
fn recorded_pids(result: &str) -> Vec<i32> {
    result
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| matches!(*k, "probe_pid" | "target_pid"))
        .filter_map(|(_, v)| v.trim().parse::<i32>().ok())
        .filter(|p| *p > 1)
        .collect()
}

fn cli() -> ExitCode {
    if std::env::var("WTM_ATTENDED").as_deref() != Ok("1") {
        eprintln!(
            "handoff_probe takes focus: run it only in an approved window, with WTM_ATTENDED=1"
        );
        return ExitCode::from(2);
    }
    if wtm_sys::screenlock::is_locked() {
        println!("focus=locked");
        eprintln!("the screen is locked: an attended-lite check needs it unlocked");
        return ExitCode::from(2);
    }
    let base = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join(format!("handoff-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let guard = BundleDir {
        bundle: dir.join(BUNDLE_NAME),
        dir: dir.clone(),
    };
    let bundle = match write_bundle(&dir) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("cannot write the probe bundle: {e}");
            return ExitCode::from(1);
        }
    };
    let result = dir.join("result.txt");
    let before = activation::frontmost_pid().unwrap_or(0).to_string();
    let (Some(bundle_s), Some(result_s)) = (bundle.to_str(), result.to_str()) else {
        eprintln!("the probe's paths are not UTF-8: {}", dir.display());
        return ExitCode::from(1);
    };
    let args = [
        "-n", "-W", "-a", bundle_s, "--args", IN_BUNDLE, result_s, HAND_BACK, &before,
    ];
    let ran = wtm_sys::spawn::tool_exec("/usr/bin/open", &args)
        .and_then(|exec| wtm_sys::spawn::run_captured(&exec, Qos::UserInteractive, RUN_DEADLINE));
    let text = std::fs::read_to_string(&result).unwrap_or_default();
    match &ran {
        Err(e) => eprintln!("cannot run open: {e}"),
        Ok(r) if r.timed_out() => {
            // LaunchServices, not `open`, started the app half: end it and its target by pid.
            for pid in recorded_pids(&text) {
                let _ = wtm_sys::spawn::kill(pid, wtm_sys::spawn::Signal::Kill);
            }
            eprintln!("the probe app did not finish within {RUN_DEADLINE:?}; it was killed");
        }
        Ok(r) if !r.success() => eprintln!("open failed: {}", r.stderr.trim()),
        Ok(_) => {}
    }
    print!("{text}");
    let verdict = text
        .lines()
        .find_map(|l| l.strip_prefix("verdict="))
        .and_then(|v| Verdict::from_key(v.trim()));
    let verdict = match verdict {
        Some(v) => v,
        None => {
            // The app half ended without a verdict. Once it had called `hand_off` (a `handoff=`
            // line), `hand_off` may be the cause: FAIL. Before that it was not exercised.
            let (v, why) = if text.lines().any(|l| l.starts_with("handoff=")) {
                (
                    Verdict::Fail,
                    "the probe app ended after hand_off without a verdict",
                )
            } else if text.lines().any(|l| l.starts_with("probe_pid=")) {
                (
                    Verdict::Inconclusive,
                    "the probe app ended before hand_off without a verdict",
                )
            } else {
                (Verdict::Inconclusive, "the probe app did not start")
            };
            println!("reason={why}");
            println!("verdict={}", v.key());
            v
        }
    };
    drop(guard);
    verdict.exit()
}

// ---------------------------------------------------------------------------------------------
// The app half (inside the bundle, launched by LaunchServices).

/// `key=value` lines appended to the result file as they happen (a crash keeps what was known).
struct Report {
    file: Option<std::fs::File>,
}

impl Report {
    fn open(path: &Path) -> Report {
        Report {
            file: std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok(),
        }
    }

    fn line(&mut self, key: &str, value: impl std::fmt::Display) {
        if let Some(f) = &mut self.file {
            let _ = writeln!(f, "{key}={value}");
            let _ = f.flush();
        }
    }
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

/// Pumps until `cond` holds or `limit` passes; the time it took.
fn wait_for(app: &NSApplication, limit: Duration, cond: impl Fn() -> bool) -> Option<Duration> {
    let t0 = Instant::now();
    loop {
        if cond() {
            return Some(t0.elapsed());
        }
        if t0.elapsed() >= limit {
            return None;
        }
        pump(app, Duration::from_millis(50));
    }
}

fn ms(d: Option<Duration>) -> String {
    d.map(|d| d.as_millis().to_string()).unwrap_or_default()
}

/// What the completion handler of `openApplicationAtURL:…` reported.
type LaunchSlot = Arc<Mutex<Option<Result<i32, String>>>>;

/// Starts a new instance of the app `bundle_id` through LaunchServices without activating it
/// (`NSWorkspaceOpenConfiguration.activates = NO`), and returns its pid. Never exec's the app's
/// executable: LaunchServices (launchd) is the parent, as for an app the user opens.
fn launch_in_background(app: &NSApplication, bundle_id: &str) -> Result<i32, String> {
    let ws = NSWorkspace::sharedWorkspace();
    let url = ws
        .URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))
        .ok_or_else(|| format!("LaunchServices knows no app {bundle_id}"))?;
    let cfg = NSWorkspaceOpenConfiguration::configuration();
    cfg.setActivates(false);
    cfg.setCreatesNewApplicationInstance(true);
    cfg.setAddsToRecentItems(false);
    cfg.setPromptsUserIfNeeded(false);
    let slot: LaunchSlot = Arc::default();
    let reply = Arc::clone(&slot);
    let done = block2::RcBlock::new(
        move |running: *mut NSRunningApplication, error: *mut NSError| {
            // SAFETY: AppKit passes a valid (or nil) NSRunningApplication and NSError, alive for
            // the duration of this call; neither is kept.
            let r = match unsafe { running.as_ref() } {
                Some(a) => Ok(a.processIdentifier()),
                None => Err(unsafe { error.as_ref() }
                    .map(|e| e.localizedDescription().to_string())
                    .unwrap_or_else(|| "no application and no error".into())),
            };
            if let Ok(mut g) = reply.lock() {
                *g = Some(r);
            }
        },
    );
    ws.openApplicationAtURL_configuration_completionHandler(&url, &cfg, Some(&done));
    let taken = || slot.lock().ok().and_then(|mut g| g.take());
    let t0 = Instant::now();
    loop {
        if let Some(r) = taken() {
            return r;
        }
        if t0.elapsed() >= WAIT {
            return Err(format!(
                "LaunchServices did not start {bundle_id} within {WAIT:?}"
            ));
        }
        pump(app, Duration::from_millis(50));
    }
}

/// Ends the target instance the probe started: `terminate`, then `forceTerminate`.
fn end_target(app: &NSApplication, target: &NSRunningApplication) -> &'static str {
    if target.isTerminated() {
        return "already";
    }
    target.terminate();
    if wait_for(app, Duration::from_secs(5), || target.isTerminated()).is_some() {
        return "terminated";
    }
    target.forceTerminate();
    if wait_for(app, Duration::from_secs(3), || target.isTerminated()).is_some() {
        "force_terminated"
    } else {
        "alive"
    }
}

/// Becomes frontmost (or confirms it still is), with one cooperative `activate()` if needed.
fn take_front(app: &NSApplication, me: i32, first_wait: Duration) -> Option<Duration> {
    let t0 = Instant::now();
    if wait_for(app, first_wait, || activation::frontmost_pid() == Some(me)).is_some() {
        return Some(t0.elapsed());
    }
    app.activate();
    wait_for(app, WAIT, || activation::frontmost_pid() == Some(me)).map(|_| t0.elapsed())
}

fn not_exercised(out: &mut Report, focus: &str, reason: &str) -> Verdict {
    out.line("focus", focus);
    out.line("reason", reason);
    Verdict::Inconclusive
}

fn in_bundle(result: &Path, hand_back: Option<i32>) -> ExitCode {
    let mut out = Report::open(result);
    let verdict = probe(&mut out, hand_back);
    out.line("verdict", verdict.key());
    verdict.exit()
}

fn probe(out: &mut Report, before: Option<i32>) -> Verdict {
    out.line("frontmost_before", before.unwrap_or(0));
    let me = i32::try_from(std::process::id()).unwrap_or(0);
    out.line("probe_pid", me);
    let Some(mtm) = MainThreadMarker::new() else {
        return not_exercised(out, "cli", "not on the main thread");
    };
    if wtm_sys::screenlock::is_locked() {
        return not_exercised(out, "locked", "the screen is locked");
    }

    // 1. A regular app, in front.
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.finishLaunching();
    let front_self = take_front(&app, me, WAIT);
    out.line("can_yield", u8::from(activation::can_yield()));
    out.line("self_frontmost_ms", ms(front_self));
    if front_self.is_none() {
        return not_exercised(
            out,
            "user-active-elsewhere",
            "the probe never became frontmost, so hand_off was not called",
        );
    }

    // 2. The target, through LaunchServices, in the background.
    let target = match launch_in_background(&app, TARGET_ID) {
        Ok(pid) => pid,
        Err(e) => {
            out.line("target_error", e.replace('\n', " "));
            return not_exercised(
                out,
                "user-active-elsewhere",
                "the target did not start, so hand_off was not called",
            );
        }
    };
    out.line("target_pid", target);
    out.line("launched_via", "launchservices");
    let launched = wait_for(&app, WAIT, || activation::is_running_app(target));
    out.line("target_launched_ms", ms(launched));
    let Some(running) = NSRunningApplication::runningApplicationWithProcessIdentifier(target)
    else {
        return not_exercised(
            out,
            "user-active-elsewhere",
            "the target exited before the hand-off",
        );
    };
    if launched.is_none() {
        out.line("target_ended", end_target(&app, &running));
        return not_exercised(
            out,
            "user-active-elsewhere",
            "the target never finished launching, so hand_off was not called",
        );
    }

    // 3. Still in front (the target was started with activates = NO), then the hand-off.
    let refront = take_front(&app, me, Duration::from_secs(2));
    out.line("self_frontmost_at_handoff", u8::from(refront.is_some()));
    if refront.is_none() {
        out.line("target_ended", end_target(&app, &running));
        return not_exercised(
            out,
            "user-active-elsewhere",
            "the probe lost the front before the hand-off, so hand_off was not called",
        );
    }
    let r = activation::hand_off(target, Duration::from_secs(2));
    out.line("handoff", format!("{r:?}"));
    let to_target = wait_for(&app, WAIT, || activation::frontmost_pid() == Some(target));
    out.line("target_frontmost_ms", ms(to_target));
    out.line("focus", activation::focus_state(Some(target)).key());

    // 4. End the target; once the probe is in front again, hand activation back.
    out.line("target_ended", end_target(&app, &running));
    let back = match before {
        Some(prev) if prev != target && prev != me && activation::is_running_app(prev) => {
            if take_front(&app, me, Duration::from_secs(3)).is_some() {
                let r = activation::hand_off(prev, Duration::from_secs(2));
                out.line("handback", format!("{r:?}"));
                wait_for(&app, WAIT, || activation::frontmost_pid() == Some(prev))
            } else {
                out.line("handback", "skipped (the probe did not get the front back)");
                None
            }
        }
        _ => {
            out.line("handback", "none");
            Some(Duration::ZERO)
        }
    };
    out.line("handback_ms", ms(back));

    let ok = matches!(r, Ok(h) if h.yielded) && to_target.is_some();
    if ok {
        Verdict::Pass
    } else {
        out.line(
            "reason",
            "hand_off ran from the frontmost probe and the target did not come to the front",
        );
        Verdict::Fail
    }
}
