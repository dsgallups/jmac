//! wtm-fetch: resumable download, sha256 streaming, mirror failover, safe extraction
//!
//! Owner: Team Store (WP-1.1) (docs/MILESTONES.md). The surface is documented in
//! `docs/design/interfaces/wtm-fetch.md`.
//!
//! - [`download`]: `Range`/`If-Range` resume, hash while streaming, URLs in order, backoff
//!   (§8.1 steps 2–3).
//! - [`archive`]: the pre-scan and the safe extractor for tar.xz/gz/zst, tar, zip and single
//!   files (§8.1 steps 4–5).
//! - [`install`]: the install transaction, steps 1–8, with a failpoint after each step and the
//!   step-8 [`install::PrepareHook`]s that runtimes register (§8.1).
//! - [`import`]: `artifacts import-local` (adopt archives by sha256).
//! - [`spec`]: what the transaction needs from the catalog, per artifact.
//! - [`macho`]: the Mach-O architecture check of step 6.
#![forbid(unsafe_code)]

/// Places an injected failure (T2 chaos tests); compiled out without `--features failpoints`.
macro_rules! failpoint {
    ($name:literal) => {
        #[cfg(feature = "failpoints")]
        fail::fail_point!($name, |_| Err($crate::error::FetchError::Injected($name)));
    };
}

pub mod archive;
pub mod download;
pub mod error;
pub mod import;
pub mod install;
pub mod macho;
pub mod spec;
#[cfg(any(test, feature = "failpoints"))]
pub mod testserver;

pub use download::{FetchOptions, Fetched, Fetcher};
pub use error::{FetchError, Result};
pub use import::{ImportReport, import_local};
pub use install::{InstallOutcome, InstallRequest, Installer, PrepareHook};
pub use spec::{CatalogFile, InstallSpec};

/// The failpoint names (T2 chaos tests): one after each install step, plus the points inside a
/// download and a commit.
pub const FAILPOINTS: [&str; 13] = [
    "install::reserve",
    "install::fetch",
    "install::verify",
    "install::prescan",
    "install::extract",
    "install::post_verify",
    "install::commit",
    "install::prepare",
    "fetch::chunk_written",
    "fetch::before_rename",
    "store::commit::before_rename",
    "store::commit::renamed",
    "store::commit::read_only",
];

/// The dropped-connection failpoint (WP-3.6; contract-changes "Core: int/m3 before wave B" item 4,
/// MILESTONES calls it `fetch_drop_after_bytes`).
///
/// - **Configured with a byte count** (`failpoints::cfg(DROP_AFTER_BYTES, "1*return(1048576)")`),
///   it ends one download attempt's response body after exactly that many bytes of the attempt,
///   as a dropped connection does: the bytes stay in the `.part`, and the download takes its retry
///   path and resumes with `Range`/`If-Range`. It is read once per attempt, so `N*return(B)` drops
///   the first N attempts.
/// - **Unconfigured, or a plain `return`** (no count), it does nothing. It never raises
///   [`FetchError::Injected`], so it is not in [`FAILPOINTS`], whose loop expects that error.
/// - [`failpoints::drops_fired`] counts the attempts it ended, so a case can assert it fired: the
///   resumed download looks the same as one that never dropped.
/// - Compiled in only with `--features failpoints`.
pub const DROP_AFTER_BYTES: &str = "fetch::drop_after_bytes";

/// `fail`'s configuration functions, for the chaos tests in `wtm-it`.
#[cfg(feature = "failpoints")]
pub mod failpoints {
    pub use fail::{FailScenario, cfg, cfg_callback, remove};
    use std::sync::atomic::{AtomicU64, Ordering};

    static DROPS_FIRED: AtomicU64 = AtomicU64::new(0);

    /// How many download attempts [`crate::DROP_AFTER_BYTES`] has ended in this process.
    pub fn drops_fired() -> u64 {
        DROPS_FIRED.load(Ordering::Relaxed)
    }

    pub(crate) fn note_drop() {
        DROPS_FIRED.fetch_add(1, Ordering::Relaxed);
    }
}

/// Writes all of `buf` to `w`, which writes the file `path` (a `.part`, an extracted file). In
/// this crate's unit tests a full disk can be injected below a directory ([`full_disk`], the
/// `enospc_` tests); otherwise it is `write_all`.
pub(crate) fn write_all(
    w: &mut impl std::io::Write,
    path: &std::path::Path,
    buf: &[u8],
) -> std::io::Result<()> {
    #[cfg(test)]
    {
        let allowed = full_disk::allow(path, buf.len());
        if allowed < buf.len() {
            w.write_all(&buf[..allowed])?;
            w.flush()?;
            return Err(std::io::Error::from_raw_os_error(28)); // ENOSPC
        }
    }
    let _ = path;
    w.write_all(buf)
}

/// A full disk for the unit tests: writes through [`write_all`] below a directory fail with
/// ENOSPC once a byte budget is spent (the bytes that fit are written, as on a real disk).
#[cfg(test)]
pub(crate) mod full_disk {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static BUDGETS: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());

    fn budgets() -> std::sync::MutexGuard<'static, Vec<(PathBuf, u64)>> {
        BUDGETS.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Writes below `dir` fail once `bytes` more have been written there.
    pub(crate) fn after(dir: &Path, bytes: u64) {
        let mut b = budgets();
        b.retain(|(d, _)| d != dir);
        b.push((dir.to_path_buf(), bytes));
    }

    /// Space is back below `dir`.
    pub(crate) fn clear(dir: &Path) {
        budgets().retain(|(d, _)| d != dir);
    }

    /// How many of `want` bytes fit at `path`.
    pub(crate) fn allow(path: &Path, want: usize) -> usize {
        let mut b = budgets();
        match b.iter_mut().find(|(d, _)| path.starts_with(d)) {
            None => want,
            Some((_, left)) => {
                let n = usize::try_from(*left).unwrap_or(usize::MAX).min(want);
                *left -= n as u64;
                n
            }
        }
    }
}
