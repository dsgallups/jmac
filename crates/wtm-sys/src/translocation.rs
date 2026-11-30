//! `SecTranslocateIsTranslocatedURL`: detect App Translocation at start (§24), and the "Drag
//! jmac to Applications" decision.
//!
//! Owner: WP-3.8 (Export). Pre-declared empty by WP-0.1.
//!
//! - **Why.** A quarantined app opened from `~/Downloads` (or a disk image) without being moved
//!   runs from a read-only randomized mount (`…/AppTranslocation/<uuid>/d/jmac.app`). That
//!   breaks the sidecar paths, the `wintomac://` registration and the `$DATA/bin` CLI copy that
//!   linked exports run (§15.5), so the app asks the user to drag it into Applications.
//! - **Detection** asks Security.framework: [`is_translocated`] and [`original_path`] call
//!   `SecTranslocateIsTranslocatedURL` and `SecTranslocateCreateOriginalPathForURL`
//!   (`Security/SecTranslocate.h`, exported since macOS 10.12, not in the public SDK headers).
//!   They are resolved with `dlsym` at first use rather than linked, so a macOS without them
//!   still starts; [`status`] then falls back to the path shape ([`looks_translocated`]).
//! - **Never for a local copy.** [`move_prompt`] returns [`MovePrompt::None`] for every copy
//!   that is not translocated. Dev builds are never quarantined, so they are never translocated
//!   and never see the note (§24 "Dev builds").
//! - **jmac never moves, copies or relaunches itself** (WP-4.5.8). Measured 2026-11-29 on macOS
//!   27.2.1: a move the app makes itself does not end translocation, a move the user makes in
//!   Finder does. So a translocated copy gets one note, [`MovePrompt::DragInFinder`], and
//!   nothing here touches the bundle or its extended attributes (CLAUDE.md hard rule 3).

use objc2_core_foundation::{CFError, CFRetained, CFURL};
use std::ffi::{CStr, c_void};
use std::path::{Component, Path, PathBuf};
use std::ptr::NonNull;
use std::sync::OnceLock;

/// Where the two functions live.
const SECURITY: &CStr = c"/System/Library/Frameworks/Security.framework/Security";

/// `Boolean SecTranslocateIsTranslocatedURL(CFURLRef path, bool *isTranslocated,
/// CFErrorRef *error)`.
type IsTranslocatedFn = unsafe extern "C" fn(
    path: *const CFURL,
    translocated: *mut bool,
    error: *mut *mut CFError,
) -> u8;

/// `CFURLRef SecTranslocateCreateOriginalPathForURL(CFURLRef translocatedPath,
/// CFErrorRef *error)` (Create rule).
type OriginalPathFn =
    unsafe extern "C" fn(path: *const CFURL, error: *mut *mut CFError) -> *const CFURL;

struct Spi {
    is_translocated: IsTranslocatedFn,
    original: Option<OriginalPathFn>,
}

