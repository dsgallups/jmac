//! `FakeCatalogSource`.

use super::lock;
use async_trait::async_trait;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use wtm_model::catalog::CatalogBlob;
use wtm_model::{CatalogSource, CoreError};

/// Delivers a fixed catalog blob, or a scripted error once.
#[derive(Debug)]
pub struct FakeCatalogSource {
    blob: CatalogBlob,
    fail: Mutex<Option<CoreError>>,
    calls: AtomicU32,
}

impl FakeCatalogSource {
    pub fn new(blob: CatalogBlob) -> FakeCatalogSource {
        FakeCatalogSource {
            blob,
            fail: Mutex::new(None),
            calls: AtomicU32::new(0),
        }
    }

    /// The fixture catalog.
    pub fn fixture() -> FakeCatalogSource {
        FakeCatalogSource::new(crate::fixtures::fixture_blob())
    }

    /// The next `latest()` fails with `err` (a network error, a bad signature).
    pub fn fail_next(&self, err: CoreError) {
        *lock(&self.fail) = Some(err);
    }

    pub fn calls(&self) -> u32 {
        self.calls.load(Ordering::Relaxed)
    }
}

#[async_trait]
impl CatalogSource for FakeCatalogSource {
    async fn latest(&self) -> Result<CatalogBlob, CoreError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if let Some(e) = lock(&self.fail).take() {
            return Err(e);
        }
        Ok(self.blob.clone())
    }
}
