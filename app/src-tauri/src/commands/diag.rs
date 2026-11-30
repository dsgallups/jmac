//! Diagnostics (ARCHITECTURE §18, §16.2 `/diagnostics`): canaries and the diagnostics bundle.

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::{CanaryRowView, CanaryScopeDto, DiagScopeDto, IpcError, JobIdDto};

#[tauri::command]
#[specta::specta]
pub async fn canaries_run(
    state: State<'_, AppState>,
    scope: CanaryScopeDto,
) -> Result<JobIdDto, IpcError> {
    state.quit.refuse_new_work()?;
    Ok(state.core.canaries_run(scope).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn diag_bundle(
    state: State<'_, AppState>,
    scope: DiagScopeDto,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.diag_bundle(scope).await?)
}

/// `text` with what a diagnostics bundle redacts replaced (the home folder as `~`, account and
/// host names, Steam ids, tokens): Copy Diagnostics runs its text through it (contract-changes
/// "M4.5: polish" item 2).
#[tauri::command]
#[specta::specta]
pub async fn diag_redact(state: State<'_, AppState>, text: String) -> Result<String, IpcError> {
    Ok(state.core.diag_redact(text).await?)
}

/// The canary matrix: the last run of each case on this macOS build and artifact set.
#[tauri::command]
#[specta::specta]
pub async fn canary_reports(state: State<'_, AppState>) -> Result<Vec<CanaryRowView>, IpcError> {
    Ok(state.core.canary_reports().await?)
}
