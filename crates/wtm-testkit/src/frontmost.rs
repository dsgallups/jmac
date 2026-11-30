//! `frontmost-host` (ARCHITECTURE §19, R13 and T5): a tiny AppKit app, launched with `open`, that
//! is frontmost the way the real wintomac app is, spawns a test case, and at the trigger yields
//! activation to the case's app (`NSApp.yieldActivationToApplication`, then
//! `activateFromApplication:options:`), exactly the hand-off §7.4 step 8 prescribes. It writes
//! `key=value` results (`focus=`, `activated=`, `case_exit=`, …) to a file.
//!
//! This module is the non-AppKit half: the argument and result formats, the bundle writer and
//! the launcher. The app itself is `src/bin/frontmost-host.rs` (feature `frontmost-host`).
//!
//! **Running it is an attended-lite check** (§19): it takes focus, so it runs only in a time
//! window the user approved, with the screen unlocked; [`launch`] refuses otherwise unless told
//! to record an unattended run. Its AppKit calls use `objc2-app-kit`'s safe bindings directly
//! until WP-1.4 fills `wtm-sys::activation`; then the app switches to those wrappers so R13
//! exercises the product's own code (docs/design/contract-changes.md, WP-0.4).

use crate::proc;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use wtm_model::FocusState;

/// The bundle id of the host app.
pub const BUNDLE_ID: &str = "io.github.dsgallups.wintomac.frontmost-host";
/// The bundle's directory name.
pub const BUNDLE_NAME: &str = "frontmost-host.app";

/// Errors of the launcher.
#[derive(Debug, thiserror::Error)]
pub enum FrontmostError {
    #[error("bad frontmost-host arguments: {0}")]
    Args(String),
    #[error("not an attended-lite window: {0}")]
    NotAttended(String),
    #[error("{0}")]
    Io(String),
    #[error("frontmost-host did not finish within {0:?}")]
    Timeout(Duration),
    #[error("frontmost-host wrote no result: {0}")]
    NoResult(String),
}

/// Which app receives activation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The case process itself.
    CasePid,
    /// A pid the case writes to this file (a game started by the case, e.g. through a shim).
    PidFile(PathBuf),
    /// The first running app with this bundle id (a shim bundle).
    BundleId(String),
}

/// When to hand activation over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trigger {
    /// As soon as the target app has finished launching.
    Launched,
    /// When this file exists (the case's "first window" signal).
    File(PathBuf),
    /// After this delay.
    Delay(Duration),
}

/// What the host app is told to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostArgs {
    /// Where to write the `key=value` result.
    pub result: PathBuf,
    /// The case's stdout and stderr.
    pub case_log: PathBuf,
    /// The whole run's deadline; the case is killed when it passes.
    pub deadline: Duration,
    pub target: Target,
    pub trigger: Trigger,
    /// The case command line (program first).
    pub case: Vec<String>,
}

impl HostArgs {
    /// `--result R --case-log L --deadline-ms N --target … --trigger … -- <case…>`.
    pub fn to_args(&self) -> Vec<String> {
        let mut v = vec![
            "--result".to_owned(),
            self.result.display().to_string(),
            "--case-log".into(),
            self.case_log.display().to_string(),
            "--deadline-ms".into(),
            self.deadline.as_millis().to_string(),
            "--target".into(),
        ];
        v.push(match &self.target {
            Target::CasePid => "case".into(),
            Target::PidFile(p) => format!("pidfile:{}", p.display()),
            Target::BundleId(b) => format!("bundle:{b}"),
        });
        v.push("--trigger".into());
        v.push(match &self.trigger {
            Trigger::Launched => "launched".into(),
            Trigger::File(p) => format!("file:{}", p.display()),
            Trigger::Delay(d) => format!("delay:{}", d.as_millis()),
        });
        v.push("--".into());
        v.extend(self.case.iter().cloned());
        v
    }

