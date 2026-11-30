//! System commands (ARCHITECTURE §16.3 "system"): the event bus, versions, doctor, settings and
//! Finder reveal. Each command is a one-line call into `CoreApi`.

use crate::dock::DockTee;
use crate::notify::NotifyTee;
use crate::sink::ChannelSink;
use crate::state::AppState;
use std::sync::Arc;
use tauri::State;
use tauri::ipc::Channel;
use wintomac_core::api::{
    AppInfo, CliLinkView, DoctorOptions, DoctorReport, IpcError, KnownPage, PathRef, Settings,
    SettingsPatch, Snapshot,
};
use wintomac_core::model::CoreEvent;

/// Registers the UI's event channel (a re-subscribe, e.g. after a reload, replaces the previous
/// one) and returns the snapshot to reduce later events onto.
#[tauri::command]
#[specta::specta]
pub async fn subscribe(
    state: State<'_, AppState>,
    on_event: Channel<CoreEvent>,
) -> Result<Snapshot, IpcError> {
    // The Dock tile and the notifier sit in front of the channel (`dock::DockTee`,
    // `notify::NotifyTee`), so they follow the same events and start from the same snapshot as
    // the UI.
    state.dock.begin();
    let sink = DockTee::new(Arc::new(ChannelSink::new(on_event)), state.dock.clone());
    let sink = NotifyTee::new(Arc::new(sink), state.notifier.clone());
    match state.core.subscribe(Arc::new(sink)).await {
        Ok(snapshot) => {
            state.dock.snapshot(&snapshot.jobs);
            state.notifier.snapshot(&snapshot);
            // After the channel is in place, so the "a newer wintomac exists" notice has a
            // subscriber. A reload repeats it from the core's daily cache (no second request).
            if !state.mode.is_selftest() {
                let core = state.core.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = core.update_check_daily().await {
                        log::warn!("update check: {}", e.message);
                    }
                });
            }
            Ok(snapshot)
        }
        Err(e) => {
            state.dock.abort();
            Err(e.into())
        }
    }
}

/// Versions, build kind, data root kind and whether this is `FakeCore`. The UI compares
/// `contractVersion` with the `CONTRACT_VERSION` it was generated against.
#[tauri::command]
#[specta::specta]
pub async fn app_info(state: State<'_, AppState>) -> Result<AppInfo, IpcError> {
    Ok(state.core.app_info().await?)
}

/// The system check (`/welcome`, `/diagnostics`).
#[tauri::command]
#[specta::specta]
pub async fn doctor(state: State<'_, AppState>) -> Result<DoctorReport, IpcError> {
    Ok(state.core.doctor(DoctorOptions::default()).await?)
}

/// "Stop Leftover Programs" on `/diagnostics` (WP-4.5.2, G12): `doctor --kill-leaks`, which ends
/// only the Wine processes no live session or host claims, then reports as `doctor --leaks`.
#[tauri::command]
#[specta::specta]
pub async fn doctor_kill_leaks(state: State<'_, AppState>) -> Result<DoctorReport, IpcError> {
    let o = DoctorOptions {
        kill_leaks: true,
        ..DoctorOptions::default()
    };
    Ok(state.core.doctor(o).await?)
}

/// "Rebuild Index" on `/diagnostics` (WP-4.5.2, G12): `doctor --reindex`, the store's rows rebuilt
/// from the files on disk (§5 rule 1), then the checks.
#[tauri::command]
#[specta::specta]
pub async fn doctor_reindex(state: State<'_, AppState>) -> Result<DoctorReport, IpcError> {
    let o = DoctorOptions {
        reindex: true,
        ..DoctorOptions::default()
    };
    Ok(state.core.doctor(o).await?)
}

/// "Install Rosetta" (CCR-1.9-2; WP-4.5.2, G5): macOS's own Rosetta offer, through the bundle's
/// x86_64 helper. The UI checks again when the app is active again.
#[tauri::command]
#[specta::specta]
pub async fn rosetta_install(state: State<'_, AppState>) -> Result<(), IpcError> {
    Ok(state.core.rosetta_install().await?)
}

/// Settings' "Use jmac in Terminal" (WP-4.5.2, G11).
#[tauri::command]
#[specta::specta]
pub async fn cli_link_status(state: State<'_, AppState>) -> Result<CliLinkView, IpcError> {
    Ok(state.core.cli_link_status().await?)
}

/// Creates `~/.local/bin/jmac` (WP-4.5.2, G11).
#[tauri::command]
#[specta::specta]
pub async fn cli_link_install(state: State<'_, AppState>) -> Result<CliLinkView, IpcError> {
    Ok(state.core.cli_link_install().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn settings_get(state: State<'_, AppState>) -> Result<Settings, IpcError> {
    Ok(state.core.settings_get().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn settings_set(
    state: State<'_, AppState>,
    patch: SettingsPatch,
) -> Result<Settings, IpcError> {
    let settings = state.core.settings_set(patch).await?;
    crate::apply_verbose_logs(settings.verbose_logs);
    Ok(settings)
}

/// Shows a location the core knows in Finder (raw paths never cross IPC).
#[tauri::command]
#[specta::specta]
pub async fn reveal(state: State<'_, AppState>, path: PathRef) -> Result<(), IpcError> {
    Ok(state.core.reveal(path).await?)
}

/// Opens one of the core's fixed web pages (Apple's GPTK page) in the default browser: the UI
/// names the page, never a URL.
#[tauri::command]
#[specta::specta]
pub async fn open_known_page(state: State<'_, AppState>, page: KnownPage) -> Result<(), IpcError> {
    Ok(state.core.open_known_page(page).await?)
}
