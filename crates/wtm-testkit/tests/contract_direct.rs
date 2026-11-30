//! `DirectWineExec` over `fake-wine`/`fake-wineserver` passes the same `WineExec` and
//! `PrefixProcesses` contract suites as the fakes (MILESTONES WP-0.4 tasks 2–4).

use wtm_testkit::FakeWineBins;
use wtm_testkit::contract::harnesses::DirectHarness;
use wtm_testkit::contract_suite;

fn bins() -> FakeWineBins {
    FakeWineBins::new(
        env!("CARGO_BIN_EXE_fake-wine"),
        env!("CARGO_BIN_EXE_fake-wineserver"),
    )
}

contract_suite!(wine_exec, direct_wine_exec, DirectHarness::new(&bins()));
contract_suite!(
    prefix_processes,
    direct_prefix_processes,
    DirectHarness::new(&bins())
);