/// The two functions, resolved once (`None` when Security.framework does not export them).
fn spi() -> Option<&'static Spi> {
    static SPI: OnceLock<Option<Spi>> = OnceLock::new();
    SPI.get_or_init(|| {
        // SAFETY: dlopen of a system framework by a NUL-terminated path. The handle is kept for
        // the life of the process (Security.framework is loaded by every app anyway).
        let handle = unsafe { libc::dlopen(SECURITY.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: dlsym on a live handle with a NUL-terminated name.
        let sym = |name: &CStr| unsafe { libc::dlsym(handle, name.as_ptr()) };
        let is = sym(c"SecTranslocateIsTranslocatedURL");
        if is.is_null() {
            return None;
        }
        let orig = sym(c"SecTranslocateCreateOriginalPathForURL");
        Some(Spi {
            // SAFETY: the exported symbol has exactly this C signature (SecTranslocate.h).
            is_translocated: unsafe { std::mem::transmute::<*mut c_void, IsTranslocatedFn>(is) },
            original: (!orig.is_null()).then(|| {
                // SAFETY: as above.
                unsafe { std::mem::transmute::<*mut c_void, OriginalPathFn>(orig) }
            }),
        })
    })
    .as_ref()
}

/// A detection problem.
#[derive(Debug, thiserror::Error)]
pub enum TranslocationError {
    #[error("{0} cannot be a file URL")]
    BadPath(String),
    #[error("Security.framework does not export SecTranslocate on this macOS")]
    Unavailable,
    #[error("{function} failed for {path} (CFError code {code})")]
    Failed {
        function: &'static str,
        path: String,
        code: isize,
    },
}

fn url(path: &Path) -> Result<CFRetained<CFURL>, TranslocationError> {
    CFURL::from_file_path(path)
        .ok_or_else(|| TranslocationError::BadPath(path.display().to_string()))
}

/// Takes ownership of an out-parameter `CFError` (if one was set) and returns its code.
fn take_error(e: *mut CFError) -> isize {
    match NonNull::new(e) {
        // SAFETY: an out-parameter CFError follows the Create rule: we own one reference.
        Some(e) => unsafe { CFRetained::from_raw(e) }.code(),
        None => 0,
    }
}

/// `SecTranslocateIsTranslocatedURL(path)`.
pub fn is_translocated(path: &Path) -> Result<bool, TranslocationError> {
    let spi = spi().ok_or(TranslocationError::Unavailable)?;
    let u = url(path)?;
    let mut translocated = false;
    let mut error: *mut CFError = std::ptr::null_mut();
    // SAFETY: a valid CFURL and valid out-pointers; the function does not keep them.
    let ok = unsafe { (spi.is_translocated)(&*u, &mut translocated, &mut error) };
    let code = take_error(error);
    if ok == 0 {
        return Err(TranslocationError::Failed {
            function: "SecTranslocateIsTranslocatedURL",
            path: path.display().to_string(),
            code,
        });
    }
    Ok(translocated)
}

/// `SecTranslocateCreateOriginalPathForURL(path)`: where a translocated bundle really is (for a
/// path that is not translocated, the path itself).
pub fn original_path(path: &Path) -> Result<PathBuf, TranslocationError> {
    let f = spi()
        .and_then(|s| s.original)
        .ok_or(TranslocationError::Unavailable)?;
    let u = url(path)?;
    let mut error: *mut CFError = std::ptr::null_mut();
    // SAFETY: a valid CFURL and a valid out-pointer.
    let raw = unsafe { f(&*u, &mut error) };
    let code = take_error(error);
    let failed = || TranslocationError::Failed {
        function: "SecTranslocateCreateOriginalPathForURL",
        path: path.display().to_string(),
        code,
    };
    let raw = NonNull::new(raw.cast_mut()).ok_or_else(failed)?;
    // SAFETY: the function follows the Create rule: we own one reference.
    let original = unsafe { CFRetained::from_raw(raw) };
    original.to_file_path().ok_or_else(failed)
}

/// Whether `path` has the shape of a translocated bundle: a component `AppTranslocation`, then a
/// UUID, then `d` (`/private/var/folders/…/T/AppTranslocation/<UUID>/d/jmac.app`). Only the
/// fallback when the SPI is missing; [`is_translocated`] is the authority.
pub fn looks_translocated(path: &Path) -> bool {
    let parts: Vec<&str> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    parts.windows(3).any(|w| {
        w[0] == "AppTranslocation"
            && w[1].len() == 36
            && w[1].chars().enumerate().all(|(i, c)| {
                if [8, 13, 18, 23].contains(&i) {
                    c == '-'
                } else {
                    c.is_ascii_hexdigit()
                }
            })
            && w[2] == "d"
    })
}

/// Where a bundle runs from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Translocation {
    /// From where it is on disk (every local and dev build).
    NotTranslocated,
    /// From a read-only randomized mount. `original` is the real bundle (`None` when macOS
    /// could not say).
    Translocated { original: Option<PathBuf> },
}

/// How [`status`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detection {
    /// `SecTranslocateIsTranslocatedURL`.
    Security,
    /// The path shape, because the SPI is missing.
    PathShape,
}

/// Whether `bundle` (an `.app`) runs translocated, and from where.
pub fn status(bundle: &Path) -> Result<(Translocation, Detection), TranslocationError> {
    match is_translocated(bundle) {
        Ok(false) => Ok((Translocation::NotTranslocated, Detection::Security)),
        Ok(true) => Ok((
            Translocation::Translocated {
                original: original_path(bundle).ok().filter(|o| o != bundle),
            },
            Detection::Security,
        )),
        Err(TranslocationError::Unavailable) => Ok((
            if looks_translocated(bundle) {
                Translocation::Translocated { original: None }
            } else {
                Translocation::NotTranslocated
            },
            Detection::PathShape,
        )),
        Err(e) => Err(e),
    }
}

/// The `.app` whose `Contents/MacOS/` holds `exe` (`None` for a binary outside a bundle: the
/// CLI, tests).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let is_app = app.extension().is_some_and(|e| e == "app");
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app)
        .then(|| app.to_path_buf())
}

/// The bundle of the running executable.
pub fn current_bundle() -> Option<PathBuf> {
    bundle_of(&std::env::current_exe().ok()?)
}

// ---------------------------------------------------------------------------------------------
// The note

/// What the app shows at start (§24 "Translocation").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovePrompt {
    /// Nothing: always the answer for a copy that is not translocated.
    None,
    /// "Drag jmac to Applications": the one note of a translocated copy. "Show in Finder"
    /// reveals `original` when macOS said where it is.
    DragInFinder { original: Option<PathBuf> },
}

