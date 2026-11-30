//! `FakeLinuxRunner`.

use super::{lock, next_fake_pid};
use async_trait::async_trait;
use std::sync::Mutex;
use wtm_model::{CoreError, LinuxLaunch, LinuxRunner, LinuxRunnerStatus, ProcRef, StartedProcess};

/// Reports a fixed availability; `launch` fails with `Unsupported` when unavailable and otherwise
/// returns a fake process, recording the request.
#[derive(Debug)]
pub struct FakeLinuxRunner {
    status: LinuxRunnerStatus,
    launches: Mutex<Vec<LinuxLaunch>>,
    log: wtm_model::UnixPath,
}

impl FakeLinuxRunner {
    pub fn new(status: LinuxRunnerStatus, log: wtm_model::UnixPath) -> FakeLinuxRunner {
        FakeLinuxRunner {
            status,
            launches: Mutex::new(Vec::new()),
            log,
        }
    }

    /// v1: "Linux-only: not supported yet".
    pub fn unavailable(log: wtm_model::UnixPath) -> FakeLinuxRunner {
        FakeLinuxRunner::new(
            LinuxRunnerStatus::Unavailable {
                reason: "Linux-only: not supported yet".into(),
            },
            log,
        )
    }

    pub fn launches(&self) -> Vec<LinuxLaunch> {
        lock(&self.launches).clone()
    }
}

#[async_trait]
impl LinuxRunner for FakeLinuxRunner {
    fn availability(&self) -> LinuxRunnerStatus {
        self.status.clone()
    }

    async fn launch(&self, request: &LinuxLaunch) -> Result<StartedProcess, CoreError> {
        if let LinuxRunnerStatus::Unavailable { reason } = &self.status {
            return Err(CoreError::unsupported(reason.clone()));
        }
        lock(&self.launches).push(request.clone());
        let pid = next_fake_pid();
        Ok(StartedProcess {
            pid,
            pgid: pid,
            start_time: 1,
            wineserver: ProcRef {
                pid: 0,
                start_time: 0,
            },
            log: self.log.clone(),
        })
    }
}
