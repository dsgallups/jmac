//! Ad-hoc `codesign` wrapper and signature checks (`SecStaticCode`).
//!
//! Owner: WP-1.4 (Platform) in M1; WP-5.3 (Runtime) in M5; WP-9.1 later. Pre-declared empty by WP-0.1.
//!
//! - **Signing** runs `/usr/bin/codesign --force --sign -` (there is no public signing API),
//!   bounded. Shims and exports are signed inside-out: nested code first, then the bundle
//!   (§11.2, §15.2). [`SigningIdentity::DeveloperId`] is the ARM64 seam (§20) and is refused
//!   until M9.
//! - **Verifying** is in-process (`SecStaticCodeCheckValidity` with all architectures, plus
//!   `kSecCSStrictValidate | kSecCSRestrictSymlinks | kSecCSRestrictSidebandData` for `strict`), so a shim's quick check costs no process. A shim
//!   verifies non-strictly only: its absolute `ntdll.so` link leaves the bundle, which `--strict`
//!   rejects [M WP-0R.1 §5]. [`verify_with_tool`] runs `codesign --verify` itself, the form the
//!   acceptance gates name.
//! - [`info`] reads the identifier, the cdhash and the ad-hoc flag
//!   (`SecCodeCopySigningInformation`): a stable cdhash keeps a shim's TCC grants (§11.2).

use crate::spawn::{ToolError, run_tool};
use crate::windows::cf;
use objc2_core_foundation::{CFData, CFDictionary, CFRetained, CFURL};
use objc2_security::{
    SecCSFlags, SecCode, SecStaticCode, kSecCSCheckAllArchitectures, kSecCSRestrictSidebandData,
    kSecCSRestrictSymlinks, kSecCSSigningInformation, kSecCSStrictValidate, kSecCodeInfoFlags,
    kSecCodeInfoIdentifier, kSecCodeInfoTeamIdentifier, kSecCodeInfoUnique,
};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::time::Duration;
use wtm_model::SigningIdentity;

/// The system `codesign`.
pub const CODESIGN: &str = "/usr/bin/codesign";

/// Deadline of one `codesign` run.
pub const DEADLINE: Duration = Duration::from_secs(120);

/// `errSecCSUnsigned`.
const ERR_UNSIGNED: i32 = -67062;
/// `kSecCodeSignatureAdhoc`.
const FLAG_ADHOC: i64 = 0x2;

/// A signing or verification problem.
#[derive(Debug, thiserror::Error)]
pub enum CodesignError {
    #[error(transparent)]
    Tool(#[from] ToolError),
    #[error(
        "signing with {0} is not supported in v1 (ad hoc only; the Developer ID lane is M9, §20)"
    )]
    Unsupported(String),
    #[error("{path}: not signed")]
    Unsigned { path: PathBuf },
    #[error("{path}: invalid signature (OSStatus {status})")]
    Invalid { path: PathBuf, status: i32 },
    #[error("{0}")]
    BadPath(String),
}

/// Extra `codesign` arguments.
#[derive(Debug, Clone, Default)]
pub struct SignOptions<'a> {
    /// `--identifier` (a bundle's default is its `CFBundleIdentifier`).
    pub identifier: Option<&'a str>,
    /// `--entitlements` (the ARM64 lane's cross-architecture entitlement, §20).
    pub entitlements: Option<&'a Path>,
}

fn utf8(p: &Path) -> Result<&str, CodesignError> {
    p.to_str()
        .ok_or_else(|| CodesignError::BadPath(format!("{} is not UTF-8", p.display())))
}

/// Signs `path` (a Mach-O file or a bundle) with `identity`, replacing any signature.
pub fn sign(
    path: &Path,
    identity: &SigningIdentity,
    opts: &SignOptions<'_>,
) -> Result<(), CodesignError> {
    let who = match identity {
        SigningIdentity::AdHoc => "-",
        SigningIdentity::DeveloperId { team } => {
            return Err(CodesignError::Unsupported(format!(
                "a Developer ID (team {team})"
            )));
        }
    };
    let mut args: Vec<&str> = vec!["--force", "--sign", who, "--timestamp=none"];
    if let Some(id) = opts.identifier {
        args.extend(["--identifier", id]);
    }
    if let Some(e) = opts.entitlements {
        args.extend(["--entitlements", utf8(e)?]);
    }
    args.push(utf8(path)?);
    run_tool(CODESIGN, &args, DEADLINE)?;
    Ok(())
}

