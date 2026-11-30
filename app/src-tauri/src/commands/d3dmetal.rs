//! D3DMetal guided import (ARCHITECTURE §8.4): never downloaded, never bundled; the user's own
//! GPTK disk image is imported read-only.

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::{DmgCandidate, IpcError, JobIdDto};

/// A GPTK disk image found in the usual places (Downloads), if any.
#[tauri::command]
#[specta::specta]
pub async fn d3dmetal_detect(state: State<'_, AppState>) -> Result<Option<DmgCandidate>, IpcError> {
    Ok(state.core.d3dmetal_detect().await?)
}

/// `dmg` is a path the user picked (`pick_path("dmg")`); the core validates it.
#[tauri::command]
#[specta::specta]
pub async fn d3dmetal_import(
    state: State<'_, AppState>,
    dmg: String,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.d3dmetal_import(dmg).await?)
}
