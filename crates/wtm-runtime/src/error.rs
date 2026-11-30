//! `RuntimeError`, converted to `CoreError` at the core boundary.

use std::path::PathBuf;
use wtm_model::CoreError;

/// What can go wrong while computing runtime facts or provisioning a runtime.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuntimeError {
    #[error("{id} is not in the catalog")]
    NotInCatalog { id: String },
    #[error("{id} is not installed (no committed tree at {path})")]
    NotInstalled { id: String, path: PathBuf },
    #[error("{runtime} requires {provider}, which is not installed")]
    ProviderNotInstalled { runtime: String, provider: String },
    #[error("{id}: {what} is missing at {path}")]
    MissingFile {
        id: String,
        what: &'static str,
        path: PathBuf,
    },
    #[error("{id}: requirement {env} must reach {name:?}, which is not a process this lane starts")]
    UnknownMustReach {
        id: String,
        env: String,
        name: String,
    },
    #[error("{id} needs macOS {needs} or later; this Mac runs {host}")]
    MacosTooOld {
        id: String,
        needs: String,
        host: String,
    },
    #[error("{id} is not offered by the {family} provider")]
    NotOffered { id: String, family: &'static str },
    #[error("{id}: {message}")]
    Model { id: String, message: String },
    /// The data root is too deep for Wine (CCR-3.6-5): `path` (the runtime's `kernel32.dll` under
    /// it) is longer than `max` characters, so `wineboot -i` would fail with `could not load
    /// kernel32.dll, status c0000135` and name nothing.
    #[error(
        "the data root is too deep for Wine: {id}'s kernel32.dll would be at {len} characters ({path}), and Wine boots only from {max} or fewer; move the data root (WINTOMAC_HOME) to a shorter path"
    )]
    DataRootTooDeep {
        id: String,
        path: PathBuf,
        len: usize,
        max: usize,
    },
    #[error("{0}")]
    Io(String),
}

impl From<RuntimeError> for CoreError {
    fn from(e: RuntimeError) -> CoreError {
        let msg = e.to_string();
        match e {
            RuntimeError::NotInCatalog { .. }
            | RuntimeError::NotInstalled { .. }
            | RuntimeError::ProviderNotInstalled { .. } => CoreError::not_found(msg),
            RuntimeError::MissingFile { .. } => CoreError::integrity(msg),
            RuntimeError::MacosTooOld { .. } | RuntimeError::NotOffered { .. } => {
                CoreError::unsupported(msg)
            }
            RuntimeError::UnknownMustReach { .. }
            | RuntimeError::Model { .. }
            | RuntimeError::DataRootTooDeep { .. } => CoreError::invalid_input(msg),
            RuntimeError::Io(_) => CoreError::internal(msg),
        }
    }
}
