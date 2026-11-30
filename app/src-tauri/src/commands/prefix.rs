//! Prefix commands the UI uses (Advanced: snapshots, restore last good, reset). `target` is a game
//! id from the UI.

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::{IpcError, JobIdDto, PrefixTarget, SnapshotView};

#[tauri::command]
#[specta::specta]
pub async fn snapshots_list(
    state: State<'_, AppState>,
    target: PrefixTarget,
) -> Result<Vec<SnapshotView>, IpcError> {
    Ok(state.core.snapshots_list(target).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn prefix_rollback(
    state: State<'_, AppState>,
    target: PrefixTarget,
    snapshot: String,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.prefix_rollback(target, snapshot).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn prefix_reset(
    state: State<'_, AppState>,
    target: PrefixTarget,
    keep_saves: bool,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.prefix_reset(target, keep_saves).await?)
}
