//! The Apple-signature check (§8.4 step 4): `codesign --verify --strict -R '=anchor apple'` on
//! `libd3dshared.dylib` and `D3DMetal.framework`. The `=` matters: without it `codesign` reads
//! the requirement as a file path and fails ("anchor apple: No such file or directory"), which
//! is how ARCHITECTURE §8.4 and the spike notes spell it (measured 2026-11-02). A seam, so the mock-DMG test can stub it (and
//! only that test: MILESTONES WP-1.3a task 4); the product always uses [`Codesign`].

use crate::proc;
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

/// Where `codesign` lives.
pub const CODESIGN: &str = "/usr/bin/codesign";

/// Checks that a path is signed by Apple.
pub trait AppleSignature: Send + Sync {
    /// `Ok` when `path` (a Mach-O or a bundle) verifies with an Apple anchor; else why not.
    fn verify(&self, path: &Path) -> Result<(), String>;
}

/// The real check: `/usr/bin/codesign --verify --strict -R "=anchor apple" <path>`.
#[derive(Debug, Clone, Copy)]
pub struct Codesign {
    pub deadline: Duration,
}

impl Default for Codesign {
    fn default() -> Codesign {
        Codesign {
            deadline: Duration::from_secs(60),
        }
    }
}

impl AppleSignature for Codesign {
    fn verify(&self, path: &Path) -> Result<(), String> {
        let out = proc::run(
            Path::new(CODESIGN),
            &[
                OsStr::new("--verify"),
                OsStr::new("--strict"),
                OsStr::new("-R"),
                OsStr::new("=anchor apple"),
                path.as_os_str(),
            ],
            self.deadline,
        )
        .map_err(|e| e.to_string())?;
        if out.success {
            Ok(())
        } else {
            let msg = format!("{} {}", out.stdout.trim(), out.stderr.trim());
            Err(msg.trim().to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real check on this Mac: an Apple platform binary passes, an unsigned file and an
    /// ad-hoc-signed one do not. (The mock-DMG test stubs this seam; here it runs for real.)
    #[test]
    fn codesign_accepts_apple_and_refuses_the_rest() {
        let c = Codesign::default();
        assert_eq!(c.verify(Path::new("/usr/bin/true")), Ok(()));
        let d = tempfile::tempdir().unwrap();
        let fake = d.path().join("libd3dshared.dylib");
        std::fs::write(&fake, b"\xcf\xfa\xed\xfe not really").unwrap();
        assert!(c.verify(&fake).is_err());
        // An ad-hoc signature is a valid signature, but not Apple's.
        let copy = d.path().join("true-adhoc");
        std::fs::copy("/usr/bin/true", &copy).unwrap();
        let signed = proc::run(
            Path::new(CODESIGN),
            &[
                OsStr::new("--force"),
                OsStr::new("--sign"),
                OsStr::new("-"),
                copy.as_os_str(),
            ],
            Duration::from_secs(60),
        )
        .unwrap();
        assert!(signed.success, "{}", signed.stderr);
        let err = c.verify(&copy).unwrap_err();
        assert!(err.contains("requirement"), "{err}");
    }
}
