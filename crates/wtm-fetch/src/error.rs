//! `FetchError`, converted to `CoreError` at the core boundary.

use std::path::{Path, PathBuf};
use wtm_model::{CoreError, ErrorKind};
use wtm_store::StoreError;

/// Everything that can go wrong while fetching, checking, extracting or installing.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A transport failure (connection, timeout, TLS, a dropped body).
    #[error("{url}: {why}")]
    Network { url: String, why: String },
    #[error("{url}: HTTP {status}")]
    Status { url: String, status: u16 },
    /// Step 3: the archive is not the size the catalog pins.
    #[error("{url}: got {got} bytes, the catalog pins {want}")]
    Size { url: String, got: u64, want: u64 },
    /// Step 3: the archive does not hash to the catalog's sha256.
    #[error("{url}: sha256 {got}, the catalog pins {want}")]
    Digest {
        url: String,
        got: String,
        want: String,
    },
    /// Every URL was tried (upstream first, then mirrors).
    #[error("every URL failed: {}", .0.join("; "))]
    AllUrlsFailed(Vec<String>),
    /// Step 4: the pre-scan refused the archive (absolute path, `..`, a link out of the root, a
    /// device file, setuid/setgid, an expansion bomb, …).
    #[error("refused archive entry {entry:?}: {why}")]
    Hostile { entry: String, why: String },
    /// The archive could not be decoded.
    #[error("archive {}: {why}", path.display())]
    Archive { path: PathBuf, why: String },
    /// Step 6: a path the catalog names is not in the tree.
    #[error("{what} {path} is not in the extracted tree")]
    Layout { what: String, path: String },
    /// Step 6: a binary is not built for the catalog's `unix_arch`.
    #[error("{path}: Mach-O for {found}, the catalog says {want}")]
    Arch {
        path: String,
        found: String,
        want: String,
    },
    #[error("{0} is not in the catalog")]
    UnknownArtifact(String),
    /// Step 8: a registered prepare hook failed (the artifact stays installed; a rerun retries).
    #[error("prepare hook {hook}: {}", error.message)]
    Prepare { hook: String, error: CoreError },
    #[error("cancelled")]
    Cancelled,
    /// An injected failure (T2 chaos tests, `--features failpoints`).
    #[error("failpoint {0} fired")]
    Injected(&'static str),
}

impl FetchError {
    pub fn io(path: impl AsRef<Path>, source: std::io::Error) -> FetchError {
        FetchError::Io {
            path: path.as_ref().to_path_buf(),
            source,
        }
    }

    pub(crate) fn hostile(entry: impl Into<String>, why: impl Into<String>) -> FetchError {
        FetchError::Hostile {
            entry: entry.into(),
            why: why.into(),
        }
    }

    pub(crate) fn archive(path: &Path, why: impl std::fmt::Display) -> FetchError {
        FetchError::Archive {
            path: path.to_path_buf(),
            why: why.to_string(),
        }
    }

    /// ENOSPC somewhere below: the job becomes `Interrupted` and resumes once space is freed.
    pub fn is_disk_full(&self) -> bool {
        match self {
            FetchError::Store(e) => e.is_disk_full(),
            FetchError::Io { source, .. } => wtm_store::error::is_enospc(source),
            _ => false,
        }
    }
}

impl From<FetchError> for CoreError {
    fn from(e: FetchError) -> CoreError {
        let detail = e.to_string();
        if e.is_disk_full() && !matches!(e, FetchError::Store(StoreError::NoSpace { .. })) {
            return CoreError::new(
                ErrorKind::NoSpace,
                "The disk is full. Free some space, then resume.",
            )
            .with_detail(detail);
        }
        let err = match e {
            FetchError::Store(s) => return CoreError::from(s),
            FetchError::Prepare { error, .. } => return error,
            FetchError::Cancelled => return CoreError::cancelled(),
            FetchError::Io { .. } => {
                CoreError::internal("The data folder could not be read or written.")
            }
            FetchError::Network { .. }
            | FetchError::Status { .. }
            | FetchError::AllUrlsFailed(_) => {
                CoreError::network("The download failed. Check the connection and try again.")
            }
            FetchError::Size { .. } | FetchError::Digest { .. } => {
                CoreError::integrity("The downloaded file does not match the catalog's checksum.")
            }
            FetchError::Hostile { .. } | FetchError::Archive { .. } => {
                CoreError::integrity("The archive is damaged or unsafe to unpack.")
            }
            FetchError::Layout { .. } | FetchError::Arch { .. } => {
                CoreError::integrity("The unpacked files do not match what the catalog expects.")
            }
            FetchError::UnknownArtifact(id) => {
                CoreError::not_found(format!("{id} is not in the catalog."))
            }
            FetchError::Injected(_) => CoreError::internal("An injected test failure fired."),
        };
        err.with_detail(detail)
    }
}

/// `Result` with [`FetchError`].
pub type Result<T, E = FetchError> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        let k = |e: FetchError| CoreError::from(e).kind;
        assert_eq!(k(FetchError::AllUrlsFailed(vec![])), ErrorKind::Network);
        assert_eq!(
            k(FetchError::hostile("../x", "climbs out")),
            ErrorKind::Integrity
        );
        assert_eq!(
            k(FetchError::io("/x", std::io::Error::from_raw_os_error(28))),
            ErrorKind::NoSpace
        );
        assert!(CoreError::from(FetchError::Cancelled).is_cancellation());
        assert_eq!(
            k(FetchError::UnknownArtifact("runtime/x".into())),
            ErrorKind::NotFound
        );
    }

    /// A full disk is `NoSpace` (so the job manager makes the job `Interrupted`, resumable) from
    /// wherever it comes: a file write or the store's I/O (`SQLITE_FULL`: wtm-store's
    /// `errors_map_to_the_closed_kinds`).
    #[test]
    fn enospc_errors_are_a_full_disk_wherever_they_come_from() {
        let enospc = || std::io::Error::from_raw_os_error(28);
        for e in [
            FetchError::io("/d/downloads/x.part", enospc()),
            FetchError::Store(StoreError::io("/d/staging/x", enospc())),
            FetchError::io(
                "/d/x",
                std::io::Error::from(std::io::ErrorKind::StorageFull),
            ),
        ] {
            assert!(e.is_disk_full(), "{e}");
            let c = CoreError::from(e);
            assert_eq!(c.kind, ErrorKind::NoSpace);
            assert!(c.message.contains("resume"), "{}", c.message);
        }
        assert!(!FetchError::io("/x", std::io::Error::from_raw_os_error(13)).is_disk_full());
    }
}
