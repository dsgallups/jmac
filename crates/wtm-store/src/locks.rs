//! Resource locks: `flock` on `locks/<resource>.lock` (ARCHITECTURE §5 rule 4), shared by the app,
//! the CLI and the stubs, around every mutation of a prefix, an artifact, the Steam prefix or the
//! Steam account.
//!
//! - `flock` belongs to the open file description, so two opens conflict even inside one process,
//!   and the kernel releases the lock when the process dies (a crash never leaves a stale lock).
//! - Waiting is bounded: [`Locks::acquire`] polls until its deadline and then fails `Busy`; it
//!   also stops when `cancel` says so.
//! - Resource names are `[a-z0-9._-]`, so they are safe file names (`artifact-runtime-…`).
//!
//! These are not the dev locks (`$DEV/wine.lock`, [`crate::devlock`]), which are directories.

use crate::error::{IoContext as _, Result, StoreError};
use crate::fsutil;
use std::fs::{File, OpenOptions, TryLockError};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use wtm_model::ArtifactId;

/// How often a waiter retries.
pub const POLL: Duration = Duration::from_millis(50);

/// Shared (readers) or exclusive (a writer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    Shared,
    Exclusive,
}

/// A held lock; dropping it unlocks.
#[derive(Debug)]
pub struct ResourceLock {
    file: File,
    resource: String,
    mode: LockMode,
}

impl ResourceLock {
    pub fn resource(&self) -> &str {
        &self.resource
    }

    pub fn mode(&self) -> LockMode {
        self.mode
    }
}

impl Drop for ResourceLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// The lock directory of one data root.
#[derive(Debug, Clone)]
pub struct Locks {
    dir: PathBuf,
}

impl Locks {
    pub fn new(dir: impl Into<PathBuf>) -> Locks {
        Locks { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The lock file of `resource`.
    pub fn path(&self, resource: &str) -> PathBuf {
        self.dir.join(format!("{resource}.lock"))
    }

    fn open(&self, resource: &str) -> Result<File> {
        check_name(resource)?;
        fsutil::ensure_dir(&self.dir)?;
        let p = self.path(resource);
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o644)
            .open(&p)
            .at(&p)
    }

    /// Takes the lock now or returns `None` if someone else holds it.
    pub fn try_acquire(&self, resource: &str, mode: LockMode) -> Result<Option<ResourceLock>> {
        let file = self.open(resource)?;
        let r = match mode {
            LockMode::Shared => file.try_lock_shared(),
            LockMode::Exclusive => file.try_lock(),
        };
        match r {
            Ok(()) => Ok(Some(ResourceLock {
                file,
                resource: resource.to_owned(),
                mode,
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(StoreError::io(self.path(resource), e)),
        }
    }

    /// Waits up to `timeout` for the lock; `cancel()` returning true stops the wait
    /// (`StoreError::Cancelled`). A timeout is `StoreError::Busy`.
    pub fn acquire(
        &self,
        resource: &str,
        mode: LockMode,
        timeout: Duration,
        cancel: &dyn Fn() -> bool,
    ) -> Result<ResourceLock> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(l) = self.try_acquire(resource, mode)? {
                return Ok(l);
            }
            if cancel() {
                return Err(StoreError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(StoreError::Busy {
                    resource: resource.to_owned(),
                });
            }
            std::thread::sleep(POLL);
        }
    }

    /// Whether someone holds `resource` right now (in any mode). A missing lock file is free.
    pub fn is_held(&self, resource: &str) -> Result<bool> {
        if !self.path(resource).exists() {
            return Ok(false);
        }
        Ok(self.try_acquire(resource, LockMode::Exclusive)?.is_none())
    }
}

/// The resource name of an artifact's lock: `artifact-<kind>-<name>` (one per id, so two builds
/// of one id never install at once).
pub fn artifact_resource(id: &ArtifactId) -> String {
    format!("artifact-{}-{}", id.kind().as_str(), id.name())
}

fn check_name(resource: &str) -> Result<()> {
    let ok = !resource.is_empty()
        && resource.len() <= 200
        && !resource.starts_with('.')
        && resource.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        });
    if ok {
        Ok(())
    } else {
        Err(StoreError::invalid(
            "lock resource",
            format!("{resource:?} is not [a-z0-9._-]"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_excludes_and_shared_shares() {
        let t = tempfile::tempdir().unwrap();
        let l = Locks::new(t.path().join("locks"));
        let a = l
            .try_acquire("artifact-x", LockMode::Exclusive)
            .unwrap()
            .unwrap();
        assert!(
            l.try_acquire("artifact-x", LockMode::Exclusive)
                .unwrap()
                .is_none()
        );
        assert!(
            l.try_acquire("artifact-x", LockMode::Shared)
                .unwrap()
                .is_none()
        );
        assert!(l.is_held("artifact-x").unwrap());
        assert!(!l.is_held("artifact-y").unwrap(), "no lock file: free");
        drop(a);
        let s1 = l
            .try_acquire("artifact-x", LockMode::Shared)
            .unwrap()
            .unwrap();
        let s2 = l.try_acquire("artifact-x", LockMode::Shared).unwrap();
        assert!(s2.is_some(), "readers share");
        assert!(
            l.try_acquire("artifact-x", LockMode::Exclusive)
                .unwrap()
                .is_none()
        );
        drop((s1, s2));
        assert!(!l.is_held("artifact-x").unwrap());
    }

    #[test]
    fn waiting_is_bounded_and_cancellable() {
        let t = tempfile::tempdir().unwrap();
        let l = Locks::new(t.path());
        let _held = l
            .try_acquire("job-1", LockMode::Exclusive)
            .unwrap()
            .unwrap();
        let start = Instant::now();
        let e = l
            .acquire(
                "job-1",
                LockMode::Exclusive,
                Duration::from_millis(200),
                &|| false,
            )
            .unwrap_err();
        assert!(matches!(e, StoreError::Busy { .. }), "{e}");
        assert!(start.elapsed() >= Duration::from_millis(200));
        let e = l
            .acquire(
                "job-1",
                LockMode::Exclusive,
                Duration::from_secs(60),
                &|| true,
            )
            .unwrap_err();
        assert!(matches!(e, StoreError::Cancelled));
    }

    #[test]
    fn a_waiter_gets_the_lock_when_the_holder_lets_go() {
        let t = tempfile::tempdir().unwrap();
        let l = Locks::new(t.path());
        let held = l
            .try_acquire("prefix-g-1", LockMode::Exclusive)
            .unwrap()
            .unwrap();
        let l2 = l.clone();
        let waiter = std::thread::spawn(move || {
            l2.acquire(
                "prefix-g-1",
                LockMode::Exclusive,
                Duration::from_secs(10),
                &|| false,
            )
            .map(|g| g.resource().to_owned())
        });
        std::thread::sleep(Duration::from_millis(150));
        drop(held);
        assert_eq!(waiter.join().unwrap().unwrap(), "prefix-g-1");
    }

    #[test]
    fn names_are_checked() {
        let t = tempfile::tempdir().unwrap();
        let l = Locks::new(t.path());
        for bad in ["", "../x", "a/b", "UPPER", ".hidden"] {
            assert!(l.try_acquire(bad, LockMode::Shared).is_err(), "{bad:?}");
        }
        assert_eq!(
            artifact_resource(&ArtifactId::new("runtime/sikarugir-11.0_1").unwrap()),
            "artifact-runtime-sikarugir-11.0_1"
        );
    }
}
