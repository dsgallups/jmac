//! Every IPC command (ARCHITECTURE §16.3). `commands/<domain>.rs` mirrors
//! `wintomac-core/src/api/<domain>.rs`; each command is `async`, returns `Result<T, IpcError>` and
//! is a one-line call into `CoreApi`. `app.rs` holds the app-level commands (deep links and menu
//! clicks, pickers and alerts, UI error reports, the self-test hand-shake).
//!
//! The commands that start something the app's quit would not stop (a game, a Wine program, the
//! Steam client, a job) first ask `AppState::quit`, and refuse with `Busy` once the quit began
//! ([`crate::quit::QuitGate::refuse_new_work`]).
//!
//! [`specta_builder`] is the single list: it feeds both the invoke handler and `bindings.ts`.

pub mod app;
pub mod artifacts;
pub mod compat;
pub mod controllers;
pub mod d3dmetal;
pub mod diag;
pub mod export;
pub mod jobs;
pub mod library;
pub mod linux;
pub mod prefix;
pub mod sessions;
pub mod steam;
pub mod storage;
pub mod system;
#[cfg(test)]
mod tests;

use tauri_specta::collect_commands;
use wintomac_core::api::*;
use wintomac_core::model::{CoreEvent, LogLine};

/// The `CoreApi` methods that cross IPC (§16.3), by their Tauri command name. The CLI-only methods
/// (`plan`, `run`, `job_wait`, `steam_library`, …; contract-changes "WP-0.3" item 3) are not here.
pub const CORE_COMMANDS: [&str; 78] = [
    // system
    "subscribe",
    "app_info",
    "doctor",
    "doctor_kill_leaks",
    "doctor_reindex",
    "settings_get",
    "settings_set",
    "reveal",
    "open_known_page",
    "rosetta_install",
    "cli_link_status",
    "cli_link_install",
    // engines
    "artifacts_list",
    "onboard",
    "artifact_install",
    "artifact_verify",
    "artifact_uninstall_preview",
    "artifact_uninstall",
    "experimental_set",
    "d3dmetal_detect",
    "d3dmetal_import",
    // prefixes
    "snapshots_list",
    "prefix_rollback",
    "prefix_reset",
    // library and play
    "games_list",
    "game_get",
    "game_add_local",
    "game_run_installer",
    "game_explain",
    "game_overrides_set",
    "game_overrides_get",
    "game_reset_learned",
    "game_warm",
    "game_remove",
    "game_play",
    "session_stop",
    "session_log_tail",
    "session_frames",
    // steam
    "steam_signin_begin",
    "steam_signin_cancel",
    "steam_signout",
    "steam_status",
    "steam_library_refresh",
    "steam_install",
    "steam_uninstall",
    "steam_uninstall_copy",
    "steam_verify",
    "steam_adopt",
    "steam_client_show",
    "steam_client_stop",
    "steam_client_repair",
    "library_folders_list",
    "library_folder_add",
    "library_folder_remove",
    "game_open_external",
    // storage and app lifecycle
    "storage_report",
    "storage_purge",
    "update_check",
    "app_location",
    "uninstall_preview",
    "uninstall",
    // compat, export, controllers, diagnostics
    "protondb_hint",
    "anticheat_hint",
    "game_share_result",
    "export_preview",
    "export_create",
    "exports_list",
    "export_repair",
    "controllers_list",
    "controllers_test",
    "controllers_set_raw_hid",
    "canaries_run",
    "diag_bundle",
    "diag_redact",
    "canary_reports",
    // jobs
    "job_cancel",
    "job_pause",
    "job_resume",
];

/// The app-level commands.
pub const APP_COMMANDS: [&str; 10] = [
    "app_subscribe",
    "pick_path",
    "confirm_destructive",
    "report_ui_error",
    "selftest_config",
    "selftest_report",
    "selftest_menu",
    "selftest_probe",
    "open_release_page",
    "notifications_ask",
];

