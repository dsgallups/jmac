//! `PrefixError`, converted to `CoreError` at the core boundary.

use crate::hive::HiveError;
use wtm_model::{CoreError, ErrorKind, PrefixId, PrefixIdKind};

/// What can go wrong with a prefix or template.
#[derive(Debug, Clone, thiserror::Error)]
pub enum PrefixError {
    /// A hive does not parse (power loss, a damaged file): "Restore last good" territory (§7.6).
    #[error("{0}")]
    Hive(#[from] HiveError),
    /// A hive of a known prefix is damaged, with what to offer for it (`crate::health`).
    #[error("the registry of prefix {prefix} is damaged ({error})")]
    Damaged {
        prefix: wtm_model::PrefixId,
        error: HiveError,
        offer: Option<crate::health::RestoreOffer>,
    },
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    InvalidInput(String),
    /// A store file behind a link changed, or a checked file is not what it should be.
    #[error("{0}")]
    Integrity(String),
    /// A wineserver serves the prefix, so it may not be changed offline.
    #[error("a wineserver serves {0}; stop it first")]
    ServerRunning(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Io(String),
    /// ENOSPC mid-job (§5 "Storage"): the job stops and resumes once space is freed.
    #[error("{0}")]
    NoSpace(String),
    /// An error from the host (`PrefixProcesses`) or a runtime.
    #[error("{0}")]
    Core(CoreError),
}

impl PrefixError {
    /// An I/O error on `path`; "no space left on device" becomes [`PrefixError::NoSpace`].
    pub fn io(what: &str, path: &std::path::Path, e: std::io::Error) -> PrefixError {
        let msg = format!("{what} {}: {e}", path.display());
        if wtm_store::error::is_enospc(&e) {
            PrefixError::NoSpace(msg)
        } else {
            PrefixError::Io(msg)
        }
    }
}

impl From<CoreError> for PrefixError {
    fn from(e: CoreError) -> PrefixError {
        PrefixError::Core(e)
    }
}

impl From<wtm_runtime::RuntimeError> for PrefixError {
    fn from(e: wtm_runtime::RuntimeError) -> PrefixError {
        PrefixError::Core(e.into())
    }
}

/// What a damaged prefix with no snapshot can still do: the way out `reset::reset` takes for its
/// kind (it refuses to reset the Steam client's prefix, an export's and a template).
fn no_snapshot_detail(prefix: &PrefixId) -> String {
    match prefix.kind() {
        PrefixIdKind::Game | PrefixIdKind::Scratch => format!(
            "it has no snapshot to restore; reset it, keeping saves: `jmac prefix reset \
             {prefix} --keep-saves`"
        ),
        PrefixIdKind::Steam => "it has no snapshot to restore; repair or rebuild the Steam \
                                client's prefix: `jmac steam client repair|rebuild` (game \
                                files are kept)"
            .to_owned(),
        PrefixIdKind::Export => {
            "it has no snapshot to restore; export the game again instead".to_owned()
        }
        PrefixIdKind::Template => {
            "it has no snapshot to restore; rebuild it: `jmac template build <runtime-id> \
             --rebuild`"
                .to_owned()
        }
    }
}

impl From<PrefixError> for CoreError {
    fn from(e: PrefixError) -> CoreError {
        let msg = e.to_string();
        match e {
            PrefixError::Hive(HiveError::Parse { .. }) => CoreError::integrity(msg)
                .with_detail("the prefix's registry is damaged; restore its last good snapshot"),
            PrefixError::Damaged { prefix, offer, .. } => {
                let detail = match offer {
                    Some(o) if o.last_good => format!(
                        "restore its last good state: `jmac prefix rollback {prefix} {}`",
                        o.snapshot
                    ),
                    Some(o) => format!(
                        "restore its newest snapshot: `jmac prefix rollback {prefix} {}`",
                        o.snapshot
                    ),
                    None => no_snapshot_detail(&prefix),
                };
                CoreError::integrity(msg).with_detail(detail)
            }
            PrefixError::Hive(HiveError::ServerRunning { .. }) | PrefixError::ServerRunning(_) => {
                CoreError::busy(msg)
            }
            PrefixError::Hive(HiveError::Io(_)) | PrefixError::Io(_) => CoreError::internal(msg),
            PrefixError::Hive(HiveError::NoSpace(_)) | PrefixError::NoSpace(_) => CoreError::new(
                ErrorKind::NoSpace,
                "The disk is full. Free some space, then resume.",
            )
            .with_detail(msg),
            PrefixError::NotFound(_) => CoreError::not_found(msg),
            PrefixError::Conflict(_) => CoreError::conflict(msg),
            PrefixError::InvalidInput(_) => CoreError::invalid_input(msg),
            PrefixError::Integrity(_) => CoreError::integrity(msg),
            PrefixError::Unsupported(_) => CoreError::unsupported(msg),
            PrefixError::Core(c) => c,
        }
    }
}

impl PrefixError {
    /// The `ErrorKind` this error becomes.
    pub fn kind(&self) -> ErrorKind {
        CoreError::from(self.clone()).kind
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With no snapshot, the detail names a command that works for the prefix: `reset::reset`
    /// refuses the Steam client's prefix and an export's.
    #[test]
    fn a_damaged_prefix_without_a_snapshot_gets_an_offer_its_kind_can_take() {
        let detail = |prefix: PrefixId| {
            let e = PrefixError::Damaged {
                prefix,
                error: HiveError::Parse {
                    file: "user.reg".into(),
                    line: 3,
                    reason: "truncated".into(),
                },
                offer: None,
            };
            let core = CoreError::from(e);
            assert_eq!(core.kind, ErrorKind::Integrity);
            core.detail.unwrap_or_default()
        };
        let game = PrefixId::game("red-eclipse-2", "67e29fb3").unwrap();
        assert!(detail(game.clone()).contains(&format!("jmac prefix reset {game} --keep-saves")));
        let scratch = PrefixId::scratch("steam", "67e29fb3").unwrap();
        assert!(detail(scratch).contains("prefix reset"));
        let steam = detail(PrefixId::steam_local("67e29fb3").unwrap());
        assert!(steam.contains("steam client repair|rebuild"), "{steam}");
        assert!(!steam.contains("prefix reset"), "{steam}");
        let export = detail(PrefixId::export("com.example.game").unwrap());
        assert!(export.contains("export the game again"), "{export}");
        assert!(!export.contains("prefix reset"), "{export}");
        let template = detail(PrefixId::new("tmpl-67e29fb3-r3").unwrap());
        assert!(template.contains("template build"), "{template}");
    }

    #[test]
    fn a_full_disk_is_no_space_not_internal() {
        let p = std::path::Path::new("/d/prefixes/s-a-67e29fb3/pfx");
        let full = PrefixError::io("clone", p, std::io::Error::from_raw_os_error(28));
        assert!(matches!(full, PrefixError::NoSpace(_)), "{full:?}");
        let core = CoreError::from(full);
        assert_eq!(core.kind, ErrorKind::NoSpace);
        assert!(core.detail.as_deref().is_some_and(|d| d.contains("clone")));
        let hive = PrefixError::Hive(HiveError::NoSpace("write user.reg".into()));
        assert_eq!(hive.kind(), ErrorKind::NoSpace);
        let other = PrefixError::io("clone", p, std::io::Error::from_raw_os_error(13));
        assert_eq!(other.kind(), ErrorKind::Internal);
    }
}
