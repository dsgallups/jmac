//! `wtm-dyld-exec`: the exec wrapper the host runs winetricks through (M4 contracts C12, C8;
//! contract-changes "WP-1.2" item 6, parked WP-4.3 item 6).
//!
//! winetricks is a `/bin/sh` script, and SIP strips `DYLD_*` when `/bin/sh` starts, so the
//! runtime's `wine` and `wineserver` it runs would miss `DYLD_FALLBACK_LIBRARY_PATH` (Sikarugir's
//! `wineserver` then aborts in dyld). The supervisor's winetricks arm points `WINE` and
//! `WINESERVER` at argv0 links named `wine` and `wineserver` to this program
//! (`wtm_supervisor::winetricks`), and passes `WTM_WINE_BIN` (the runtime's `bin/`) and
//! `WTM_DYLD_FALLBACK_LIBRARY_PATH` (the composed value). This program is not SIP protected, so
//! what it sets survives into the binary it execs.
//!
//! What it does (owner: WP-4.3, Team Compat): copies `WTM_DYLD_FALLBACK_LIBRARY_PATH` into
//! `DYLD_FALLBACK_LIBRARY_PATH` (or removes the latter when the former is unset), then execs
//! `$WTM_WINE_BIN/<argv0's file name>` with the arguments and argv0 kept
//! (`std::os::unix::process::CommandExt::exec`, no `unsafe`). It refuses (exit 2) a relative
//! `WTM_WINE_BIN`, a missing one, and being run under its own name (it only ever runs through a
//! link). It runs in place, beside the running binary: cargo builds it into `target/<profile>`,
//! and the `.app` carries it as a sidecar in `Contents/MacOS` (`externalBin`, `SIDECARS`, the
//! sidecar build list: the three change together, `cargo xtask check`'s `sidecars` step).
#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// Its own name: run under it, there is no runtime binary to pick.
const SELF: &str = "wtm-dyld-exec";

/// The binary to exec for `argv0`, or why there is none.
fn target(argv0: &OsString, wine_bin: Option<OsString>) -> Result<PathBuf, String> {
    let name = Path::new(argv0)
        .file_name()
        .ok_or("no program name in argv0")?;
    if name == SELF {
        return Err(format!(
            "run me through a link named after the runtime's binary (`wine`, `wineserver`), not as {SELF}"
        ));
    }
    let bin = PathBuf::from(wine_bin.ok_or("WTM_WINE_BIN is not set")?);
    if !bin.is_absolute() {
        return Err(format!("WTM_WINE_BIN ({}) is not absolute", bin.display()));
    }
    Ok(bin.join(name))
}

fn main() -> ExitCode {
    let mut args = std::env::args_os();
    let argv0 = args.next().unwrap_or_default();
    let target = match target(&argv0, std::env::var_os("WTM_WINE_BIN")) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{SELF}: {e}");
            return ExitCode::from(2);
        }
    };
    let mut cmd = Command::new(&target);
    cmd.arg0(&argv0).args(args);
    match std::env::var_os("WTM_DYLD_FALLBACK_LIBRARY_PATH") {
        Some(v) => cmd.env("DYLD_FALLBACK_LIBRARY_PATH", v),
        None => cmd.env_remove("DYLD_FALLBACK_LIBRARY_PATH"),
    };
    let err = cmd.exec();
    eprintln!("{SELF}: cannot exec {}: {err}", target.display());
    ExitCode::from(126)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_target_is_the_runtime_binary_of_argv0s_name() {
        let bin = Some(OsString::from("/rt/bin"));
        assert_eq!(
            target(&"/cache/.wtm-exec/wineserver".into(), bin.clone()).unwrap(),
            Path::new("/rt/bin/wineserver")
        );
        assert!(target(&"/x/wtm-dyld-exec".into(), bin.clone()).is_err());
        assert!(target(&"wine".into(), None).is_err());
        assert!(target(&"wine".into(), Some("rel/bin".into())).is_err());
    }
}