/// The one source of truth for commands and exported types, for the runtime `$rt` (`tauri::Wry` in
/// the app, `tauri::test::MockRuntime` in the command tests). A macro, because specta cannot
/// collect a generic command (`pick_path::<R>`) inside a generic function.
macro_rules! builder_for {
    ($rt:ty) => {
    tauri_specta::Builder::<$rt>::new()
        .commands(collect_commands![
            system::subscribe,
            system::app_info,
            system::doctor,
            system::doctor_kill_leaks,
            system::doctor_reindex,
            system::settings_get,
            system::settings_set,
            system::reveal,
            system::open_known_page,
            system::rosetta_install,
            system::cli_link_status,
            system::cli_link_install,
            artifacts::artifacts_list,
            artifacts::onboard,
            artifacts::artifact_install,
            artifacts::artifact_verify,
            artifacts::artifact_uninstall_preview,
            artifacts::artifact_uninstall,
            artifacts::experimental_set,
            d3dmetal::d3dmetal_detect,
            d3dmetal::d3dmetal_import,
            prefix::snapshots_list,
            prefix::prefix_rollback,
            prefix::prefix_reset,
            library::games_list,
            library::game_get,
            library::game_add_local,
            library::game_run_installer,
            library::game_explain,
            library::game_overrides_set,
            library::game_overrides_get,
            library::game_reset_learned,
            library::game_warm,
            library::game_remove,
            sessions::game_play,
            sessions::session_stop,
            sessions::session_log_tail,
            sessions::session_frames,
            steam::steam_signin_begin,
            steam::steam_signin_cancel,
            steam::steam_signout,
            steam::steam_status,
            steam::steam_library_refresh,
            steam::steam_install,
            steam::steam_uninstall,
            steam::steam_uninstall_copy,
            steam::steam_verify,
            steam::steam_adopt,
            steam::steam_client_show,
            steam::steam_client_stop,
            steam::steam_client_repair,
            steam::library_folders_list,
            steam::library_folder_add,
            steam::library_folder_remove,
            linux::game_open_external,
            storage::storage_report,
            storage::storage_purge,
            storage::update_check,
            storage::app_location,
            storage::uninstall_preview,
            storage::uninstall,
            compat::protondb_hint,
            compat::anticheat_hint,
            compat::game_share_result,
            export::export_preview,
            export::export_create,
            export::exports_list,
            export::export_repair,
            controllers::controllers_list,
            controllers::controllers_test,
            controllers::controllers_set_raw_hid,
            diag::canaries_run,
            diag::diag_bundle,
            diag::diag_redact,
            diag::canary_reports,
            jobs::job_cancel,
            jobs::job_pause,
            jobs::job_resume,
            app::app_subscribe,
            app::pick_path::<$rt>,
            app::confirm_destructive::<$rt>,
            app::report_ui_error,
            app::selftest_config,
            app::selftest_report::<$rt>,
            app::selftest_menu::<$rt>,
            app::selftest_probe::<$rt>,
            app::open_release_page::<$rt>,
            app::notifications_ask,
        ])
        // The IPC types the core's own export registers (`wintomac-core/tests/specta_export.rs`),
        // so bindings.ts has every one of them even before a command returns it.
        .typ::<CoreEvent>()
        .typ::<LogLine>()
        .typ::<IpcError>()
        .typ::<PrefixView>()
        .typ::<D3dMetalStatus>()
        .typ::<DoctorOptions>()
        .typ::<InputEvent>()
        .constant("CONTRACT_VERSION", wintomac_core::CONTRACT_VERSION)
        .error_handling(tauri_specta::ErrorHandlingMode::Result)
        // The unified serde format (contract-changes "WP-0.3" item 5): one TS name per type.
        .disable_serde_phases()
    };
}
/// The app's builder: feeds the invoke handler and `bindings.ts`.
pub fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    builder_for!(tauri::Wry)
}

/// The same builder on Tauri's mock runtime, for the command tests.
#[cfg(test)]
pub fn mock_builder() -> tauri_specta::Builder<tauri::test::MockRuntime> {
    builder_for!(tauri::test::MockRuntime)
}
