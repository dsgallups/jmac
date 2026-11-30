//! The prefix lock: `flock(2)` on `<data>/locks/prefix-<id>.lock` (and `template-<id>.lock`)
//! around every mutation of a prefix or template (ARCHITECTURE §5 rule 4), shared by the app, the
//! CLI and stubs.
//!
//! It is WP-1.1's resource lock (`wtm_store::locks::Locks`, exclusive, bounded wait) under the
//! data root's `Paths::locks()`; the kernel drops it when the process dies.

use crate::error::PrefixError;
use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_store::locks::{LockMode, Locks, ResourceLock};
use wtm_store::{Paths, StoreError};

/// A held prefix lock; released on drop.
#[derive(Debug)]
pub struct PrefixLock {
    _lock: ResourceLock,
    path: PathBuf,
}

/// `<data>/locks/<resource>.lock` (`Paths::lock_file`).
pub fn lock_path(data: &Path, resource: &str) -> PathBuf {
    Paths::custom(data).lock_file(resource)
}

impl PrefixLock {
    /// Takes `<data>/locks/<resource>.lock` exclusively, waiting at most `wait`; another holder
    /// past the deadline is `ErrorKind::Busy`.
    pub fn acquire(data: &Path, resource: &str, wait: Duration) -> Result<PrefixLock, PrefixError> {
        let locks = Locks::new(Paths::custom(data).locks());
        let path = locks.path(resource);
        match locks.acquire(resource, LockMode::Exclusive, wait, &|| false) {
            Ok(lock) => Ok(PrefixLock { _lock: lock, path }),
            Err(StoreError::Busy { .. }) => Err(PrefixError::Core(wtm_model::CoreError::busy(
                format!("{resource} is being changed by another jmac process"),
            ))),
            Err(e) => Err(PrefixError::Core(e.into())),
        }
    }

    /// [`PrefixLock::acquire`] on tokio's blocking pool (the wait is a blocking `flock`).
    pub async fn acquire_blocking(
        data: &Path,
        resource: &str,
        wait: Duration,
    ) -> Result<PrefixLock, PrefixError> {
        let (data, resource) = (data.to_path_buf(), resource.to_owned());
        tokio::task::spawn_blocking(move || PrefixLock::acquire(&data, &resource, wait))
            .await
            .map_err(|e| PrefixError::Io(format!("lock task: {e}")))?
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_holder_waits_then_gets_busy() {
        let d = tempfile::tempdir().unwrap();
        let a = PrefixLock::acquire(d.path(), "prefix-s-a", Duration::ZERO).unwrap();
        assert!(a.path().ends_with("locks/prefix-s-a.lock"));
        assert_eq!(a.path(), lock_path(d.path(), "prefix-s-a"));
        let e =
            PrefixLock::acquire(d.path(), "prefix-s-a", Duration::from_millis(120)).unwrap_err();
        assert_eq!(e.kind(), wtm_model::ErrorKind::Busy);
        // The store's own view of the same resource agrees.
        let locks = Locks::new(Paths::custom(d.path()).locks());
        assert!(locks.is_held("prefix-s-a").unwrap());
        drop(a);
        assert!(!locks.is_held("prefix-s-a").unwrap());
        PrefixLock::acquire(d.path(), "prefix-s-a", Duration::ZERO).unwrap();
    }

    #[test]
    fn a_bad_resource_name_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let e = PrefixLock::acquire(d.path(), "Prefix A", Duration::ZERO).unwrap_err();
        assert_eq!(e.kind(), wtm_model::ErrorKind::InvalidInput);
    }
}