    pub fn parse(args: &[String]) -> Result<HostArgs, FrontmostError> {
        let bad = FrontmostError::Args;
        let mut result = None;
        let mut case_log = None;
        let mut deadline = Duration::from_secs(120);
        let mut target = Target::CasePid;
        let mut trigger = Trigger::Launched;
        let mut case = Vec::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if a == "--" {
                case = it.by_ref().cloned().collect();
                break;
            }
            let v = match a.as_str() {
                "--result" | "--case-log" | "--deadline-ms" | "--target" | "--trigger" => it
                    .next()
                    .cloned()
                    .ok_or_else(|| bad(format!("{a} needs a value")))?,
                other => return Err(bad(format!("unknown argument {other}"))),
            };
            match a.as_str() {
                "--result" => result = Some(PathBuf::from(v)),
                "--case-log" => case_log = Some(PathBuf::from(v)),
                "--deadline-ms" => {
                    deadline = Duration::from_millis(
                        v.parse().map_err(|_| bad(format!("--deadline-ms {v}")))?,
                    );
                }
                "--target" => {
                    target = match v.split_once(':') {
                        None if v == "case" => Target::CasePid,
                        Some(("pidfile", p)) => Target::PidFile(PathBuf::from(p)),
                        Some(("bundle", b)) => Target::BundleId(b.to_owned()),
                        _ => return Err(bad(format!("--target {v}"))),
                    };
                }
                _ => {
                    trigger = match v.split_once(':') {
                        None if v == "launched" => Trigger::Launched,
                        Some(("file", p)) => Trigger::File(PathBuf::from(p)),
                        Some(("delay", ms)) => Trigger::Delay(Duration::from_millis(
                            ms.parse().map_err(|_| bad(format!("--trigger {v}")))?,
                        )),
                        _ => return Err(bad(format!("--trigger {v}"))),
                    };
                }
            }
        }
        if case.is_empty() {
            return Err(bad("no case command after --".into()));
        }
        Ok(HostArgs {
            result: result.ok_or_else(|| bad("--result is required".into()))?,
            case_log: case_log.ok_or_else(|| bad("--case-log is required".into()))?,
            deadline,
            target,
            trigger,
            case,
        })
    }
}

/// What the host app reports (one `key=value` per line in the result file).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostResult {
    pub host_pid: u32,
    pub case_pid: Option<u32>,
    pub target_pid: Option<i32>,
    /// Whether `yieldActivation` + `activate` were issued.
    pub yielded: bool,
    /// Whether the target became the frontmost app afterwards.
    pub activated: bool,
    /// `focus=` (§19) as observed after the hand-off.
    pub focus: Option<FocusState>,
    pub case_exit: Option<i32>,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

fn focus_from_key(s: &str) -> Option<FocusState> {
    [
        FocusState::Frontmost,
        FocusState::UserActiveElsewhere,
        FocusState::ScreenLocked,
        FocusState::Cli,
    ]
    .into_iter()
    .find(|f| f.key() == s)
}

fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

impl HostResult {
    pub fn to_kv(&self) -> String {
        let opt = |o: Option<String>| o.unwrap_or_else(|| "none".into());
        let mut s = format!("host_pid={}\n", self.host_pid);
        s.push_str(&format!(
            "case_pid={}\n",
            opt(self.case_pid.map(|p| p.to_string()))
        ));
        s.push_str(&format!(
            "target_pid={}\n",
            opt(self.target_pid.map(|p| p.to_string()))
        ));
        s.push_str(&format!("yielded={}\n", yes_no(self.yielded)));
        s.push_str(&format!("activated={}\n", yes_no(self.activated)));
        s.push_str(&format!(
            "focus={}\n",
            opt(self.focus.map(|f| f.key().to_owned()))
        ));
        s.push_str(&format!(
            "case_exit={}\n",
            opt(self.case_exit.map(|c| c.to_string()))
        ));
        s.push_str(&format!("elapsed_ms={}\n", self.elapsed_ms));
        if let Some(e) = &self.error {
            s.push_str(&format!("error={}\n", e.replace('\n', " ")));
        }
        s
    }

    pub fn parse_kv(text: &str) -> HostResult {
        let kv: BTreeMap<&str, &str> = text.lines().filter_map(|l| l.split_once('=')).collect();
        HostResult {
            host_pid: kv.get("host_pid").and_then(|v| v.parse().ok()).unwrap_or(0),
            case_pid: kv.get("case_pid").and_then(|v| v.parse().ok()),
            target_pid: kv.get("target_pid").and_then(|v| v.parse().ok()),
            yielded: kv.get("yielded") == Some(&"yes"),
            activated: kv.get("activated") == Some(&"yes"),
            focus: kv.get("focus").and_then(|v| focus_from_key(v)),
            case_exit: kv.get("case_exit").and_then(|v| v.parse().ok()),
            elapsed_ms: kv
                .get("elapsed_ms")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            error: kv.get("error").map(|e| (*e).to_owned()),
        }
    }
}

