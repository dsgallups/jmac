//! Engine commands (ARCHITECTURE §16.2 `/engines`, §16.3 "engines"): runtimes, renderers and the
//! experimental tier.

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::{ArtifactView, IpcError, JobIdDto, UninstallPreview};
use wintomac_core::model::ArtifactId;

#[tauri::command]
#[specta::specta]
pub async fn artifacts_list(state: State<'_, AppState>) -> Result<Vec<ArtifactView>, IpcError> {
    Ok(state.core.artifacts_list().await?)
}

/// "Install the game engine": one job (§8.3): the onboarding set, then the template and its
/// canaries. Resumable after `Interrupted`.
#[tauri::command]
#[specta::specta]
pub async fn onboard(state: State<'_, AppState>) -> Result<JobIdDto, IpcError> {
    Ok(state.core.onboard().await?)
}

/// `refetch`: download again even if the archive is kept.
#[tauri::command]
#[specta::specta]
pub async fn artifact_install(
    state: State<'_, AppState>,
    id: ArtifactId,
    refetch: bool,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.artifact_install(id, refetch).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn artifact_verify(
    state: State<'_, AppState>,
    id: ArtifactId,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.artifact_verify(id).await?)
}

/// What uninstalling would remove, with its referents.
#[tauri::command]
#[specta::specta]
pub async fn artifact_uninstall_preview(
    state: State<'_, AppState>,
    id: ArtifactId,
) -> Result<UninstallPreview, IpcError> {
    Ok(state.core.artifact_uninstall_preview(id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn artifact_uninstall(
    state: State<'_, AppState>,
    id: ArtifactId,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.artifact_uninstall(id).await?)
}

/// Shows or hides the experimental renderer tier.
#[tauri::command]
#[specta::specta]
pub async fn experimental_set(state: State<'_, AppState>, enabled: bool) -> Result<(), IpcError> {
    Ok(state.core.experimental_set(enabled).await?)
}
