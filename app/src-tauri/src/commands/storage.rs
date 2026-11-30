//! Storage, updates and uninstalling wintomac (ARCHITECTURE §16.2 `/storage`, `/settings`, §24).

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::{
    AppLocation, IpcError, JobIdDto, PurgeSpecDto, ReleaseInfoDto, StorageReport,
    UninstallOptionsDto, UninstallPreview,
};

#[tauri::command]
#[specta::specta]
pub async fn storage_report(state: State<'_, AppState>) -> Result<StorageReport, IpcError> {
    Ok(state.core.storage_report().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn storage_purge(
    state: State<'_, AppState>,
    spec: PurgeSpecDto,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.storage_purge(spec).await?)
}

/// "Check now" (§24): a newer release, if any. Its release page is the one URL
/// `open_release_page` may open.
#[tauri::command]
#[specta::specta]
pub async fn update_check(state: State<'_, AppState>) -> Result<Option<ReleaseInfoDto>, IpcError> {
    let found = state.core.update_check().await?;
    state.set_release_page(found.as_ref().map(|r| r.url.clone()));
    Ok(found)
}

#[tauri::command]
#[specta::specta]
pub async fn uninstall_preview(
    state: State<'_, AppState>,
    options: UninstallOptionsDto,
) -> Result<UninstallPreview, IpcError> {
    Ok(state.core.uninstall_preview(options).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn uninstall(
    state: State<'_, AppState>,
    options: UninstallOptionsDto,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.uninstall(options).await?)
}

/// Where the running app is and what to show at start (§24 "Translocation").
#[tauri::command]
#[specta::specta]
pub async fn app_location(state: State<'_, AppState>) -> Result<AppLocation, IpcError> {
    Ok(state.core.app_location().await?)
}
