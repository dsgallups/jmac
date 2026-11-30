//! `UpdateSource` contract (ARCHITECTURE §24).

use crate::fakes::version_key;
use std::sync::Arc;
use wtm_model::*;

/// What the `update_source` cases need.
pub trait UpdateSourceHarness {
    fn source(&self) -> Arc<dyn UpdateSource>;
    /// The version the source compares against.
    fn running_version(&self) -> String;
}

pub const CASES: &[&str] = &[
    "release_matches_the_channel",
    "release_is_newer_than_the_running_version",
    "release_page_is_https",
];

const CHANNELS: [ReleaseChannel; 2] = [ReleaseChannel::Stable, ReleaseChannel::Candidate];

async fn latest<H: UpdateSourceHarness>(h: &H, ch: ReleaseChannel) -> Option<ReleaseInfo> {
    h.source()
        .latest(ch)
        .await
        .unwrap_or_else(|e| panic!("latest({ch:?}): {e:?}"))
}

/// A release is on the channel that was asked for.
pub async fn release_matches_the_channel<H: UpdateSourceHarness>(h: &H) {
    for ch in CHANNELS {
        if let Some(r) = latest(h, ch).await {
            assert_eq!(r.channel, ch);
        }
    }
}

/// A release is newer than the running version (`None` otherwise).
pub async fn release_is_newer_than_the_running_version<H: UpdateSourceHarness>(h: &H) {
    let cur = version_key(&h.running_version());
    for ch in CHANNELS {
        if let Some(r) = latest(h, ch).await {
            assert!(version_key(&r.version) > cur, "{} is not newer", r.version);
        }
    }
}

/// The release page is an https URL (the app opens it; it never downloads it itself).
pub async fn release_page_is_https<H: UpdateSourceHarness>(h: &H) {
    for ch in CHANNELS {
        if let Some(r) = latest(h, ch).await {
            assert!(r.url.starts_with("https://"), "{}", r.url);
        }
    }
}
