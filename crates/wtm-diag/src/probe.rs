//! Host probes for `doctor` (ARCHITECTURE §18 "environment" and "processes").
//!
//! [`Probe`] is the seam: [`SystemProbe`] asks this Mac; tests use a fake. `wtm-diag` forbids
//! `unsafe`, so the C APIs come through WP-1.4's safe `wtm-sys` wrappers: `procinfo` (macOS
//! version and build, Rosetta), `diskspace` (`statfs`: file system and free space) and
//! `screenlock` (the window server's session dictionary). The rest asks deadline-bounded system
//! tools, each killed at its deadline: `system_profiler` (display names and modes), `lsof`/`ps`
//! (the mapped images and cwds of every process, one call each rather than one per pid) and `log`
//! (WindowServer floods).

use crate::flood::{self, Flood};
use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Deadline of a quick probe (`lsof`, `ps`, `arch`).
pub const QUICK: Duration = Duration::from_secs(30);
/// Deadline of a slow probe (`system_profiler`, `log show`).
pub const SLOW: Duration = Duration::from_secs(60);

/// macOS version and build (`26.6.2`, `25G83`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacInfo {
    pub version: String,
    pub build: String,
}

/// One display: `Color LCD 1728 x 1117 @ 120.00Hz`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayInfo {
    pub name: String,
    pub resolution: String,
    pub main: bool,
}

/// What `doctor` asks of the host. Every method is blocking and bounded.
pub trait Probe: Send + Sync {
    fn macos(&self) -> Result<MacInfo, String>;
    /// Whether Rosetta 2 is installed (x86_64 Wine cannot run without it): the hardened probe of
    /// [`crate::rosetta`], never one signal alone.
    fn rosetta(&self) -> crate::rosetta::Verdict;
    /// The filesystem type of the volume holding `path` (`apfs`), from its nearest existing
    /// ancestor.
    fn fs_type(&self, path: &Path) -> Result<String, String>;
    /// Bytes available to the user on that volume.
    fn free_bytes(&self, path: &Path) -> Result<u64, String>;
    fn screen_locked(&self) -> Result<bool, String>;
    fn displays(&self) -> Result<Vec<DisplayInfo>, String>;
    /// `(pid, path)` of every mapped image (`lsof -d txt`).
    fn images(&self) -> Result<Vec<(u32, String)>, String>;
    /// `(pid, cwd)` of every process (`lsof -d cwd`).
    fn cwds(&self) -> Result<Vec<(u32, String)>, String>;
    /// Live (non-zombie) processes: pid → command name.
    fn processes(&self) -> Result<BTreeMap<u32, String>, String>;
    /// Every process's process group (`ps -axo pid=,pgid=`): pid → pgid.
    fn process_groups(&self) -> Result<BTreeMap<u32, i32>, String>;
    /// WindowServer floods in the last `lookback`.
    fn floods(&self, lookback: Duration) -> Result<Vec<Flood>, String>;
}

/// The real host.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemProbe;

impl Probe for SystemProbe {
    fn macos(&self) -> Result<MacInfo, String> {
        let version = wtm_sys::procinfo::os_version().map_err(|e| format!("os version: {e}"))?;
        let build = wtm_sys::procinfo::os_build().map_err(|e| format!("os build: {e}"))?;
        Ok(MacInfo {
            version: version.to_string(),
            build,
        })
    }

    fn rosetta(&self) -> crate::rosetta::Verdict {
        crate::rosetta::decide(&crate::rosetta::probe_this_mac())
    }

    fn fs_type(&self, path: &Path) -> Result<String, String> {
        wtm_sys::diskspace::volume(path)
            .map(|v| v.fs_type)
            .map_err(|e| format!("statfs {}: {e}", path.display()))
    }

    fn free_bytes(&self, path: &Path) -> Result<u64, String> {
        wtm_sys::diskspace::available_bytes(path)
            .map_err(|e| format!("statfs {}: {e}", path.display()))
    }

    fn screen_locked(&self) -> Result<bool, String> {
        Ok(wtm_sys::screenlock::is_locked())
    }

    fn displays(&self) -> Result<Vec<DisplayInfo>, String> {
        let out = run_bounded(
            "/usr/sbin/system_profiler",
            &["SPDisplaysDataType", "-json"],
            SLOW,
        )?;
        parse_displays(&out)
    }

    fn images(&self) -> Result<Vec<(u32, String)>, String> {
        let out = run_bounded(
            "/usr/sbin/lsof",
            &["-w", "-n", "-P", "-d", "txt", "-Fpn"],
            QUICK,
        )?;
        Ok(crate::leaks::parse_lsof_pn(&out))
    }

    fn cwds(&self) -> Result<Vec<(u32, String)>, String> {
        let out = run_bounded(
            "/usr/sbin/lsof",
            &["-w", "-n", "-P", "-d", "cwd", "-Fpn"],
            QUICK,
        )?;
        Ok(crate::leaks::parse_lsof_pn(&out))
    }

