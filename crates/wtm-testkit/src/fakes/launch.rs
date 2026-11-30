//! `FakeLaunchModelDriver`: starts a plan's program through a [`FakePrefixProcesses`].

use super::{FakePrefixProcesses, lock};
use crate::fixtures;
use async_trait::async_trait;
use std::sync::Mutex;
use wtm_model::*;

/// Turns a `LaunchPlan` into a `ProcessSpec` (program, the plan's complete env, its launch model,
/// `wine.log` in the session dir) and spawns it on the wrapped host, recording every plan. Mac
/// native and external hand-offs are `Unsupported` (they do not start in a prefix).
#[derive(Clone)]
pub struct FakeLaunchModelDriver {
    processes: FakePrefixProcesses,
    plans: std::sync::Arc<Mutex<Vec<LaunchPlan>>>,
}

impl FakeLaunchModelDriver {
    pub fn new(processes: FakePrefixProcesses) -> FakeLaunchModelDriver {
        FakeLaunchModelDriver {
            processes,
            plans: Default::default(),
        }
    }

    pub fn processes(&self) -> &FakePrefixProcesses {
        &self.processes
    }

    pub fn plans(&self) -> Vec<LaunchPlan> {
        lock(&self.plans).clone()
    }
}

#[async_trait]
impl LaunchModelDriver for FakeLaunchModelDriver {
    async fn start(&self, plan: &LaunchPlan, io: &SessionIo) -> Result<StartedProcess, CoreError> {
        if io.cancel.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        if matches!(
            plan.launch_model,
            LaunchModel::NativeMac { .. } | LaunchModel::External { .. }
        ) {
            return Err(CoreError::unsupported(format!(
                "launch model {} does not start in a prefix",
                plan.launch_model.key()
            )));
        }
        lock(&self.plans).push(plan.clone());
        let class = match plan.kind {
            SessionKind::SteamClient => ProcClass::Steam,
            SessionKind::Tool(_) | SessionKind::Canary(_) => ProcClass::Tool,
            SessionKind::Game | SessionKind::Export(_) => ProcClass::Game,
        };
        let spec = ProcessSpec {
            prefix: plan.prefix.clone(),
            program: plan.program.clone(),
            extra_env: plan.env.clone(),
            launch_model: plan.launch_model.clone(),
            class,
            qos: plan.qos,
            log: fixtures::unix_path(&io.dir.as_path().join("wine.log"))?,
            ready: ReadyProbe::None,
            ready_deadline: plan.deadlines.first_window,
        };
        self.processes.spawn(spec, io).await
    }
}
