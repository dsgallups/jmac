//! The "not implemented yet" marker and the CLI's error vocabulary.
//!
//! `ErrorKind` is closed (ARCHITECTURE §3.3), and "not implemented" is not a user-facing failure
//! class: it only exists while a work package's service is a stub. So a stub returns
//! `ErrorKind::Unsupported` whose `source` is a [`NotImplemented`]. In process the marker survives
//! cloning (the source is an `Arc`), so the CLI maps it to exit code 3 (§16.5) and `IpcError`
//! carries it as `notImplemented: true`.

use wtm_model::CoreError;

/// The source of a stub's error: which command is missing and which work package fills it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not implemented yet: {what} ({owner})")]
pub struct NotImplemented {
    /// The command or service step (`canary`, `wtm-shim::ensure`).
    pub what: String,
    /// The work package that implements it (`WP-1.7`).
    pub owner: &'static str,
}

/// The error a stubbed service returns.
pub fn not_implemented(what: impl Into<String>, owner: &'static str) -> CoreError {
    let marker = NotImplemented {
        what: what.into(),
        owner,
    };
    CoreError::unsupported(format!("Not implemented yet: {}", marker.what))
        .with_detail(format!("not-implemented; owner {owner}"))
        .with_source(marker)
}

/// Whether `e` came from [`not_implemented`], or from a store accessor pre-declared for a work
/// package that has not filled it yet (`wtm_store::StoreError::NotYet`, M4 contracts B2/B3): both
/// exit 3 in the CLI and carry `notImplemented` over IPC.
pub fn is_not_implemented(e: &CoreError) -> bool {
    e.source.as_deref().is_some_and(|s| {
        s.downcast_ref::<NotImplemented>().is_some()
            || matches!(
                s.downcast_ref::<wtm_store::StoreError>(),
                Some(wtm_store::StoreError::NotYet { .. })
            )
    })
}

/// The CLI value of `error=` (`docs/design/interfaces/cli.md`): `ErrorKind::key()` (snake_case),
/// or the markers `not_implemented` and `cancelled`, which are not kinds.
pub fn cli_error_key(e: &CoreError) -> &'static str {
    if is_not_implemented(e) {
        return "not_implemented";
    }
    if e.is_cancellation() {
        return "cancelled";
    }
    e.kind.key()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::ErrorKind;

    #[test]
    fn marker_survives_clone_and_is_unsupported() {
        let e = not_implemented("canary", "WP-1.7");
        assert_eq!(e.kind, ErrorKind::Unsupported);
        assert!(is_not_implemented(&e));
        assert!(is_not_implemented(&e.clone()));
        assert_eq!(e.message, "Not implemented yet: canary");
        assert_eq!(cli_error_key(&e), "not_implemented");
        assert!(!is_not_implemented(&CoreError::unsupported("no")));
    }

    /// A store accessor's `NotYet` reads as not implemented, naming its owner (M4 Wave 0).
    #[test]
    fn a_store_stub_is_not_implemented_too() {
        let e: CoreError = wtm_store::StoreError::not_yet("libraries::add", "WP-4.10").into();
        assert!(is_not_implemented(&e));
        assert_eq!(cli_error_key(&e), "not_implemented");
        assert_eq!(e.detail.as_deref(), Some("not-implemented; owner WP-4.10"));
        let other: CoreError = wtm_store::StoreError::invalid("x", "y").into();
        assert!(!is_not_implemented(&other));
    }

    #[test]
    fn cli_keys_are_snake_case_and_distinct() {
        let mut seen = std::collections::BTreeSet::new();
        for k in ErrorKind::ALL {
            let key = cli_error_key(&CoreError::new(k, "x"));
            assert!(
                key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "{key}"
            );
            assert!(seen.insert(key), "{key} twice");
        }
        assert_eq!(cli_error_key(&CoreError::cancelled()), "cancelled");
    }
}
