//! `CoreError` and its closed `ErrorKind` (ARCHITECTURE §3.3 "Errors").
//!
//! Each crate defines its own `thiserror` enum and converts it into `CoreError` at the core
//! boundary. `ErrorKind` is closed (no `#[non_exhaustive]`): the UI has copy and a next action for
//! every kind (`app/src/lib/strings/en.json`), and a test checks none is missing. IPC sends
//! `{ kind, message, detail, space }`, which is exactly `CoreError`'s serde shape (the `source`
//! chain stays in the process).

use crate::Bytes;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

/// What went wrong, in the terms the user and the UI act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum ErrorKind {
    NotFound,
    InvalidInput,
    Conflict,
    Busy,
    /// The user must act (log in, approve a prompt, import GPTK). CLI exit code 4.
    NeedsUserAction,
    Network,
    /// Free space minus the estimate is below the reserve, or ENOSPC mid-step (§5 "Storage").
    NoSpace,
    /// A digest, signature or layout check failed.
    Integrity,
    Unsupported,
    Timeout,
    Internal,
}

impl ErrorKind {
    pub const ALL: [ErrorKind; 11] = [
        ErrorKind::NotFound,
        ErrorKind::InvalidInput,
        ErrorKind::Conflict,
        ErrorKind::Busy,
        ErrorKind::NeedsUserAction,
        ErrorKind::Network,
        ErrorKind::NoSpace,
        ErrorKind::Integrity,
        ErrorKind::Unsupported,
        ErrorKind::Timeout,
        ErrorKind::Internal,
    ];

    /// The serde name (`notFound`), also the string-catalog key suffix.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorKind::NotFound => "notFound",
            ErrorKind::InvalidInput => "invalidInput",
            ErrorKind::Conflict => "conflict",
            ErrorKind::Busy => "busy",
            ErrorKind::NeedsUserAction => "needsUserAction",
            ErrorKind::Network => "network",
            ErrorKind::NoSpace => "noSpace",
            ErrorKind::Integrity => "integrity",
            ErrorKind::Unsupported => "unsupported",
            ErrorKind::Timeout => "timeout",
            ErrorKind::Internal => "internal",
        }
    }

    /// The CLI value of `error=` (snake_case, `docs/design/interfaces/cli.md`). The core adds the
    /// markers `not_implemented` and `cancelled`, which are not kinds.
    pub fn key(self) -> &'static str {
        match self {
            ErrorKind::NotFound => "not_found",
            ErrorKind::InvalidInput => "invalid_input",
            ErrorKind::Conflict => "conflict",
            ErrorKind::Busy => "busy",
            ErrorKind::NeedsUserAction => "needs_user_action",
            ErrorKind::Network => "network",
            ErrorKind::NoSpace => "no_space",
            ErrorKind::Integrity => "integrity",
            ErrorKind::Unsupported => "unsupported",
            ErrorKind::Timeout => "timeout",
            ErrorKind::Internal => "internal",
        }
    }

    /// The CLI exit code (§16.5): 4 for "needs user action", 1 for every other failure. (2 is
    /// clap's usage error and 3 "not implemented"; neither comes from a `CoreError`.)
    pub fn exit_code(self) -> u8 {
        match self {
            ErrorKind::NeedsUserAction => 4,
            _ => 1,
        }
    }

    /// Whether retrying the same operation unchanged may succeed (a job's `retryable` default).
    pub fn is_transient(self) -> bool {
        matches!(
            self,
            ErrorKind::Network | ErrorKind::Busy | ErrorKind::Timeout | ErrorKind::NoSpace
        )
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The numbers a `NoSpace` error shows the user: what the job needs and what is free (§5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SpaceShortfall {
    /// The job's estimate plus the reserve.
    pub required: Bytes,
    pub available: Bytes,
}

/// The core-boundary error.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CoreError {
    pub kind: ErrorKind,
    /// One sentence for the user (no paths with the username, no tokens).
    pub message: String,
    /// Technical detail for "Copy diagnostics".
    pub detail: Option<String>,
    /// Set on `NoSpace`.
    pub space: Option<SpaceShortfall>,
    /// The underlying error, for logs. Never serialised.
    #[serde(skip)]
    pub source: Option<Arc<dyn std::error::Error + Send + Sync + 'static>>,
    /// Marks the error a step returns after observing cancellation; the `JobManager` maps it to
    /// `JobState::Cancelled` (cancellation is not an `ErrorKind`). Never serialised.
    #[serde(skip)]
    cancelled: bool,
}

impl CoreError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> CoreError {
        CoreError {
            kind,
            message: message.into(),
            detail: None,
            space: None,
            source: None,
            cancelled: false,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> CoreError {
        self.detail = Some(detail.into());
        self
    }

    pub fn with_source(
        mut self,
        source: impl std::error::Error + Send + Sync + 'static,
    ) -> CoreError {
        self.source = Some(Arc::new(source));
        self
    }

    pub fn not_found(message: impl Into<String>) -> CoreError {
        CoreError::new(ErrorKind::NotFound, message)
    }

    pub fn invalid_input(message: impl Into<String>) -> CoreError {
        CoreError::new(ErrorKind::InvalidInput, message)
    }

    pub fn conflict(message: impl Into<String>) -> CoreError {
        CoreError::new(ErrorKind::Conflict, message)
    }

    pub fn busy(message: impl Into<String>) -> CoreError {
        CoreError::new(ErrorKind::Busy, message)
    }

    pub fn needs_user_action(message: impl Into<String>) -> CoreError {
        CoreError::new(ErrorKind::NeedsUserAction, message)
    }

    pub fn network(message: impl Into<String>) -> CoreError {
        CoreError::new(ErrorKind::Network, message)
    }

    pub fn integrity(message: impl Into<String>) -> CoreError {
        CoreError::new(ErrorKind::Integrity, message)
    }

    pub fn unsupported(message: impl Into<String>) -> CoreError {
        CoreError::new(ErrorKind::Unsupported, message)
    }

    pub fn timeout(message: impl Into<String>) -> CoreError {
        CoreError::new(ErrorKind::Timeout, message)
    }

    pub fn internal(message: impl Into<String>) -> CoreError {
        CoreError::new(ErrorKind::Internal, message)
    }

    /// The space preflight refusal (§5 "Storage"): both numbers are kept for the UI.
    pub fn no_space(required: Bytes, available: Bytes) -> CoreError {
        let mut e = CoreError::new(
            ErrorKind::NoSpace,
            format!("Not enough free space: {required} needed, {available} available"),
        );
        e.space = Some(SpaceShortfall {
            required,
            available,
        });
        e
    }

    /// The error a step returns once it sees its `CancellationToken` fired.
    pub fn cancelled() -> CoreError {
        let mut e = CoreError::new(ErrorKind::Internal, "cancelled");
        e.cancelled = true;
        e
    }

    pub fn is_cancellation(&self) -> bool {
        self.cancelled
    }
}

impl fmt::Debug for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("CoreError");
        d.field("kind", &self.kind).field("message", &self.message);
        if let Some(detail) = &self.detail {
            d.field("detail", detail);
        }
        if let Some(space) = &self.space {
            d.field("space", space);
        }
        if let Some(source) = &self.source {
            d.field("source", &format_args!("{source}"));
        }
        if self.cancelled {
            d.field("cancelled", &true);
        }
        d.finish()
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.message)
    }
}

