//! Contract suites: the conformance cases every implementation of a seam trait must pass, real
//! or fake (MILESTONES WP-0.4 task 2). One module per trait holds the cases, each an
//! `async fn case<H: Harness>(h: &H)` that panics on a violation; a harness supplies the
//! implementation under test plus the inputs the cases need (a running prefix, a known account,
//! …). [`contract_suite!`](crate::contract_suite) turns a harness into one `#[test]` per case:
//!
//! ```ignore
//! wtm_testkit::contract_suite!(secret_store, keychain, MyKeychainHarness::new());
//! wtm_testkit::contract_suite!(prefix_processes, supervisor, MySupervisorHarness::new().await);
//! ```
//!
//! The harness expression is evaluated inside each test's runtime (a current-thread tokio
//! runtime with timers), so it may use `.await`. Cases default to the fake-Wine script vocabulary
//! (a tool that exits N, hangs, prints), which the fakes and `fake-wine` both understand; a harness
//! over real Wine overrides those hooks with real programs (`cmd /c exit N`, `nowindow.exe`).
//!
//! The fakes' harnesses are in [`harnesses`]; `tests/contract_*.rs` run every suite on them and
//! the `wine_exec`/`prefix_processes` suites on `DirectWineExec` over `fake-wine`.

pub mod catalog_source;
pub mod harnesses;
pub mod launch_model_driver;
pub mod library_provider;
pub mod linux_runner;
pub mod prefix_processes;
pub mod runtime_provider;
pub mod secret_store;
pub mod steam_auth;
pub mod steam_client_host;
pub mod steam_downloader;
pub mod update_source;
pub mod wine_exec;

pub use catalog_source::CatalogSourceHarness;
pub use launch_model_driver::LaunchModelDriverHarness;
pub use library_provider::LibraryProviderHarness;
pub use linux_runner::LinuxRunnerHarness;
pub use prefix_processes::PrefixProcessesHarness;
pub use runtime_provider::RuntimeProviderHarness;
pub use secret_store::SecretStoreHarness;
pub use steam_auth::SteamAuthHarness;
pub use steam_client_host::SteamClientHostHarness;
pub use steam_downloader::SteamDownloaderHarness;
pub use update_source::UpdateSourceHarness;
pub use wine_exec::WineExecHarness;

/// Runs a case on a fresh current-thread runtime with timers enabled.
pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
    match tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
    {
        Ok(rt) => rt.block_on(f),
        Err(e) => panic!("cannot build the contract runtime: {e}"),
    }
}

/// Every case of every suite, by trait (what [`contract_suite!`](crate::contract_suite)
/// generates); `contract_suite_lists_match` keeps the macro and these lists in step.
pub const SUITES: [(&str, &[&str]); 12] = [
    ("wine_exec", wine_exec::CASES),
    ("prefix_processes", prefix_processes::CASES),
    ("runtime_provider", runtime_provider::CASES),
    ("launch_model_driver", launch_model_driver::CASES),
    ("steam_auth", steam_auth::CASES),
    ("library_provider", library_provider::CASES),
    ("steam_downloader", steam_downloader::CASES),
    ("steam_client_host", steam_client_host::CASES),
    ("secret_store", secret_store::CASES),
    ("catalog_source", catalog_source::CASES),
    ("update_source", update_source::CASES),
    ("linux_runner", linux_runner::CASES),
];

