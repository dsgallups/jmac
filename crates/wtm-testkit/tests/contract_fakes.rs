//! Every seam fake passes its trait's contract suite (MILESTONES WP-0.4 tasks 1 and 2; M0 exit
//! criterion 4).

use wtm_model::LinuxRunnerStatus;
use wtm_testkit::contract::harnesses::*;
use wtm_testkit::contract_suite;

contract_suite!(wine_exec, fake_wine_exec, FakeProcessesHarness::new());
contract_suite!(
    prefix_processes,
    fake_prefix_processes,
    FakeProcessesHarness::new()
);
contract_suite!(
    runtime_provider,
    fake_runtime_provider,
    FakeRuntimeHarness::new()
);
contract_suite!(
    launch_model_driver,
    fake_launch_model_driver,
    FakeLaunchHarness::new()
);
contract_suite!(steam_auth, fake_steam_auth, FakeAuthHarness::new());
contract_suite!(
    library_provider,
    fake_library_provider,
    FakeLibraryHarness::new()
);
contract_suite!(
    steam_downloader,
    fake_steam_downloader,
    FakeDownloaderHarness::new()
);
contract_suite!(
    steam_client_host,
    fake_steam_client_host,
    FakeClientHostHarness
);
contract_suite!(secret_store, fake_secret_store, FakeSecretsHarness::new());
contract_suite!(
    catalog_source,
    fake_catalog_source,
    FakeCatalogHarness::new()
);
contract_suite!(update_source, fake_update_source, FakeUpdateHarness::new());
contract_suite!(
    linux_runner,
    fake_linux_runner_unavailable,
    FakeLinuxHarness::new(LinuxRunnerStatus::Unavailable {
        reason: "Linux-only: not supported yet".into()
    })
);
contract_suite!(
    linux_runner,
    fake_linux_runner_hand_off,
    FakeLinuxHarness::new(LinuxRunnerStatus::HandOff {
        handler: "steamac".into()
    })
);

/// The macro generates exactly the cases each suite module lists.
#[test]
fn contract_suite_lists_match() {
    use wtm_testkit::contract::SUITES;
    let generated: [(&str, &[&str]); 12] = [
        ("wine_exec", fake_wine_exec::GENERATED),
        ("prefix_processes", fake_prefix_processes::GENERATED),
        ("runtime_provider", fake_runtime_provider::GENERATED),
        ("launch_model_driver", fake_launch_model_driver::GENERATED),
        ("steam_auth", fake_steam_auth::GENERATED),
        ("library_provider", fake_library_provider::GENERATED),
        ("steam_downloader", fake_steam_downloader::GENERATED),
        ("steam_client_host", fake_steam_client_host::GENERATED),
        ("secret_store", fake_secret_store::GENERATED),
        ("catalog_source", fake_catalog_source::GENERATED),
        ("update_source", fake_update_source::GENERATED),
        ("linux_runner", fake_linux_runner_unavailable::GENERATED),
    ];
    for ((name, listed), (gname, generated_cases)) in SUITES.iter().zip(generated.iter()) {
        assert_eq!(name, gname);
        assert_eq!(
            listed, generated_cases,
            "suite {name}: the macro and CASES differ"
        );
    }
}

/// Every seam trait of `wtm_model::seams` has a fake (12 traits).
#[test]
fn every_seam_has_a_fake() {
    use std::sync::Arc;
    use wtm_model::*;
    use wtm_testkit::fakes::*;
    let d = tempfile::tempdir().unwrap();
    let host = FakePrefixProcesses::fixture().unwrap();
    let _: Arc<dyn RuntimeProvider> = Arc::new(FakeRuntimeProvider::new(d.path()));
    let _: Arc<dyn WineExec> = Arc::new(host.clone());
    let _: Arc<dyn PrefixProcesses> = Arc::new(host.clone());
    let _: Arc<dyn LaunchModelDriver> = Arc::new(FakeLaunchModelDriver::new(host));
    let _: Arc<dyn SteamAuth> = Arc::new(FakeSteamAuth::approving(test_account(0)));
    let _: Arc<dyn LibraryProvider> = Arc::new(FakeLibraryProvider::new());
    let _: Arc<dyn SteamDownloader> = Arc::new(FakeSteamDownloader::steamroom());
    let _: Arc<dyn SteamClientHost> =
        Arc::new(FakeSteamClientHost::new(SteamClientState::Absent, false));
    let _: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::new());
    let _: Arc<dyn CatalogSource> = Arc::new(FakeCatalogSource::fixture());
    let _: Arc<dyn UpdateSource> = Arc::new(FakeUpdateSource::new("0.1.0"));
    let _: Arc<dyn LinuxRunner> = Arc::new(FakeLinuxRunner::unavailable(
        wtm_testkit::fixtures::path("/tmp/x.log"),
    ));
    let _: Arc<dyn EventSink> = RecordingSink::new();
    let _: Arc<dyn ProgressObserver> = RecordingProgress::new();
}
