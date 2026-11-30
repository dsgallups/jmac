//! `SteamClientHost` contract (ARCHITECTURE §12.2 steps 9–12): never show Valve's login window
//! unless asked, and honour cancellation.

use super::{assert_cancelled, assert_kind};
use std::sync::Arc;
use wtm_model::*;

/// What the `steam_client_host` cases need.
pub trait SteamClientHostHarness {
    /// A client that is signed in and running.
    fn ready(&self) -> Arc<dyn SteamClientHost>;
    /// A client that still needs the user's one Valve login.
    fn needs_login(&self) -> Arc<dyn SteamClientHost>;
}

pub const CASES: &[&str] = &[
    "ready_client_is_ready_at_once",
    "login_is_never_shown_without_show_login",
    "cancelled_job_fails_cancelled",
];

/// A ready client stays ready and `ensure_ready` succeeds.
pub async fn ready_client_is_ready_at_once<H: SteamClientHostHarness>(h: &H) {
    let c = h.ready();
    assert_eq!(c.state().await, SteamClientState::Ready);
    c.ensure_ready(false, &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("ensure_ready: {e:?}"));
    assert_eq!(c.state().await, SteamClientState::Ready);
}

/// Without `show_login`, a client that needs a login fails with `NeedsUserAction` and is not
/// ready.
pub async fn login_is_never_shown_without_show_login<H: SteamClientHostHarness>(h: &H) {
    let c = h.needs_login();
    assert_kind(
        c.ensure_ready(false, &JobCx::detached()).await,
        ErrorKind::NeedsUserAction,
    );
    assert_ne!(c.state().await, SteamClientState::Ready);
}

/// A cancelled job fails as cancelled.
pub async fn cancelled_job_fails_cancelled<H: SteamClientHostHarness>(h: &H) {
    let cx = JobCx::detached();
    cx.cancel.cancel();
    assert_cancelled(h.needs_login().ensure_ready(true, &cx).await);
}
