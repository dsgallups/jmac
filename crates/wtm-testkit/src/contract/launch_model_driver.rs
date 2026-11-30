//! `LaunchModelDriver` contract (ARCHITECTURE §4, §7.4).

use super::{assert_cancelled, assert_kind};
use std::future::Future;
use std::sync::Arc;
use wtm_model::*;

/// What the `launch_model_driver` cases need.
pub trait LaunchModelDriverHarness {
    fn driver(&self) -> Arc<dyn LaunchModelDriver>;
    /// A plan that starts a long-running program.
    fn plan(&self) -> LaunchPlan;
    fn session_io(&self) -> SessionIo;
    fn is_alive(&self, p: &StartedProcess) -> bool;
    /// Stops whatever the cases started.
    fn cleanup(&self) -> impl Future<Output = ()>;
}

pub const CASES: &[&str] = &[
    "start_returns_a_live_process",
    "cancelled_session_starts_nothing",
    "hand_off_models_do_not_start_in_a_prefix",
];

/// `start` returns a live process.
pub async fn start_returns_a_live_process<H: LaunchModelDriverHarness>(h: &H) {
    let p = h
        .driver()
        .start(&h.plan(), &h.session_io())
        .await
        .unwrap_or_else(|e| panic!("start: {e:?}"));
    assert!(p.pid > 0);
    assert!(h.is_alive(&p));
    h.cleanup().await;
}

/// A cancelled session starts nothing.
pub async fn cancelled_session_starts_nothing<H: LaunchModelDriverHarness>(h: &H) {
    let io = h.session_io();
    io.cancel.cancel();
    assert_cancelled(h.driver().start(&h.plan(), &io).await);
    h.cleanup().await;
}

/// `NativeMac` and `External` plans are hand-offs, not prefix launches: `Unsupported`.
pub async fn hand_off_models_do_not_start_in_a_prefix<H: LaunchModelDriverHarness>(h: &H) {
    for model in [
        LaunchModel::NativeMac {
            url: "steam://run/588430".into(),
        },
        LaunchModel::External {
            handler: "steamac".into(),
        },
    ] {
        let mut plan = h.plan();
        plan.launch_model = model;
        assert_kind(
            h.driver().start(&plan, &h.session_io()).await,
            ErrorKind::Unsupported,
        );
    }
    h.cleanup().await;
}