impl std::error::Error for CoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|e| e as &(dyn std::error::Error + 'static))
    }
}

/// Equality ignores `source` (trait objects have no equality); kind, texts and numbers must match.
impl PartialEq for CoreError {
    fn eq(&self, other: &CoreError) -> bool {
        self.kind == other.kind
            && self.message == other.message
            && self.detail == other.detail
            && self.space == other.space
            && self.cancelled == other.cancelled
    }
}

impl Eq for CoreError {}

macro_rules! into_core_error {
    ($($ty:ty => $kind:expr),* $(,)?) => {$(
        impl From<$ty> for CoreError {
            fn from(e: $ty) -> CoreError {
                CoreError::new($kind, e.to_string()).with_source(e)
            }
        }
    )*};
}

into_core_error! {
    crate::IdError => ErrorKind::InvalidInput,
    crate::DigestError => ErrorKind::InvalidInput,
    crate::PathError => ErrorKind::InvalidInput,
    crate::MacVersionError => ErrorKind::InvalidInput,
    crate::EnvError => ErrorKind::InvalidInput,
    crate::PrefixEnvError => ErrorKind::Conflict,
    crate::IconError => ErrorKind::InvalidInput,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_closed_and_named() {
        let names: Vec<_> = ErrorKind::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(names.len(), 11);
        for k in ErrorKind::ALL {
            let json = serde_json::to_string(&k).unwrap();
            assert_eq!(json, format!("\"{}\"", k.as_str()));
        }
        assert_eq!(ErrorKind::NeedsUserAction.exit_code(), 4);
        assert_eq!(ErrorKind::Internal.exit_code(), 1);
    }

    #[test]
    fn no_space_keeps_both_numbers() {
        let e = CoreError::no_space(Bytes::from_gib(7), Bytes::from_gib(2));
        assert_eq!(e.kind, ErrorKind::NoSpace);
        assert_eq!(e.space.unwrap().required, Bytes::from_gib(7));
        assert_eq!(
            e.message,
            "Not enough free space: 7.0 GiB needed, 2.0 GiB available"
        );
    }

    #[test]
    fn source_is_kept_but_never_serialised() {
        let id_err = crate::GameId::new("nope").unwrap_err();
        let e = CoreError::from(id_err);
        assert_eq!(e.kind, ErrorKind::InvalidInput);
        assert!(std::error::Error::source(&e).is_some());
        let json = serde_json::to_value(&e).unwrap();
        assert!(json.get("source").is_none());
        let back: CoreError = serde_json::from_value(json).unwrap();
        assert!(back.source.is_none());
        assert_eq!(back, e, "equality ignores the source chain");
    }

    #[test]
    fn cancellation_is_a_marker_not_a_kind() {
        let e = CoreError::cancelled();
        assert!(e.is_cancellation());
        assert!(!CoreError::internal("cancelled").is_cancellation());
    }

    #[test]
    fn error_stays_small() {
        // clippy's result_large_err fires at 128 bytes; every seam returns Result<_, CoreError>.
        assert!(
            std::mem::size_of::<CoreError>() <= 128,
            "{}",
            std::mem::size_of::<CoreError>()
        );
    }
}