/// Signs `path` ad hoc.
pub fn sign_adhoc(path: &Path, identifier: Option<&str>) -> Result<(), CodesignError> {
    sign(
        path,
        &SigningIdentity::AdHoc,
        &SignOptions {
            identifier,
            entitlements: None,
        },
    )
}

fn static_code(path: &Path) -> Result<CFRetained<SecStaticCode>, CodesignError> {
    let url = CFURL::from_file_path(path)
        .ok_or_else(|| CodesignError::BadPath(format!("{} is not a file URL", path.display())))?;
    let mut code: *const SecStaticCode = std::ptr::null();
    // SAFETY: a valid CFURL and a valid out-pointer for the created object.
    let st = unsafe {
        SecStaticCode::create_with_path(&url, SecCSFlags::DefaultFlags, NonNull::from(&mut code))
    };
    if st != 0 {
        return Err(CodesignError::Invalid {
            path: path.to_path_buf(),
            status: st,
        });
    }
    let code = NonNull::new(code.cast_mut()).ok_or(CodesignError::Invalid {
        path: path.to_path_buf(),
        status: 0,
    })?;
    // SAFETY: SecStaticCodeCreateWithPath follows the Create rule: we own one reference.
    Ok(unsafe { CFRetained::from_raw(code) })
}

/// Verifies `path`'s signature in-process (`codesign --verify`, with `--strict` when `strict`).
pub fn verify(path: &Path, strict: bool) -> Result<(), CodesignError> {
    let code = static_code(path)?;
    let mut flags = kSecCSCheckAllArchitectures;
    if strict {
        // What `codesign --verify --strict` checks: strict format rules, no symlink that
        // leaves the bundle, no sideband data.
        flags |= kSecCSStrictValidate | kSecCSRestrictSymlinks | kSecCSRestrictSidebandData;
    }
    // SAFETY: a valid static code object; no requirement.
    let st = unsafe { code.check_validity(SecCSFlags(flags), None) };
    match st {
        0 => Ok(()),
        ERR_UNSIGNED => Err(CodesignError::Unsigned {
            path: path.to_path_buf(),
        }),
        s => Err(CodesignError::Invalid {
            path: path.to_path_buf(),
            status: s,
        }),
    }
}

/// `codesign --verify [--strict] <path>` (the form the acceptance gates name).
pub fn verify_with_tool(path: &Path, strict: bool) -> Result<(), CodesignError> {
    let mut args = vec!["--verify"];
    if strict {
        args.push("--strict");
    }
    args.push(utf8(path)?);
    run_tool(CODESIGN, &args, DEADLINE)?;
    Ok(())
}

/// What a signature says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningInfo {
    pub identifier: Option<String>,
    /// The code directory hash, lowercase hex.
    pub cdhash: Option<String>,
    pub adhoc: bool,
    pub team: Option<String>,
}

