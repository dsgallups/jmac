//! `FakeUpdateSource`.

use super::lock;
use async_trait::async_trait;
use std::sync::Mutex;
use wtm_model::{CoreError, ReleaseChannel, ReleaseInfo, UpdateSource};

/// Publishes a list of releases; `latest` returns the newest one of the channel that is newer
/// than the running version, or `None`.
#[derive(Debug)]
pub struct FakeUpdateSource {
    current: String,
    releases: Mutex<Vec<ReleaseInfo>>,
    fail: Mutex<Option<CoreError>>,
}

/// `1.2.3` (any `-suffix` dropped) as a comparable triple; unparsable parts count as 0.
pub fn version_key(v: &str) -> (u64, u64, u64) {
    let core = v
        .trim_start_matches('v')
        .split(['-', '+'])
        .next()
        .unwrap_or("");
    let mut it = core.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    (
        it.next().unwrap_or(0),
        it.next().unwrap_or(0),
        it.next().unwrap_or(0),
    )
}

impl FakeUpdateSource {
    /// Running version `current`, nothing published.
    pub fn new(current: impl Into<String>) -> FakeUpdateSource {
        FakeUpdateSource {
            current: current.into(),
            releases: Mutex::new(Vec::new()),
            fail: Mutex::new(None),
        }
    }

    pub fn publish(&self, r: ReleaseInfo) {
        lock(&self.releases).push(r);
    }

    /// The next `latest()` fails with `err`.
    pub fn fail_next(&self, err: CoreError) {
        *lock(&self.fail) = Some(err);
    }

    pub fn current(&self) -> &str {
        &self.current
    }
}

#[async_trait]
impl UpdateSource for FakeUpdateSource {
    async fn latest(&self, channel: ReleaseChannel) -> Result<Option<ReleaseInfo>, CoreError> {
        if let Some(e) = lock(&self.fail).take() {
            return Err(e);
        }
        let cur = version_key(&self.current);
        Ok(lock(&self.releases)
            .iter()
            .filter(|r| r.channel == channel && version_key(&r.version) > cur)
            .max_by_key(|r| version_key(&r.version))
            .cloned())
    }
}
