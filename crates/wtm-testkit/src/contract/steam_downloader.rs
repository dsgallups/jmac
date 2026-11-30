//! `SteamDownloader` contract (ARCHITECTURE §12.2 step 6).

use super::{assert_cancelled, assert_kind};
use std::path::PathBuf;
use std::sync::Arc;
use wtm_model::*;

/// What the `steam_downloader` cases need.
pub trait SteamDownloaderHarness {
    fn downloader(&self) -> Arc<dyn SteamDownloader>;
    /// A fresh, empty destination directory.
    fn dest(&self) -> PathBuf;
    /// A request for an owned app into `dest`.
    fn request(&self, dest: &std::path::Path) -> DepotRequest;
}

pub const CASES: &[&str] = &[
    "caps_are_stable",
    "install_writes_into_dest_and_reports_bytes",
    "manifest_only_lists_files_without_writing",
    "cancelled_job_installs_nothing",
];

fn entries(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).map(|r| r.count()).unwrap_or(0)
}

/// `caps()` does not change between calls.
pub async fn caps_are_stable<H: SteamDownloaderHarness>(h: &H) {
    let d = h.downloader();
    assert_eq!(d.caps(), d.caps());
}

/// An install writes files into `dest`, reports byte progress that never goes back, and returns
/// the request's app with the bytes it downloaded.
pub async fn install_writes_into_dest_and_reports_bytes<H: SteamDownloaderHarness>(h: &H) {
    let dest = h.dest();
    let req = h.request(&dest);
    let (cx, _, progress) = crate::fakes::recording_job_cx();
    let r = h
        .downloader()
        .install(&req, &cx)
        .await
        .unwrap_or_else(|e| panic!("install: {e:?}"));
    assert_eq!(r.appid, req.appid);
    assert!(r.bytes_downloaded.0 > 0);
    assert!(!r.installed_depots.is_empty());
    assert!(entries(&dest) > 0, "nothing in {}", dest.display());
    let done: Vec<u64> = progress.reports().iter().map(|p| p.done.0).collect();
    assert!(
        done.windows(2).all(|w| w[0] <= w[1]),
        "progress went back: {done:?}"
    );
}

/// A manifest-only request lists the files and writes nothing (or is `Unsupported` when the caps
/// say so).
pub async fn manifest_only_lists_files_without_writing<H: SteamDownloaderHarness>(h: &H) {
    let dest = h.dest();
    let mut req = h.request(&dest);
    req.manifest_only = true;
    let d = h.downloader();
    if !d.caps().manifest_only {
        assert_kind(
            d.install(&req, &JobCx::detached()).await,
            ErrorKind::Unsupported,
        );
        return;
    }
    let r = d
        .install(&req, &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("manifest-only install: {e:?}"));
    assert!(r.files.as_ref().is_some_and(|f| !f.is_empty()), "{r:?}");
    assert_eq!(entries(&dest), 0, "a manifest-only pass wrote files");
}

/// A cancelled job installs nothing.
pub async fn cancelled_job_installs_nothing<H: SteamDownloaderHarness>(h: &H) {
    let dest = h.dest();
    let req = h.request(&dest);
    let cx = JobCx::detached();
    cx.cancel.cancel();
    assert_cancelled(h.downloader().install(&req, &cx).await);
    assert_eq!(entries(&dest), 0);
}
