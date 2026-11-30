//! "Export as standalone .app" (ARCHITECTURE §15, §16.2 `/export/[id]`).

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::{ExportPreview, ExportRequestDto, ExportView, IpcError, JobIdDto};
use wintomac_core::model::GameId;

#[tauri::command]
#[specta::specta]
pub async fn export_preview(
    state: State<'_, AppState>,
    id: GameId,
    request: ExportRequestDto,
) -> Result<ExportPreview, IpcError> {
    Ok(state.core.export_preview(id, request).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn export_create(
    state: State<'_, AppState>,
    id: GameId,
    request: ExportRequestDto,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.export_create(id, request).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn exports_list(state: State<'_, AppState>) -> Result<Vec<ExportView>, IpcError> {
    Ok(state.core.exports_list().await?)
}

/// Re-exports a stale export (`wintomac://repair-export/<bundle-id>` lands here after the user
/// confirms).
#[tauri::command]
#[specta::specta]
pub async fn export_repair(
    state: State<'_, AppState>,
    bundle_id: String,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.export_repair(bundle_id).await?)
}
