//! `CatalogSource` contract (ARCHITECTURE §6).

use std::sync::Arc;
use wtm_model::catalog::Catalog;
use wtm_model::*;

/// What the `catalog_source` cases need.
pub trait CatalogSourceHarness {
    fn source(&self) -> Arc<dyn CatalogSource>;
}

pub const CASES: &[&str] = &[
    "blob_has_every_catalog_file",
    "blob_parses_and_validates",
    "rev_is_stable_between_calls",
];

async fn blob<H: CatalogSourceHarness>(h: &H) -> catalog::CatalogBlob {
    h.source()
        .latest()
        .await
        .unwrap_or_else(|e| panic!("latest: {e:?}"))
}

/// The blob carries every file of `Catalog::FILES`.
pub async fn blob_has_every_catalog_file<H: CatalogSourceHarness>(h: &H) {
    let b = blob(h).await;
    for f in Catalog::FILES {
        assert!(b.files.contains_key(f), "{f} is missing");
    }
}

/// The blob parses into a catalog that passes `Catalog::validate`.
pub async fn blob_parses_and_validates<H: CatalogSourceHarness>(h: &H) {
    let b = blob(h).await;
    let c = crate::fixtures::catalog_from_texts(b.rev.as_str(), &|n| b.files.get(n).cloned())
        .unwrap_or_else(|e| panic!("{e}"));
    let problems = c.validate();
    assert!(problems.is_empty(), "{problems:?}");
}

/// Two calls without a publish in between give the same revision.
pub async fn rev_is_stable_between_calls<H: CatalogSourceHarness>(h: &H) {
    assert_eq!(blob(h).await.rev, blob(h).await.rev);
}
