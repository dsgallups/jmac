//! `LibraryProvider` contract (ARCHITECTURE §12.2).

use super::assert_kind;
use std::collections::BTreeSet;
use std::sync::Arc;
use wtm_model::*;

/// What the `library_provider` cases need.
pub trait LibraryProviderHarness {
    fn provider(&self) -> Arc<dyn LibraryProvider>;
    /// A signed-in account that owns at least one app.
    fn account(&self) -> SteamAccountRef;
    /// An account with no sign-in.
    fn stranger(&self) -> SteamAccountRef;
}

pub const CASES: &[&str] = &["owned_apps_are_unique", "unknown_account_needs_sign_in"];

/// The owned list is non-empty, with unique app ids and names.
pub async fn owned_apps_are_unique<H: LibraryProviderHarness>(h: &H) {
    let apps = h
        .provider()
        .owned(&h.account())
        .await
        .unwrap_or_else(|e| panic!("owned: {e:?}"));
    assert!(!apps.is_empty());
    let ids: BTreeSet<u32> = apps.iter().map(|a| a.appid).collect();
    assert_eq!(ids.len(), apps.len(), "duplicate app ids");
    assert!(apps.iter().all(|a| !a.name.is_empty()));
}

/// An account without a sign-in needs the user.
pub async fn unknown_account_needs_sign_in<H: LibraryProviderHarness>(h: &H) {
    assert_kind(
        h.provider().owned(&h.stranger()).await,
        ErrorKind::NeedsUserAction,
    );
}
