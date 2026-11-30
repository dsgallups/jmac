//! The supervisor passes the same `WineExec`, `PrefixProcesses` and `LaunchModelDriver` contract
//! suites as the testkit fakes and `DirectWineExec` (MILESTONES WP-0.4 task 2), over
//! `fake-wine`/`fake-wineserver` (T1).

mod common;

use common::*;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use wtm_model::*;
use wtm_testkit::contract::{LaunchModelDriverHarness, PrefixProcessesHarness, WineExecHarness};
use wtm_testkit::contract_suite;
use wtm_testkit::fixtures;
use wtm_testkit::script::Script;

struct SupHarness {
    w: World,
}

impl SupHarness {
    async fn new() -> SupHarness {
        SupHarness {
            w: World::new().await,
        }
    }
}

impl WineExecHarness for SupHarness {
    fn exec(&self) -> Arc<dyn WineExec> {
        Arc::new(self.w.sup.clone())
    }

    async fn handle(&self) -> PrefixHandle {
        match self.w.sup.ensure_server(&self.w.id(), Linger::GAME).await {
            Ok(h) => h,
            Err(e) => panic!("ensure_server: {e:?}"),
        }
    }
}

impl PrefixProcessesHarness for SupHarness {
    fn processes(&self) -> Arc<dyn PrefixProcesses> {
        Arc::new(self.w.sup.clone())
    }
    fn prefix(&self) -> PrefixId {
        self.w.id()
    }
    fn unknown_prefix(&self) -> PrefixId {
        PrefixId::scratch("unknown", "00000000").unwrap_or_else(|e| panic!("{e}"))
    }
    fn session_io(&self) -> SessionIo {
        self.w.io()
    }
    fn log_path(&self, name: &str) -> UnixPath {
        let n = self.w.seq.fetch_add(1, Ordering::Relaxed);
        fixtures::path(self.w.root().join("logs").join(format!("{name}-{n}.log")))
    }
    /// Asks the OS (`ps`, zombies excluded), not the supervisor's own bookkeeping.
    fn is_alive(&self, p: &StartedProcess) -> bool {
        live(p.pid)
    }
    fn live_processes(&self) -> usize {
        self.w.sup.live_processes(&self.w.id())
    }
    fn fresh_prefix(&self) -> (InstalledPrefix, InstalledRuntime) {
        let n = self.w.seq.fetch_add(1, Ordering::Relaxed);
        let p = fixtures::scratch_prefix(
            &self.w.root().join("fresh"),
            &format!("fresh{n}"),
            &self.w.rt,
            SyncMode::Msync,
        )
        .unwrap_or_else(|e| panic!("{e:?}"));
        std::fs::create_dir_all(p.pfx.as_path()).unwrap_or_else(|e| panic!("{e}"));
        (p, self.w.rt.clone())
    }
    /// Sessions start through `LaunchModelDriver::start`.
    async fn start_in_session(&self, program: Program) -> Option<(SessionId, StartedProcess)> {
        let plan = self.w.plan(program, Deadlines::default());
        let p = self
            .w
            .sup
            .start(&plan, &self.w.io())
            .await
            .unwrap_or_else(|e| panic!("start: {e:?}"));
        let id = self
            .w
            .sup
            .session_of(p.pid)
            .unwrap_or_else(|| panic!("no session for pid {}", p.pid));
        Some((id, p))
    }
}

impl LaunchModelDriverHarness for SupHarness {
    fn driver(&self) -> Arc<dyn LaunchModelDriver> {
        Arc::new(self.w.sup.clone())
    }
    fn plan(&self) -> LaunchPlan {
        self.w.plan(Script::hangs().program(), Deadlines::default())
    }
    fn session_io(&self) -> SessionIo {
        self.w.io()
    }
    fn is_alive(&self, p: &StartedProcess) -> bool {
        live(p.pid)
    }
    async fn cleanup(&self) {
        let _ = self.w.sup.shutdown().await;
    }
}

contract_suite!(wine_exec, supervisor_wine_exec, SupHarness::new().await);
contract_suite!(
    prefix_processes,
    supervisor_prefix_processes,
    SupHarness::new().await
);
contract_suite!(
    launch_model_driver,
    supervisor_launch_model_driver,
    SupHarness::new().await
);