/// The bundle's `Info.plist`: a regular (Dock) app so it can be frontmost and yield activation.
pub fn info_plist(executable: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleIdentifier</key>
	<string>{BUNDLE_ID}</string>
	<key>CFBundleName</key>
	<string>frontmost-host</string>
	<key>CFBundleExecutable</key>
	<string>{executable}</string>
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

/// Writes `<dir>/frontmost-host.app` around `exe` (an APFS clone when possible) and signs it ad
/// hoc. Returns the bundle path.
pub fn write_bundle(dir: &Path, exe: &Path) -> Result<PathBuf, FrontmostError> {
    let io = |what: &str, e: std::io::Error| FrontmostError::Io(format!("{what}: {e}"));
    let bundle = dir.join(BUNDLE_NAME);
    let macos = bundle.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).map_err(|e| io("mkdir", e))?;
    std::fs::write(
        bundle.join("Contents/Info.plist"),
        info_plist("frontmost-host"),
    )
    .map_err(|e| io("Info.plist", e))?;
    let dest = macos.join("frontmost-host");
    let _ = std::fs::remove_file(&dest);
    let cloned = proc::run_captured(
        Command::new("/bin/cp").arg("-c").arg(exe).arg(&dest),
        Duration::from_secs(30),
    )
    .is_ok_and(|r| r.success());
    if !cloned {
        std::fs::copy(exe, &dest).map_err(|e| io("copy", e))?;
    }
    let r = proc::run_captured(
        Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&bundle),
        Duration::from_secs(60),
    )
    .map_err(|e| io("codesign", e))?;
    if !r.success() {
        return Err(FrontmostError::Io(format!("codesign: {}", r.stderr.trim())));
    }
    Ok(bundle)
}

/// Options of [`launch`].
#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    /// Run even when the screen is locked or memory is low; the result then records
    /// `focus=locked` (an unattended run asserts identity only, §19).
    pub allow_unattended: bool,
}

/// Launches the bundle with `open -n -W` and waits (bounded by `args.deadline` + 30 s) for its
/// result file. Refuses outside an attended-lite window unless `allow_unattended`.
pub fn launch(
    bundle: &Path,
    args: &HostArgs,
    opts: &LaunchOptions,
) -> Result<HostResult, FrontmostError> {
    if !opts.allow_unattended
        && let Err(why) = crate::host::attended_lite_ready()
    {
        return Err(FrontmostError::NotAttended(why));
    }
    let _ = std::fs::remove_file(&args.result);
    let pids = pids_path(&args.result);
    let _ = std::fs::remove_file(&pids);
    let deadline = args.deadline + Duration::from_secs(30);
    let mut cmd = Command::new("/usr/bin/open");
    cmd.args(["-n", "-W", "-a"])
        .arg(bundle)
        .arg("--args")
        .args(args.to_args());
    let r = proc::run_captured(&mut cmd, deadline)
        .map_err(|e| FrontmostError::Io(format!("open: {e}")))?;
    if r.timed_out() {
        // The host was started by LaunchServices, not by `open`, so killing `open` (which
        // `run_captured` did) leaves a hung host running: end it and its case from their pids.
        if let Ok(text) = std::fs::read_to_string(&pids) {
            for pid in recorded_pids(&text) {
                proc::kill_tree(pid, nix::sys::signal::Signal::SIGKILL);
            }
        }
        return Err(FrontmostError::Timeout(deadline));
    }
    let text = std::fs::read_to_string(&args.result).map_err(|e| {
        FrontmostError::NoResult(format!(
            "{}: {e}; open said: {}",
            args.result.display(),
            r.stderr.trim()
        ))
    })?;
    Ok(HostResult::parse_kv(&text))
}

/// Where the host records `host_pid=` and `case_pid=` lines as soon as it knows them, so
/// [`launch`] can end a hung host that LaunchServices (not `open`) started.
pub fn pids_path(result: &Path) -> PathBuf {
    result.with_extension("pids")
}

/// The pids in a [`pids_path`] file (`host_pid=`/`case_pid=` lines; anything else is ignored).
pub fn recorded_pids(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            matches!(k.trim(), "host_pid" | "case_pid")
                .then(|| v.trim().parse::<u32>().ok())
                .flatten()
                .filter(|p| *p > 1)
        })
        .collect()
}