/// Reads `path`'s signature (`SecCodeCopySigningInformation`).
pub fn info(path: &Path) -> Result<SigningInfo, CodesignError> {
    let code = static_code(path)?;
    let mut dict: *const CFDictionary = std::ptr::null();
    // SAFETY: a valid static code object and a valid out-pointer.
    let st = unsafe {
        SecCode::copy_signing_information(
            &code,
            SecCSFlags(kSecCSSigningInformation),
            NonNull::from(&mut dict),
        )
    };
    if st != 0 {
        return Err(CodesignError::Invalid {
            path: path.to_path_buf(),
            status: st,
        });
    }
    let dict = NonNull::new(dict.cast_mut()).ok_or(CodesignError::Unsigned {
        path: path.to_path_buf(),
    })?;
    // SAFETY: the Copy rule: we own one reference.
    let dict: CFRetained<CFDictionary> = unsafe { CFRetained::from_raw(dict) };
    // SAFETY: immutable CFString constants exported by Security.framework.
    let (k_id, k_unique, k_flags, k_team) = unsafe {
        (
            kSecCodeInfoIdentifier,
            kSecCodeInfoUnique,
            kSecCodeInfoFlags,
            kSecCodeInfoTeamIdentifier,
        )
    };
    let cdhash = cf::get(&dict, k_unique)
        .and_then(|v| v.downcast::<CFData>().ok())
        .map(|d| d.to_vec().iter().map(|b| format!("{b:02x}")).collect());
    let identifier = cf::get_string(&dict, k_id);
    if identifier.is_none() && cdhash.is_none() {
        return Err(CodesignError::Unsigned {
            path: path.to_path_buf(),
        });
    }
    Ok(SigningInfo {
        identifier,
        cdhash,
        adhoc: cf::get_i64(&dict, k_flags).is_some_and(|f| f & FLAG_ADHOC != 0),
        team: cf::get_string(&dict, k_team),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bundle like a shim: a re-signed system binary as its executable, plus an absolute
    /// symlink out of the bundle beside it (the `ntdll.so` link of §11.2).
    fn shim_like(dir: &Path) -> PathBuf {
        let app = dir.join("Shim.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>io.github.dsgallups.wintomac.test.codesign</string>
<key>CFBundleExecutable</key><string>game</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>"#,
        )
        .unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/game")).unwrap();
        let outside = dir.join("ntdll.so");
        std::fs::write(&outside, b"not really ntdll").unwrap();
        std::os::unix::fs::symlink(&outside, app.join("Contents/MacOS/ntdll.so")).unwrap();
        app
    }

    #[test]
    fn inside_out_adhoc_signature_verifies_but_not_strictly() {
        let dir = tempfile::tempdir().unwrap();
        let app = shim_like(dir.path());
        let exe = app.join("Contents/MacOS/game");
        // The copy still carries Apple's signature, which no longer matches the bundle.
        sign_adhoc(&exe, None).unwrap();
        sign_adhoc(&app, None).unwrap();
        verify(&app, false).unwrap();
        verify_with_tool(&app, false).unwrap();
        // R1's finding: the absolute link out of the bundle fails --strict.
        assert!(verify(&app, true).is_err());
        match verify_with_tool(&app, true) {
            Err(CodesignError::Tool(ToolError::Failed { stderr, .. })) => {
                assert!(stderr.contains("symbolic link"), "{stderr}")
            }
            other => panic!("{other:?}"),
        }
        let i = info(&app).unwrap();
        assert!(i.adhoc);
        assert_eq!(
            i.identifier.as_deref(),
            Some("io.github.dsgallups.wintomac.test.codesign")
        );
        let cd = i.cdhash.clone().unwrap();
        assert_eq!(cd.len(), 40, "{cd}");
        assert!(i.team.is_none());
        // Re-signing unchanged content gives the same cdhash (shim stability, §11.2).
        sign_adhoc(&app, None).unwrap();
        assert_eq!(info(&app).unwrap().cdhash, Some(cd));
        // Without the link out of the bundle both forms pass --strict too.
        std::fs::remove_file(app.join("Contents/MacOS/ntdll.so")).unwrap();
        sign_adhoc(&app, None).unwrap();
        verify(&app, true).unwrap();
        verify_with_tool(&app, true).unwrap();
    }

    #[test]
    fn tampering_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let app = shim_like(dir.path());
        sign_adhoc(&app.join("Contents/MacOS/game"), None).unwrap();
        sign_adhoc(&app, None).unwrap();
        verify(&app, false).unwrap();
        let plist = app.join("Contents/Info.plist");
        let text = std::fs::read_to_string(&plist)
            .unwrap()
            .replace("</dict>", "<key>X</key><string>y</string></dict>");
        std::fs::write(&plist, text).unwrap();
        assert!(matches!(
            verify(&app, false),
            Err(CodesignError::Invalid { .. })
        ));
    }

    #[test]
    fn unsigned_and_unsupported() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("plain");
        std::fs::write(&f, b"#!/bin/sh\nexit 0\n").unwrap();
        assert!(matches!(
            verify(&f, false),
            Err(CodesignError::Unsigned { .. } | CodesignError::Invalid { .. })
        ));
        let dev = SigningIdentity::DeveloperId {
            team: "ABCDE12345".into(),
        };
        assert!(matches!(
            sign(&f, &dev, &SignOptions::default()),
            Err(CodesignError::Unsupported(_))
        ));
    }
}
