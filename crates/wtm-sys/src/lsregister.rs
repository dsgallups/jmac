//! LaunchServices registration (`lsregister -f`) for shims and exports, and [`open_app`], which
//! opens a bundle through LaunchServices (WP-4.5.2: the Rosetta helper).
//!
//! Owner: WP-1.4 (Platform). Pre-declared empty by WP-0.1. [`open_app`]: WP-4.5.2 (Core).
//!
//! A shim must be registered before its first direct spawn, or the spawn can miss Game Mode
//! identification [M S04 §1.4]; R1 registered with `lsregister -f` and was identified 20/20
//! [M WP-0R.1]. [`register`] runs exactly that, bounded; [`unregister`] (`-u`) runs before a shim
//! or export is deleted. [`registered_paths`] asks LaunchServices in-process
//! (`LSCopyApplicationURLsForBundleIdentifier`) which bundles it knows for a bundle id.
//!
//! Measured [M WP-1.4]: a bundle under `/private/tmp` or `/private/var/folders` is registered
//! (`lsregister -dump` lists it) but never returned by that query, while the same bundle under
//! `~/…` is. Shims live in `$DATA/shims`, so this only shapes tests: they put bundles under the
//! target directory or `$DEV/it`, never in a temp dir.
//!
//! **Deleting a bundle does not reliably unregister it** (attended run 2; measured on macOS 26.6
//! for this fix): when the bundle's parent directory is deleted with it (a test case's directory
//! going away), `lsregister -dump` usually keeps listing the bundle ("Bundle node not found on
//! disk"): in about 225 of 230 observed attempts (this module's and `wtm-shim`'s tests, in the
//! fix, its review and a 40-run stress). In the other 5, LaunchServices dropped the entry by
//! itself before the first dump. When only the bundle directory goes, it often drops the entry
//! within about a second, but not always (it kept 4 of 11). `lsregister -u <path>` on a missing
//! path that is still listed removes the entry (exit 0); on a path it does not list it fails to
//! scan it (`-10814`, exit 1). So unregister first and delete second, and a remover that finds
//! the bundle gone still unregisters its path, whether or not LaunchServices still lists it.
//!
//! [`dump_bundle_paths`] reads every registered bundle path from the database (`lsregister -dump
//! Bundle`: about 1.6 s and 12 MB for ~870 bundles on an M4 Max). That is how a stale
//! registration is found, because the in-process query does not answer for a missing bundle.

use crate::spawn::{ToolError, run_tool};
use objc2_core_foundation::{CFArray, CFError, CFRetained, CFString, CFURL};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::time::Duration;

/// The `lsregister` tool inside LaunchServices.framework.
pub const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

/// Deadline of one `lsregister` run.
pub const DEADLINE: Duration = Duration::from_secs(60);

/// Deadline of one `lsregister -dump` (the Bundle table takes about 1.6 s).
pub const DUMP_DEADLINE: Duration = Duration::from_secs(30);

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    // LaunchServices/LSInfo.h (macOS 10.10+). Returns a retained CFArray of CFURLs, or NULL.
    fn LSCopyApplicationURLsForBundleIdentifier(
        bundle_id: &CFString,
        out_error: *mut *mut CFError,
    ) -> Option<NonNull<CFArray>>;
}

fn path_arg(bundle: &Path) -> Result<&str, ToolError> {
    bundle.to_str().ok_or_else(|| ToolError::Spawn {
        tool: "lsregister".into(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "bundle path is not UTF-8"),
    })
}

/// `lsregister -f <bundle>`: (re-)register a bundle even if its date did not change.
pub fn register(bundle: &Path) -> Result<(), ToolError> {
    run_tool(LSREGISTER, &["-f", path_arg(bundle)?], DEADLINE).map(|_| ())
}

/// `lsregister -u <bundle>`: forget a bundle (before deleting it). It also forgets a bundle whose
/// directory is already gone. A path LaunchServices does not list is [`ToolError::Failed`]
/// with [`NOT_REGISTERED`] in its stderr ([`is_not_registered`]).
pub fn unregister(bundle: &Path) -> Result<(), ToolError> {
    run_tool(LSREGISTER, &["-u", path_arg(bundle)?], DEADLINE).map(|_| ())
}

/// The status `lsregister -u` prints for a path LaunchServices does not list
/// (`kLSApplicationNotFoundErr`: "failed to scan <path>: -10814").
pub const NOT_REGISTERED: &str = "-10814";

/// Whether an [`unregister`] failure only means the path was not registered.
pub fn is_not_registered(e: &ToolError) -> bool {
    matches!(e, ToolError::Failed { stderr, .. } if stderr.contains(NOT_REGISTERED))
}