/// Generates one `#[test]` per contract case for a harness:
/// `contract_suite!(<trait>, <module name>, <harness expression>)`, where `<trait>` is one of
/// `wine_exec`, `prefix_processes` (which includes the `wine_exec` cases), `runtime_provider`,
/// `launch_model_driver`, `steam_auth`, `library_provider`, `steam_downloader`,
/// `steam_client_host`, `secret_store`, `catalog_source`, `update_source`, `linux_runner`.
#[macro_export]
macro_rules! contract_suite {
    (wine_exec, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            wine_exec,
            $name,
            $harness,
            [
                exit_codes_are_reported,
                a_hang_is_killed_at_the_deadline,
                output_lands_in_a_log_file,
                each_run_gets_its_own_log,
                tools_get_the_prefix_environment,
                elapsed_is_measured,
            ]
        );
    };
    (prefix_processes, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            prefix_processes,
            $name,
            $harness,
            [
                exit_codes_are_reported,
                a_hang_is_killed_at_the_deadline,
                output_lands_in_a_log_file,
                each_run_gets_its_own_log,
                tools_get_the_prefix_environment,
                elapsed_is_measured,
                ensure_server_issues_a_handle_for_the_prefix,
                ensure_server_is_idempotent,
                unknown_prefix_is_not_found,
                spawn_returns_a_live_process_with_its_log,
                extra_env_reaches_the_process,
                log_line_probe_waits_for_the_line,
                ready_deadline_fails_and_leaves_nothing,
                exit_before_ready_is_an_error,
                cancelled_session_spawns_nothing,
                prefix_keys_cannot_be_overridden,
                reg_import_takes_registry_ops_only,
                stop_kill_all_ends_every_process,
                stop_terminate_ends_game_processes,
                attach_makes_a_prefix_known,
                attach_refuses_a_runtime_the_prefix_is_not_bound_to,
                stop_game_class_leaves_the_steam_client,
                stop_graceful_closes_game_processes,
                stop_session_ends_only_that_session,
                server_displays_has_nothing_to_tell_without_a_server,
            ]
        );
    };
    (runtime_provider, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            runtime_provider,
            $name,
            $harness,
            [
                offers_only_catalog_runtimes,
                provision_returns_the_facts_of_the_spec,
                provisioned_runtime_builds_a_prefix_env,
                cancelled_job_provisions_nothing,
                unoffered_spec_is_refused,
            ]
        );
    };
    (launch_model_driver, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            launch_model_driver,
            $name,
            $harness,
            [
                start_returns_a_live_process,
                cancelled_session_starts_nothing,
                hand_off_models_do_not_start_in_a_prefix,
            ]
        );
    };
    (steam_auth, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            steam_auth,
            $name,
            $harness,
            [
                qr_challenge_is_well_formed,
                polling_reaches_approval_without_printing_tokens,
                access_token_after_approval,
                access_token_without_approval_is_unsupported,
                unknown_challenge_never_approves,
            ]
        );
    };
    (library_provider, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            library_provider,
            $name,
            $harness,
            [owned_apps_are_unique, unknown_account_needs_sign_in,]
        );
    };
    (steam_downloader, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            steam_downloader,
            $name,
            $harness,
            [
                caps_are_stable,
                install_writes_into_dest_and_reports_bytes,
                manifest_only_lists_files_without_writing,
                cancelled_job_installs_nothing,
            ]
        );
    };
    (steam_client_host, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            steam_client_host,
            $name,
            $harness,
            [
                ready_client_is_ready_at_once,
                login_is_never_shown_without_show_login,
                cancelled_job_fails_cancelled,
            ]
        );
    };
    (secret_store, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            secret_store,
            $name,
            $harness,
            [
                put_get_round_trip,
                missing_key_is_none,
                delete_removes_and_is_idempotent,
                keys_are_independent,
                secrets_never_print,
            ]
        );
    };
    (catalog_source, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            catalog_source,
            $name,
            $harness,
            [
                blob_has_every_catalog_file,
                blob_parses_and_validates,
                rev_is_stable_between_calls,
            ]
        );
    };
    (update_source, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            update_source,
            $name,
            $harness,
            [
                release_matches_the_channel,
                release_is_newer_than_the_running_version,
                release_page_is_https,
            ]
        );
    };
    (linux_runner, $name:ident, $harness:expr) => {
        $crate::__contract_mod!(
            linux_runner,
            $name,
            $harness,
            [launch_agrees_with_availability,]
        );
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __contract_mod {
    ($module:ident, $name:ident, $harness:expr, [$($case:ident),* $(,)?]) => {
        mod $name {
            #[allow(unused_imports)]
            use super::*;
            $(
                #[test]
                fn $case() {
                    $crate::contract::block_on(async {
                        let harness = $harness;
                        $crate::contract::$module::$case(&harness).await;
                    });
                }
            )*
            /// The cases generated here, for the coverage test.
            #[allow(dead_code)]
            pub const GENERATED: &[&str] = &[$(stringify!($case)),*];
        }
    };
}

/// Asserts that `r` failed with `kind`.
#[track_caller]
pub fn assert_kind<T: std::fmt::Debug>(
    r: Result<T, wtm_model::CoreError>,
    kind: wtm_model::ErrorKind,
) {
    match r {
        Ok(v) => panic!("expected a {kind} error, got Ok({v:?})"),
        Err(e) => assert_eq!(e.kind, kind, "expected {kind}, got {e:?}"),
    }
}

/// Asserts that `r` failed because of cancellation.
#[track_caller]
pub fn assert_cancelled<T: std::fmt::Debug>(r: Result<T, wtm_model::CoreError>) {
    match r {
        Ok(v) => panic!("expected cancellation, got Ok({v:?})"),
        Err(e) => assert!(e.is_cancellation(), "expected cancellation, got {e:?}"),
    }
}
