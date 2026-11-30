//! `StoreError`, converted to `CoreError` at the core boundary (ARCHITECTURE §3.3 "Errors").

use std::io;
use std::path::{Path, PathBuf};
use wtm_model::{Bytes, CoreError, ErrorKind};

/// Everything that can go wrong in the store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("state.sqlite: {0}")]
    Db(#[from] rusqlite::Error),
    /// A store file that does not parse (receipt, `tree.sha256`, a journal row).
    #[error("{}: {why}", path.display())]
    Corrupt { path: PathBuf, why: String },
    /// A file or database written by a build more than one schema ahead (§5 rule 6).
    #[error("{what} has schema {found}; this build reads {reads} and {reads_prev}")]
    SchemaTooNew {
        what: String,
        found: u32,
        reads: u32,
        reads_prev: u32,
    },
    /// A lock was not free within its deadline.
    #[error("{resource} is busy (locked by another job or process)")]
    Busy { resource: String },
    /// Free space minus the estimate is below the reserve (§5 "Storage").
    #[error("not enough free space: {required} needed (estimate plus reserve), {available} free")]
    NoSpace { required: Bytes, available: Bytes },
    #[error("{0} is not installed")]
    NotInstalled(String),
    /// Uninstall refused: something still uses the artifact (§8.5).
    #[error("{artifact} is in use: {}", referents.join(", "))]
    Referenced {
        artifact: String,
        referents: Vec<String>,
    },
    #[error("cancelled")]
    Cancelled,
    #[error("invalid {what}: {why}")]
    Invalid { what: String, why: String },
    /// An injected failure (T2 chaos tests, `--features failpoints`).
    #[error("failpoint {0} fired")]
    Injected(&'static str),
    /// A store accessor pre-declared by the M4 contracts (B2, B3) whose owner has not filled it
    /// yet: `what` is the accessor, `owner` the work package (`WP-4.1`).
    #[error("not implemented yet: {what} ({owner})")]
    NotYet {
        what: &'static str,
        owner: &'static str,
    },
    /// A request the user can fix, refused with a message for them (`library-folder add` of a
    /// folder inside the data root). → `InvalidInput`, the message as is.
    #[error("{0}")]
    Refused(String),
    /// The state forbids it (removing the default library folder). → `Conflict`, the message as
    /// is.
    #[error("{0}")]
    Conflict(String),
    /// What the request names does not exist (an unknown library folder id). → `NotFound`, the
    /// message as is.
    #[error("{0}")]
    Unknown(String),
}

impl StoreError {
    pub fn io(path: impl AsRef<Path>, source: io::Error) -> StoreError {
        StoreError::Io {
            path: path.as_ref().to_path_buf(),
            source,
        }
    }

    pub fn invalid(what: impl Into<String>, why: impl Into<String>) -> StoreError {
        StoreError::Invalid {
            what: what.into(),
            why: why.into(),
        }
    }

    /// The error of a pre-declared accessor that `owner` has not filled yet.
    pub fn not_yet(what: &'static str, owner: &'static str) -> StoreError {
        StoreError::NotYet { what, owner }
    }

    pub fn corrupt(path: impl AsRef<Path>, why: impl Into<String>) -> StoreError {
        StoreError::Corrupt {
            path: path.as_ref().to_path_buf(),
            why: why.into(),
        }
    }

    /// ENOSPC (or SQLITE_FULL) somewhere below this error: the job becomes `Interrupted`.
    pub fn is_disk_full(&self) -> bool {
        match self {
            StoreError::NoSpace { .. } => true,
            StoreError::Io { source, .. } => is_enospc(source),
            StoreError::Db(rusqlite::Error::SqliteFailure(e, _)) => {
                e.code == rusqlite::ErrorCode::DiskFull
            }
            _ => false,
        }
    }
}

/// Whether an I/O error is "no space left on device".
pub fn is_enospc(e: &io::Error) -> bool {
    e.raw_os_error() == Some(nix::errno::Errno::ENOSPC as i32)
        || e.kind() == io::ErrorKind::StorageFull
}

impl From<StoreError> for CoreError {
    fn from(e: StoreError) -> CoreError {
        let detail = e.to_string();
        let err = match &e {
            StoreError::NoSpace {
                required,
                available,
            } => return CoreError::no_space(*required, *available).with_detail(detail),
            _ if e.is_disk_full() => CoreError::new(
                ErrorKind::NoSpace,
                "The disk is full. Free some space, then resume.",
            ),
            StoreError::Io { .. } | StoreError::Db(_) => {
                CoreError::internal("The data folder could not be read or written.")
            }
            StoreError::Corrupt { .. } => {
                CoreError::integrity("A file in the data folder is damaged.")
            }
            StoreError::SchemaTooNew { .. } => {
                CoreError::unsupported("The data folder was written by a newer jmac. Update jmac.")
            }
            StoreError::Busy { .. } => {
                CoreError::busy("Another job is using this. Try again when it finishes.")
            }
            StoreError::NotInstalled(what) => {
                CoreError::not_found(format!("{what} is not installed."))
            }
            StoreError::Referenced { artifact, .. } => CoreError::conflict(format!(
                "{artifact} is still in use, so it cannot be removed."
            )),
            StoreError::Cancelled => return CoreError::cancelled(),
            StoreError::Invalid { .. } => CoreError::invalid_input("The request is not valid."),
            StoreError::Refused(m) => CoreError::invalid_input(m.clone()),
            StoreError::Conflict(m) => CoreError::conflict(m.clone()),
            StoreError::Unknown(m) => CoreError::not_found(m.clone()),
            StoreError::Injected(_) => CoreError::internal("An injected test failure fired."),
            // The same message and detail as the core's `not_implemented` marker.
            StoreError::NotYet { what, owner } => {
                return CoreError::unsupported(format!("Not implemented yet: {what}"))
                    .with_detail(format!("not-implemented; owner {owner}"))
                    .with_source(e);
            }
        };
        err.with_detail(detail).with_source(e)
    }
}

/// `Result` with [`StoreError`].
pub type Result<T, E = StoreError> = std::result::Result<T, E>;

/// Adds the path to an `io::Error`.
pub(crate) trait IoContext<T> {
    fn at(self, path: impl AsRef<Path>) -> Result<T>;
}

impl<T> IoContext<T> for io::Result<T> {
    fn at(self, path: impl AsRef<Path>) -> Result<T> {
        self.map_err(|e| StoreError::io(path, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_the_closed_kinds() {
        let full = StoreError::io("/x", io::Error::from_raw_os_error(28));
        assert!(full.is_disk_full());
        assert_eq!(CoreError::from(full).kind, ErrorKind::NoSpace);
        let e = CoreError::from(StoreError::NoSpace {
            required: Bytes(10),
            available: Bytes(5),
        });
        assert_eq!(e.kind, ErrorKind::NoSpace);
        assert_eq!(e.space.map(|s| s.required), Some(Bytes(10)));
        assert!(CoreError::from(StoreError::Cancelled).is_cancellation());
        assert_eq!(
            CoreError::from(StoreError::Busy {
                resource: "artifact-x".into()
            })
            .kind,
            ErrorKind::Busy
        );
        assert_eq!(
            CoreError::from(StoreError::Referenced {
                artifact: "runtime/x".into(),
                referents: vec!["prefix g-1".into()]
            })
            .kind,
            ErrorKind::Conflict
        );
        let sqlite_full = StoreError::Db(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
            Some("database or disk is full".into()),
        ));
        assert!(sqlite_full.is_disk_full());
        assert_eq!(CoreError::from(sqlite_full).kind, ErrorKind::NoSpace);
        for (e, kind) in [
            (
                StoreError::Refused("Pick a folder.".into()),
                ErrorKind::InvalidInput,
            ),
            (
                StoreError::Conflict("It stays.".into()),
                ErrorKind::Conflict,
            ),
            (
                StoreError::Unknown("No folder lf-9.".into()),
                ErrorKind::NotFound,
            ),
        ] {
            let m = e.to_string();
            let c = CoreError::from(e);
            assert_eq!((c.kind, c.message), (kind, m), "the message is the user's");
        }
        let e = CoreError::from(StoreError::not_yet("learned_put", "WP-4.1"));
        assert_eq!(e.kind, ErrorKind::Unsupported);
        assert_eq!(e.message, "Not implemented yet: learned_put");
        assert_eq!(e.detail.as_deref(), Some("not-implemented; owner WP-4.1"));
    }
}