/// Finds the `frontmost-host` binary next to the running test or in `target/wtm-testkit-bins`
/// (only if it is newer than every source, [`crate::fixtures::binary_is_fresh`]), else builds it
/// with `--features frontmost-host` into `target/wtm-testkit-bins`.
pub fn locate_binary() -> Result<PathBuf, FrontmostError> {
    let exe = std::env::current_exe().map_err(|e| FrontmostError::Io(e.to_string()))?;
    let mut dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    if dir.file_name().is_some_and(|n| n == "deps") {
        dir.pop();
    }
    let here = dir.join("frontmost-host");
    if crate::fixtures::binary_is_fresh(&here) {
        return Ok(here);
    }
    let target = dir.parent().map(Path::to_path_buf).unwrap_or(dir.clone());
    let build_dir = target.join("wtm-testkit-bins");
    let out = build_dir.join("debug/frontmost-host");
    if crate::fixtures::binary_is_fresh(&out) {
        return Ok(out);
    }
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let mut cmd = Command::new(cargo);
    cmd.args([
        "build",
        "--quiet",
        "-p",
        "wtm-testkit",
        "--features",
        "frontmost-host",
        "--bin",
        "frontmost-host",
        "--manifest-path",
    ])
    .arg(&manifest)
    .arg("--target-dir")
    .arg(&build_dir);
    let r = proc::run_captured(&mut cmd, Duration::from_secs(15 * 60))
        .map_err(|e| FrontmostError::Io(e.to_string()))?;
    if !r.success() || !out.is_file() {
        return Err(FrontmostError::Io(format!(
            "build frontmost-host: {}",
            r.stderr.trim()
        )));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> HostArgs {
        HostArgs {
            result: "/tmp/r.txt".into(),
            case_log: "/tmp/case.log".into(),
            deadline: Duration::from_secs(90),
            target: Target::BundleId("io.github.dsgallups.wintomac.shim.xonotic".into()),
            trigger: Trigger::File("/tmp/first-window".into()),
            case: vec!["/usr/bin/true".into(), "--x".into()],
        }
    }

    #[test]
    fn recorded_pids_reads_host_and_case_lines_only() {
        assert_eq!(
            recorded_pids("host_pid=4242\ncase_pid= 4243\nother=7\ncase_pid=1\njunk\n"),
            vec![4242, 4243]
        );
        assert_eq!(
            pids_path(Path::new("/tmp/r.txt")),
            PathBuf::from("/tmp/r.pids")
        );
    }

    #[test]
    fn frontmost_args_round_trip() {
        for target in [
            Target::CasePid,
            Target::PidFile("/tmp/p".into()),
            Target::BundleId("a.b".into()),
        ] {
            for trigger in [
                Trigger::Launched,
                Trigger::File("/tmp/f".into()),
                Trigger::Delay(Duration::from_millis(250)),
            ] {
                let a = HostArgs {
                    target: target.clone(),
                    trigger: trigger.clone(),
                    ..sample()
                };
                assert_eq!(HostArgs::parse(&a.to_args()).unwrap(), a);
            }
        }
        let bad =
            |v: &[&str]| HostArgs::parse(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(bad(&["--result", "/r", "--case-log", "/l"]).is_err());
        assert!(bad(&["--result", "/r", "--", "x"]).is_err());
        assert!(bad(&["--bogus"]).is_err());
        assert!(bad(&["--result"]).is_err());
        assert!(
            bad(&[
                "--result",
                "/r",
                "--case-log",
                "/l",
                "--target",
                "nope",
                "--",
                "x"
            ])
            .is_err()
        );
    }

    #[test]
    fn frontmost_result_round_trips() {
        let r = HostResult {
            host_pid: 10,
            case_pid: Some(11),
            target_pid: Some(12),
            yielded: true,
            activated: true,
            focus: Some(FocusState::Frontmost),
            case_exit: Some(0),
            elapsed_ms: 1234,
            error: None,
        };
        assert_eq!(HostResult::parse_kv(&r.to_kv()), r);
        let e = HostResult {
            error: Some("deadline".into()),
            focus: Some(FocusState::ScreenLocked),
            ..HostResult::default()
        };
        assert_eq!(HostResult::parse_kv(&e.to_kv()), e);
        assert!(r.to_kv().contains("focus=frontmost\n"));
    }

    #[test]
    fn frontmost_bundle_is_written_and_signed() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("exe");
        std::fs::copy("/usr/bin/true", &exe).unwrap();
        let b = write_bundle(d.path(), &exe).unwrap();
        let plist = std::fs::read_to_string(b.join("Contents/Info.plist")).unwrap();
        assert!(plist.contains(BUNDLE_ID) && plist.contains("<string>frontmost-host</string>"));
        assert!(b.join("Contents/MacOS/frontmost-host").is_file());
        let v = proc::run_captured(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--deep", "--strict"])
                .arg(&b),
            Duration::from_secs(60),
        )
        .unwrap();
        assert!(v.success(), "{}", v.stderr);
    }

    #[test]
    fn frontmost_launch_refuses_while_the_screen_is_locked() {
        // Only meaningful while the screen is locked; otherwise skipped, because launching would
        // take focus outside an approved window.
        if crate::host::screen_locked().unwrap_or(false) {
            let d = tempfile::tempdir().unwrap();
            let a = HostArgs {
                result: d.path().join("r"),
                case_log: d.path().join("l"),
                ..sample()
            };
            let e = launch(d.path(), &a, &LaunchOptions::default()).unwrap_err();
            assert!(matches!(e, FrontmostError::NotAttended(_)), "{e}");
        }
    }
}
