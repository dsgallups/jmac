//! `LinuxRunner` contract (ARCHITECTURE §13).

use super::assert_kind;
use std::sync::Arc;
use wtm_model::*;

/// What the `linux_runner` cases need.
pub trait LinuxRunnerHarness {
    fn runner(&self) -> Arc<dyn LinuxRunner>;
    fn request(&self) -> LinuxLaunch;
}

pub const CASES: &[&str] = &["launch_agrees_with_availability"];

/// An unavailable runner refuses with `Unsupported`; an available or hand-off runner launches.
pub async fn launch_agrees_with_availability<H: LinuxRunnerHarness>(h: &H) {
    let r = h.runner();
    match r.availability() {
        LinuxRunnerStatus::Unavailable { reason } => {
            assert!(!reason.is_empty());
            assert_kind(r.launch(&h.request()).await, ErrorKind::Unsupported);
        }
        LinuxRunnerStatus::HandOff { .. } | LinuxRunnerStatus::Available => {
            let p = r
                .launch(&h.request())
                .await
                .unwrap_or_else(|e| panic!("launch: {e:?}"));
            assert!(p.pid > 0);
        }
    }
}