    fn processes(&self) -> Result<BTreeMap<u32, String>, String> {
        let out = run_bounded("/bin/ps", &["-axo", "pid=,stat=,comm="], QUICK)?;
        Ok(crate::leaks::parse_ps_live(&out))
    }

    fn process_groups(&self) -> Result<BTreeMap<u32, i32>, String> {
        let out = run_bounded("/bin/ps", &["-axo", "pid=,pgid="], QUICK)?;
        Ok(crate::leaks::parse_ps_groups(&out))
    }

    fn floods(&self, lookback: Duration) -> Result<Vec<Flood>, String> {
        flood::recent(lookback, SLOW)
    }
}

/// `system_profiler SPDisplaysDataType -json` → the displays of every GPU.
pub fn parse_displays(json: &str) -> Result<Vec<DisplayInfo>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("system_profiler JSON: {e}"))?;
    let mut out = Vec::new();
    for gpu in v["SPDisplaysDataType"].as_array().into_iter().flatten() {
        for d in gpu["spdisplays_ndrvs"].as_array().into_iter().flatten() {
            let s = |k: &str| d[k].as_str().unwrap_or("").to_owned();
            out.push(DisplayInfo {
                name: s("_name"),
                resolution: s("_spdisplays_resolution"),
                main: d["spdisplays_main"].as_str() == Some("spdisplays_yes"),
            });
        }
    }
    Ok(out)
}

/// Runs `program` with stdin `/dev/null`, capturing stdout on a thread, killed at `deadline`.
pub fn run_bounded(program: &str, args: &[&str], deadline: Duration) -> Result<String, String> {
    let (out, _) = run(program, args, deadline)?;
    Ok(out)
}

/// Like [`run_bounded`], but returns the exit code instead of the output.
pub fn run_status(program: &str, args: &[&str], deadline: Duration) -> Result<i32, String> {
    let (_, code) = run(program, args, deadline)?;
    Ok(code)
}

fn run(program: &str, args: &[&str], deadline: Duration) -> Result<(String, i32), String> {
    let (out, _, code) = run_inner(program, args, deadline, false)?;
    Ok((out, code))
}

/// Like [`run_bounded`], with stderr and the exit code (`-1` when a signal ended it).
pub fn run_capture(
    program: &str,
    args: &[&str],
    deadline: Duration,
) -> Result<(String, String, i32), String> {
    run_inner(program, args, deadline, true)
}

fn run_inner(
    program: &str,
    args: &[&str],
    deadline: Duration,
    stderr: bool,
) -> Result<(String, String, i32), String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if stderr {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .map_err(|e| format!("spawn {program}: {e}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("{program}: no stdout"))?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let err_reader = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = e.read_to_string(&mut s);
            s
        })
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} did not finish within {deadline:?}"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(format!("wait {program}: {e}")),
        }
    };
    let out = reader
        .join()
        .map_err(|_| format!("{program}: reader thread panicked"))?;
    let err = match err_reader {
        Some(r) => r
            .join()
            .map_err(|_| format!("{program}: reader thread panicked"))?,
        None => String::new(),
    };
    Ok((out, err, status.code().unwrap_or(-1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_parses_displays() {
        let j = r#"{"SPDisplaysDataType":[{"_name":"Apple M4 Max","spdisplays_ndrvs":[
            {"_name":"Color LCD","_spdisplays_resolution":"1728 x 1117 @ 120.00Hz","spdisplays_main":"spdisplays_yes"},
            {"_name":"LG","_spdisplays_resolution":"2560 x 1440 @ 60.00Hz"}]}]}"#;
        let d = parse_displays(j).unwrap();
        assert_eq!(d.len(), 2);
        assert!(d[0].main && !d[1].main);
        assert_eq!(d[1].resolution, "2560 x 1440 @ 60.00Hz");
        assert!(parse_displays("not json").is_err());
    }

    #[test]
    fn probe_runs_on_this_mac() {
        let p = SystemProbe;
        let m = p.macos().unwrap();
        assert!(m.version.starts_with(|c: char| c.is_ascii_digit()), "{m:?}");
        assert!(!m.build.is_empty());
        assert!(p.free_bytes(Path::new("/nonexistent/deeper")).unwrap() > 0);
        assert!(!p.fs_type(Path::new("/tmp")).unwrap().is_empty());
        p.screen_locked().unwrap();
        assert!(run_bounded("/bin/sleep", &["5"], Duration::from_millis(200)).is_err());
        // The hardened probe answers, and agrees with Rosetta's runtime file on this Mac,
        // whether or not Rosetta is installed here (a new Mac, or after a 27.0/27.1 upgrade).
        let r = p.rosetta();
        assert_eq!(
            r.state == crate::rosetta::State::Installed,
            wtm_sys::procinfo::rosetta_installed(),
            "{r:?}"
        );
        let (out, err, code) =
            run_capture("/bin/sh", &["-c", "echo o; echo e >&2; exit 3"], QUICK).unwrap();
        assert_eq!((out.as_str(), err.as_str(), code), ("o\n", "e\n", 3));
    }
}
