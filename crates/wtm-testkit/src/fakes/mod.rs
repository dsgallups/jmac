//! One fake per seam trait of `wtm_model::seams` (ARCHITECTURE §4 "Seam traits", §23), plus
//! recording sinks. Each fake passes its trait's contract suite ([`crate::contract`]), so a test
//! written against a fake also holds for the real implementation that passes the same suite.
//!
//! | Seam | Fake |
//! |---|---|
//! | `RuntimeProvider` | [`FakeRuntimeProvider`] |
//! | `WineExec`, `PrefixProcesses` | [`FakePrefixProcesses`] (and the real-process [`crate::DirectWineExec`]) |
//! | `LaunchModelDriver` | [`FakeLaunchModelDriver`] |
//! | `SteamAuth` | [`FakeSteamAuth`] |
//! | `LibraryProvider` | [`FakeLibraryProvider`] |
//! | `SteamDownloader` | [`FakeSteamDownloader`]; the DepotDownloader binary: [`depotdownloader`] (WP-4.6) |
//! | `SteamClientHost` | [`FakeSteamClientHost`] |
//! | `SecretStore` | [`FakeSecretStore`] |
//! | `CatalogSource` | [`FakeCatalogSource`] |
//! | `UpdateSource` | [`FakeUpdateSource`] |
//! | `LinuxRunner` | [`FakeLinuxRunner`] |
//! | `EventSink`, `ProgressObserver` | [`RecordingSink`], [`RecordingProgress`] |
//!
//! Fake pids start at 4,000,000, above macOS's pid range, so no fake pid can name a real process.

mod catalog;
pub mod depotdownloader;
mod events;
mod launch;
mod linux;
mod prefix;
mod runtime;
mod secrets;
mod steam;
mod update;

pub use catalog::FakeCatalogSource;
pub use events::{RecordingProgress, RecordingSink, recording_job_cx, recording_session_io};
pub use launch::FakeLaunchModelDriver;
pub use linux::FakeLinuxRunner;
pub use prefix::{FakeOp, FakePrefixProcesses, FakeProcState, FakeProcess};
pub use runtime::FakeRuntimeProvider;
pub use secrets::FakeSecretStore;
pub use steam::{
    FakeLibraryProvider, FakeSteamAuth, FakeSteamClientHost, FakeSteamDownloader, PollStep,
};
pub use update::FakeUpdateSource;
pub use update::version_key;

use std::sync::atomic::{AtomicI32, Ordering};

/// The first fake pid (macOS pids stay below 100,000).
pub const FIRST_FAKE_PID: i32 = 4_000_000;

static NEXT_PID: AtomicI32 = AtomicI32::new(FIRST_FAKE_PID);

/// A fresh fake pid.
pub fn next_fake_pid() -> i32 {
    NEXT_PID.fetch_add(1, Ordering::Relaxed)
}

/// Whether `pid` is one the fakes handed out.
pub fn is_fake_pid(pid: i32) -> bool {
    pid >= FIRST_FAKE_PID
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}