/// Every bundle path in the LaunchServices database, whether or not it still exists on disk
/// (`lsregister -dump Bundle`, or the whole `-dump` where the table name is not understood).
/// Each run is bounded by [`DUMP_DEADLINE`].
pub fn dump_bundle_paths() -> Result<Vec<PathBuf>, ToolError> {
    let out = match run_tool(LSREGISTER, &["-dump", "Bundle"], DUMP_DEADLINE) {
        Ok(c) if c.stdout.contains("\npath:") => c.stdout,
        Ok(_) | Err(ToolError::Failed { .. }) => {
            run_tool(LSREGISTER, &["-dump"], DUMP_DEADLINE)?.stdout
        }
        Err(e) => return Err(e),
    };
    Ok(parse_dump_paths(&out))
}

/// The `path:` values of an `lsregister -dump` text, in order, without the trailing unit id
/// (`path:   /Users/me/x.app (0x4914)` → `/Users/me/x.app`). Paths may contain spaces.
pub fn parse_dump_paths(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|l| l.strip_prefix("path:"))
        .map(str::trim)
        .map(|v| match v.rsplit_once(" (0x") {
            Some((p, id))
                if id
                    .strip_suffix(')')
                    .is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit())) =>
            {
                p
            }
            _ => v,
        })
        .filter(|p| p.starts_with('/'))
        .map(PathBuf::from)
        .collect()
}

/// `/usr/bin/open`: LaunchServices' own client, which opens a bundle as a double-click in Finder
/// does.
pub const OPEN: &str = "/usr/bin/open";

/// How long [`open_app`] waits for `open` to hand the bundle to LaunchServices. Opening an Intel
/// app on a Mac without Rosetta may keep `open` waiting on macOS's own "install Rosetta" dialog,
/// so a run that is still waiting then is no error ([`Opened::StillWaiting`]).
pub const OPEN_DEADLINE: Duration = Duration::from_secs(15);

/// What [`open_app`] saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// `open` exited 0: LaunchServices took the bundle.
    Done,
    /// `open` had not finished at [`OPEN_DEADLINE`] (for example while macOS shows a dialog about
    /// the bundle); it was ended, and whatever LaunchServices shows stays up.
    StillWaiting,
    /// LaunchServices answered `kLSNoRosettaEnvironmentErr` ([`NO_ROSETTA`]): the bundle needs
    /// Rosetta, which this Mac lacks. A double-click in Finder gets the same answer while macOS
    /// offers to install Rosetta, so this is the expected outcome on such a Mac, not a refusal
    /// (unmeasured: every Mac this ran on had Rosetta).
    NeedsRosetta,
}

/// `kLSNoRosettaEnvironmentErr`, as `open` prints it (`… failed with error -10665 …`).
pub const NO_ROSETTA: &str = "-10665";

/// What one bounded `open` run means for [`open_app`]: exit 0 is [`Opened::Done`], the deadline
/// [`Opened::StillWaiting`], a refusal naming [`NO_ROSETTA`] [`Opened::NeedsRosetta`]; any other
/// failure stays an error.
pub fn classify_open<T>(r: Result<T, ToolError>) -> Result<Opened, ToolError> {
    match r {
        Ok(_) => Ok(Opened::Done),
        Err(ToolError::TimedOut { .. }) => Ok(Opened::StillWaiting),
        Err(ToolError::Failed { stderr, stdout, .. })
            if stderr.contains(NO_ROSETTA) || stdout.contains(NO_ROSETTA) =>
        {
            Ok(Opened::NeedsRosetta)
        }
        Err(e) => Err(e),
    }
}

/// Opens the application bundle `bundle` through LaunchServices (`/usr/bin/open <bundle>`, no
/// `-W`, bounded by [`OPEN_DEADLINE`]), so macOS treats it as a double-click in Finder: for an
/// x86_64-only bundle on a Mac without Rosetta, that is macOS's own offer to install Rosetta
/// (WP-4.5.2, CCR-1.9-2; unmeasured here, every Mac this ran on had Rosetta). A path that is not a
/// directory is refused before anything runs; `open`'s own refusal is [`ToolError::Failed`] with
/// its stderr, except the no-Rosetta answer ([`Opened::NeedsRosetta`], [`classify_open`]).
pub fn open_app(bundle: &Path) -> Result<Opened, ToolError> {
    let refuse = |why: &str| ToolError::Spawn {
        tool: "open".into(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidInput, why.to_owned()),
    };
    if !bundle.is_dir() {
        return Err(refuse("the bundle is not a directory"));
    }
    let arg = bundle
        .to_str()
        .ok_or_else(|| refuse("bundle path is not UTF-8"))?;
    classify_open(run_tool(OPEN, &[arg], OPEN_DEADLINE))
}

