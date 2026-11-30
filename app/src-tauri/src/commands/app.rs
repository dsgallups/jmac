//! App-level commands that are not `CoreApi` calls: the app event channel (deep links, menu
//! clicks), native pickers and alerts, UI error reports and the self-test hand-shake
//! (ARCHITECTURE §16.1, §16.3, §16.4, S05 §3).

use crate::alert::{self, ConfirmPrompt, PickKind};
use crate::events::AppEvent;
use crate::events::AppSnapshot;
use crate::menu::{self, MenuAction};
use crate::selftest::{self, SelftestConfig, SelftestProbe, SelftestReport};
use crate::state::AppState;
use serde::Deserialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Runtime, State};
use wintomac_core::api::IpcError;
use wintomac_core::model::CoreError;

/// Registers the UI's app-event channel (deep links) and returns the links that arrived before.
#[tauri::command]
#[specta::specta]
pub async fn app_subscribe(
    state: State<'_, AppState>,
    on_event: Channel<AppEvent>,
) -> Result<AppSnapshot, IpcError> {
    Ok(state.app_events.subscribe(on_event))
}

/// Shows the native open panel. Resolves with the chosen path (which the core validates when it
/// is passed on) or `null` on cancel. Self-test runs never open a panel and get `null`.
#[tauri::command]
#[specta::specta]
pub async fn pick_path<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    kind: PickKind,
) -> Result<Option<String>, IpcError> {
    if state.mode.is_selftest() {
        return Ok(None);
    }
    Ok(alert::pick(&app, kind).await)
}

/// Asks before a destructive action (artifact uninstall, purge) with a native alert. `true` only
/// when the user chose the destructive button. Self-test runs never show an alert and get `false`
/// (nothing destructive runs unattended).
#[tauri::command]
#[specta::specta]
pub async fn confirm_destructive<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    prompt: ConfirmPrompt,
) -> Result<bool, IpcError> {
    if state.mode.is_selftest() {
        return Ok(false);
    }
    Ok(alert::confirm(&app, &prompt).await)
}

/// An error the UI caught (the root error boundary, an unhandled rejection). Logged; never holds
/// environment values or tokens.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiErrorReport {
    pub message: String,
    /// The JavaScript stack, if any.
    #[serde(default)]
    pub stack: Option<String>,
    /// The route the error happened on (`/library`).
    pub route: String,
}

/// Longest message or stack kept in the log.
const MAX_REPORT: usize = 8 * 1024;

fn clip(s: &str) -> &str {
    match s.char_indices().nth(MAX_REPORT) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn report_ui_error(report: UiErrorReport) -> Result<(), IpcError> {
    log::error!(
        "ui error on {}: {}\n{}",
        clip(&report.route),
        clip(&report.message),
        clip(report.stack.as_deref().unwrap_or("<no stack>"))
    );
    Ok(())
}

/// The suite to run when `WINTOMAC_SELFTEST` is set, `null` otherwise.
#[tauri::command]
#[specta::specta]
pub async fn selftest_config(
    state: State<'_, AppState>,
) -> Result<Option<SelftestConfig>, IpcError> {
    Ok(selftest::config(&state.mode))
}

/// Prints `SELFTEST {json}` on stdout and exits: 0 when the report passed for the suite that was
/// asked for, 1 otherwise. Refused outside a self-test run, so a page cannot quit the app.
#[tauri::command]
#[specta::specta]
pub async fn selftest_report<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    report: SelftestReport,
) -> Result<(), IpcError> {
    let Some(code) = selftest::finish(&state.mode, &report) else {
        return Err(CoreError::invalid_input("Not a self-test run").into());
    };
    app.exit(code);
    Ok(())
}

/// Self-test only: performs a menu item as if it was clicked (the same path as a click, through
/// the app-event channel, without bringing the window forward). Refused outside a self-test run.
#[tauri::command]
#[specta::specta]
pub async fn selftest_menu<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    action: MenuAction,
) -> Result<(), IpcError> {
    if !state.mode.is_selftest() {
        return Err(CoreError::invalid_input("Not a self-test run").into());
    }
    menu::send(&app, action);
    Ok(())
}

/// Self-test only: what the native shell shows (the Dock tile, the installed menu bar's app
/// items). Refused outside a self-test run.
#[tauri::command]
#[specta::specta]
pub async fn selftest_probe<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> Result<SelftestProbe, IpcError> {
    if !state.mode.is_selftest() {
        return Err(CoreError::invalid_input("Not a self-test run").into());
    }
    let dock = state.dock.shown();
    Ok(SelftestProbe {
        dock_badge: dock.badge,
        dock_bar: dock.progress.is_some(),
        dock_percent: dock.progress.flatten(),
        menu: menu::installed(&app),
        notifications: state.notifier.records(),
    })
}

/// "Open Download Page" (§24): opens the release page of the last `update_check` that found a
/// newer wintomac in the default browser (the opener plugin, from Rust). Only that `https://`
/// URL can be opened, so a page cannot open anything else. `false` when there is none, and always
/// in a self-test run (nothing opens unattended).
#[tauri::command]
#[specta::specta]
pub async fn open_release_page<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> Result<bool, IpcError> {
    if state.mode.is_selftest() {
        return Ok(false);
    }
    let Some(url) = state.release_page() else {
        return Ok(false);
    };
    use tauri_plugin_opener::OpenerExt;
    match app.opener().open_url(url, None::<&str>) {
        Ok(()) => Ok(true),
        Err(e) => Err(CoreError::internal(format!("The release page did not open: {e}")).into()),
    }
}

/// "Start Playing" at the end of /welcome (M4.5 WP-4.5.1, G37): posts wintomac's first
/// notification, so that macOS asks whether wintomac may notify now, beside the page's line on
/// why, and not at a game's "Ready to play" ([`crate::notify::Notifier::ask`]). Once per run, and
/// never in a self-test run (recorded only). `true` when the note was handed to macOS.
#[tauri::command]
#[specta::specta]
pub async fn notifications_ask(state: State<'_, AppState>) -> Result<bool, IpcError> {
    Ok(state.notifier.ask())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_error_reports_are_clipped() {
        let long = "x".repeat(MAX_REPORT + 10);
        assert_eq!(clip(&long).len(), MAX_REPORT);
        assert_eq!(clip("short"), "short");
        let multibyte = "é".repeat(MAX_REPORT + 1);
        assert_eq!(clip(&multibyte).chars().count(), MAX_REPORT);
    }
}
