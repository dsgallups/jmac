//! Job control (`/downloads`): progress itself arrives as `JobEvent`s on the event bus.

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::IpcError;
use wintomac_core::model::JobId;

#[tauri::command]
#[specta::specta]
pub async fn job_cancel(state: State<'_, AppState>, id: JobId) -> Result<(), IpcError> {
    Ok(state.core.job_cancel(id).await?)
}

/// Stops a download keeping what it fetched; `job_resume` continues it.
#[tauri::command]
#[specta::specta]
pub async fn job_pause(state: State<'_, AppState>, id: JobId) -> Result<(), IpcError> {
    Ok(state.core.job_pause(id).await?)
}

/// Resumes an interrupted job (from its completed steps and `.part` files), also one a process
/// that ended left behind.
#[tauri::command]
#[specta::specta]
pub async fn job_resume(state: State<'_, AppState>, id: JobId) -> Result<(), IpcError> {
    state.quit.refuse_new_work()?;
    Ok(state.core.job_resume(id).await?)
}