/// The bundles LaunchServices knows for `bundle_id` (empty when none).
pub fn registered_paths(bundle_id: &str) -> Vec<PathBuf> {
    let id = CFString::from_str(bundle_id);
    // SAFETY: a valid CFString; a null error out-pointer is allowed.
    let raw = unsafe { LSCopyApplicationURLsForBundleIdentifier(&id, std::ptr::null_mut()) };
    let Some(raw) = raw else {
        return Vec::new();
    };
    // SAFETY: the function follows the Create rule: we own one reference.
    let arr: CFRetained<CFArray> = unsafe { CFRetained::from_raw(raw) };
    // SAFETY: the array holds CFURLs.
    let urls: &CFArray<CFURL> = unsafe { arr.cast_unchecked() };
    urls.iter().filter_map(|u| u.to_file_path()).collect()
}

/// Whether LaunchServices has `bundle` registered under `bundle_id` (paths compared after
/// resolving symlinks, so `/var/…` and `/private/var/…` match).
pub fn is_registered(bundle_id: &str, bundle: &Path) -> bool {
    let want = std::fs::canonicalize(bundle).unwrap_or_else(|_| bundle.to_path_buf());
    registered_paths(bundle_id).iter().any(|p| {
        let p = p.as_path();
        let p = p
            .to_str()
            .map(|s| s.trim_end_matches('/'))
            .map(Path::new)
            .unwrap_or(p);
        std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()) == want
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal app bundle (a signed copy of `/usr/bin/true`) under a test-only bundle id.
    fn bundle(dir: &Path, id: &str) -> PathBuf {
        let app = dir.join("WtmLsTest.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleExecutable</key><string>wtmlstest</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleName</key><string>jmac LS test</string>
<key>LSBackgroundOnly</key><true/>
</dict></plist>"#
            ),
        )
        .unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/wtmlstest")).unwrap();
        crate::codesign::sign_adhoc(&app, None).unwrap();
        app
    }

    /// A scratch directory LaunchServices answers queries for (not a temp dir; see above).
    pub(crate) fn ls_visible_dir() -> tempfile::TempDir {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/wtm-sys-ls");
        std::fs::create_dir_all(&base).unwrap();
        tempfile::Builder::new()
            .prefix("ls-")
            .tempdir_in(base)
            .unwrap()
    }

    /// `open_app`'s refusals: nothing is opened (no LaunchServices launch runs in tests).
    #[test]
    fn open_app_refuses_what_is_not_a_bundle_directory() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("Missing.app");
        let file = dir.path().join("File.app");
        std::fs::write(&file, "not a bundle").unwrap();
        for p in [&missing, &file] {
            match open_app(p) {
                Err(ToolError::Spawn { tool, source }) => {
                    assert_eq!(tool, "open");
                    assert_eq!(source.kind(), std::io::ErrorKind::InvalidInput, "{p:?}");
                }
                other => panic!("{p:?}: {other:?}"),
            }
        }
    }

    /// What an `open` run means: the no-Rosetta answer is macOS offering the install, any other
    /// refusal stays an error (no LaunchServices launch runs here).
    #[test]
    fn open_outcomes_treat_no_rosetta_as_macos_asking() {
        let failed = |stderr: &str| ToolError::Failed {
            tool: "open".into(),
            status: "exit status: 1".into(),
            stdout: String::new(),
            stderr: stderr.into(),
        };
        assert_eq!(classify_open(Ok(())).unwrap(), Opened::Done);
        let timed_out = ToolError::TimedOut {
            tool: "open".into(),
            after: OPEN_DEADLINE,
        };
        assert_eq!(
            classify_open::<()>(Err(timed_out)).unwrap(),
            Opened::StillWaiting
        );
        let no_rosetta = failed(
            "The application cannot be opened because it needs Rosetta. \
             LSOpenURLsWithRole() failed with error -10665 for the file /x.app.",
        );
        assert_eq!(
            classify_open::<()>(Err(no_rosetta)).unwrap(),
            Opened::NeedsRosetta
        );
        let other = failed("LSOpenURLsWithRole() failed with error -10810 for the file /x.app.");
        assert!(matches!(
            classify_open::<()>(Err(other)),
            Err(ToolError::Failed { .. })
        ));
    }

    #[test]
    fn register_query_unregister() {
        let dir = ls_visible_dir();
        let id = format!(
            "io.github.dsgallups.wintomac.test.ls{}",
            crate::procinfo::now_micros()
        );
        let app = bundle(dir.path(), &id);
        assert!(registered_paths(&id).is_empty());
        register(&app).unwrap();
        let registered = is_registered(&id, &app);
        let paths = registered_paths(&id);
        unregister(&app).unwrap();
        assert!(registered, "{paths:?}");
        assert!(!is_registered(&id, &app), "{:?}", registered_paths(&id));
        // A missing bundle is a tool failure, not a hang.
        let err = register(&dir.path().join("Missing.app"));
        assert!(err.is_err() || !is_registered(&id, &dir.path().join("Missing.app")));
    }

    #[test]
    fn dump_paths_are_parsed_with_spaces_and_without_unit_ids() {
        let text = "\
--------------------------------------------------------------------------------
bundle id:                  R1 d3d11tri (0x3714)
path:                       /Users/me/Library/Application Support/wintomac-dev/m0r/r1/shims/d3d11tri-67e29fb3.app (0x4914)
directory:                  ~/Library
--------------------------------------------------------------------------------
bundle id:                  wintomac (0x3334)
Bundle node not found on disk: Error Domain=NSOSStatusErrorDomain Code=-43
path:                       /Volumes/dmg.3S3Yma/wintomac.app (0x4514)
  path:                     /indented/is/not/a/record.app (0x1)
path:                       /no/unit id.app
path:                       /odd (0xzz).app (0x1f)
path:                       relative/x.app (0x2)
";
        assert_eq!(
            parse_dump_paths(text),
            [
                "/Users/me/Library/Application Support/wintomac-dev/m0r/r1/shims/d3d11tri-67e29fb3.app",
                "/Volumes/dmg.3S3Yma/wintomac.app",
                "/no/unit id.app",
                "/odd (0xzz).app",
            ]
            .map(PathBuf::from)
        );
    }

    /// The fact the shim writer's `remove` relies on: deleting a registered bundle together with
    /// its parent directory (as a test case's directory is deleted) usually leaves it in the
    /// database, `unregister` of the missing path takes it out, and `unregister` of a path
    /// LaunchServices never knew fails.
    ///
    /// LaunchServices now and then drops such a bundle by itself before it is unregistered (see
    /// the module doc). That attempt cannot show the fact, so it is redone with a fresh bundle,
    /// up to `ATTEMPTS` times; past that the test reports itself inconclusive. A second bundle
    /// stays registered and on disk throughout, so a dump that reads nothing cannot pass for a
    /// dropped entry.
    #[test]
    fn a_deleted_bundle_stays_registered_until_unregistered() {
        const ATTEMPTS: u32 = 5;
        /// Unregisters whatever the test does (a no-op `-10814` once it is gone).
        struct Forget(PathBuf);
        impl Drop for Forget {
            fn drop(&mut self) {
                let _ = unregister(&self.0);
            }
        }
        let dir = ls_visible_dir();
        // The database holds resolved paths (no `..` from CARGO_MANIFEST_DIR).
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let stamp = crate::procinfo::now_micros();
        let live = bundle(
            &root.join("live"),
            &format!("io.github.dsgallups.wintomac.test.lslive{stamp}"),
        );
        register(&live).unwrap();
        let _forget_live = Forget(live.clone());
        let mut took = Duration::ZERO;
        let mut shown = false;
        for attempt in 1..=ATTEMPTS {
            let case = root.join(format!("case{attempt}"));
            let id = format!("io.github.dsgallups.wintomac.test.lsdel{stamp}n{attempt}");
            let app = bundle(&case, &id);
            register(&app).unwrap();
            let _forget = Forget(app.clone());
            std::fs::remove_dir_all(&case).unwrap();
            let t0 = std::time::Instant::now();
            let after_delete = dump_bundle_paths().unwrap();
            took = took.max(t0.elapsed());
            let forgot = unregister(&app);
            let after_unregister = dump_bundle_paths().unwrap();
            eprintln!(
                "attempt {attempt}: lsregister -dump: {} bundle paths in {:?}",
                after_delete.len(),
                t0.elapsed()
            );
            assert!(after_delete.contains(&live), "a dump lists a live bundle");
            assert!(
                after_unregister.contains(&live),
                "a dump lists a live bundle"
            );
            assert!(!after_unregister.contains(&app), "unregistered by its path");
            let listed = after_delete.contains(&app);
            match forgot {
                Ok(()) if listed => {
                    shown = true;
                    break;
                }
                // LaunchServices dropped it by itself: before the dump (not listed), or between
                // the dump and `unregister` (-10814). Lenient on a success the dump did not
                // foresee; the live bundle above already shows that the dump reads the database.
                Ok(()) => {}
                Err(e) if is_not_registered(&e) => {}
                Err(e) => panic!("unregister of a deleted bundle: {e:?}"),
            }
            eprintln!(
                "attempt {attempt}: LaunchServices dropped the deleted bundle by itself (listed \
                 after the delete: {listed}); retrying with a fresh bundle"
            );
        }
        if !shown {
            eprintln!(
                "INCONCLUSIVE: LaunchServices dropped the deleted bundle by itself in all \
                 {ATTEMPTS} attempts"
            );
        }
        let never = unregister(&root.join("Never.app"));
        assert!(never.as_ref().is_err_and(is_not_registered), "{never:?}");
        assert!(took < DUMP_DEADLINE);
    }
}