/// The decision: a copy that is not translocated gets nothing, a translocated one the note.
pub fn move_prompt(status: &Translocation) -> MovePrompt {
    match status {
        Translocation::NotTranslocated => MovePrompt::None,
        Translocation::Translocated { original } => MovePrompt::DragInFinder {
            original: original.clone(),
        },
    }
}

/// [`move_prompt`] for `bundle` (the running `.app`).
pub fn decide(bundle: &Path) -> Result<MovePrompt, TranslocationError> {
    let (status, _) = status(bundle)?;
    Ok(move_prompt(&status))
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "4D4C3D7C-2B1A-4F8E-9C3D-1A2B3C4D5E6F";

    fn translocated_path() -> PathBuf {
        PathBuf::from(format!(
            "/private/var/folders/zz/abc/T/AppTranslocation/{UUID}/d/jmac.app"
        ))
    }

    /// A minimal `.app` (an unsigned copy of `/usr/bin/true`).
    fn fake_app(dir: &Path, name: &str) -> PathBuf {
        let app = dir.join(name);
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), "<plist/>").unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/wintomac-app")).unwrap();
        app
    }

    #[test]
    fn translocation_spi_resolves_on_this_macos() {
        assert!(
            spi().is_some(),
            "SecTranslocateIsTranslocatedURL is not exported"
        );
        assert!(spi().is_some_and(|s| s.original.is_some()));
    }

    /// Local copies (a temp bundle, this test binary, a system app) are never translocated, and
    /// the original of a plain path is the path itself.
    #[test]
    fn translocation_local_copies_are_not_translocated() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path(), "jmac.app");
        let exe = std::env::current_exe().unwrap();
        for p in [
            app.as_path(),
            tmp.path(),
            exe.as_path(),
            Path::new("/System/Applications/Calculator.app"),
        ] {
            assert!(!is_translocated(p).unwrap(), "{}", p.display());
        }
        assert_eq!(
            status(&app).unwrap(),
            (Translocation::NotTranslocated, Detection::Security)
        );
        let orig = original_path(&app).unwrap();
        assert_eq!(
            std::fs::canonicalize(orig.to_str().unwrap().trim_end_matches('/')).unwrap(),
            std::fs::canonicalize(&app).unwrap()
        );
        // A path that does not exist is not translocated either (or an error, never "yes").
        assert!(!is_translocated(&tmp.path().join("missing.app")).unwrap_or(false));
    }

    #[test]
    fn translocation_path_shape_fallback() {
        assert!(looks_translocated(&translocated_path()));
        assert!(looks_translocated(
            &translocated_path().join("Contents/MacOS/x")
        ));
        for p in [
            "/Applications/jmac.app",
            "/Users/u/Downloads/jmac.app",
            "/private/var/folders/zz/abc/T/AppTranslocation/not-a-uuid/d/jmac.app",
            &format!("/x/AppTranslocation/{UUID}/e/jmac.app"),
        ] {
            assert!(!looks_translocated(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn translocation_bundle_of_the_executable() {
        assert_eq!(
            bundle_of(Path::new(
                "/Applications/jmac.app/Contents/MacOS/wintomac-app"
            )),
            Some(PathBuf::from("/Applications/jmac.app"))
        );
        assert_eq!(bundle_of(Path::new("/d/bin/jmac")), None);
        assert_eq!(bundle_of(Path::new("/A.app/Contents/Resources/x")), None);
        // The test binary is not in a bundle.
        assert_eq!(current_bundle(), None);
    }

    /// The note never shows for a copy that is not translocated.
    #[test]
    fn translocation_prompt_never_shows_for_a_non_translocated_copy() {
        assert_eq!(
            move_prompt(&Translocation::NotTranslocated),
            MovePrompt::None
        );
        // And against the real file system, for a local bundle.
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path(), "jmac.app");
        assert_eq!(decide(&app).unwrap(), MovePrompt::None);
    }

    /// A translocated copy always gets the one note, with the original when macOS names it.
    #[test]
    fn translocation_prompt_asks_for_the_drag_with_and_without_a_known_original() {
        // Wherever the original is, Applications included: jmac never judges the place.
        for original in ["/Users/u/Downloads/jmac.app", "/Applications/jmac.app"] {
            let original = PathBuf::from(original);
            assert_eq!(
                move_prompt(&Translocation::Translocated {
                    original: Some(original.clone())
                }),
                MovePrompt::DragInFinder {
                    original: Some(original)
                }
            );
        }
        assert_eq!(
            move_prompt(&Translocation::Translocated { original: None }),
            MovePrompt::DragInFinder { original: None }
        );
    }
}
