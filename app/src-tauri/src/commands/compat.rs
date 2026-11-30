//! Compatibility hints (ARCHITECTURE §14): ProtonDB as a hint, never a verdict.

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::{AnticheatHintDto, IpcError, ProtonDbHint, ShareRunDto, ShareSnippetDto};
use wintomac_core::model::GameId;

#[tauri::command]
#[specta::specta]
pub async fn protondb_hint(
    state: State<'_, AppState>,
    appid: u32,
) -> Result<Option<ProtonDbHint>, IpcError> {
    Ok(state.core.protondb_hint(appid).await?)
}

/// The anti-cheat hint (AreWeAntiCheatYet's side-car); `null` without a side-car.
#[tauri::command]
#[specta::specta]
pub async fn anticheat_hint(
    state: State<'_, AppState>,
    appid: u32,
) -> Result<Option<AnticheatHintDto>, IpcError> {
    Ok(state.core.anticheat_hint(appid).await?)
}

/// "Share this result": the recipe snippet the UI copies to the clipboard.
#[tauri::command]
#[specta::specta]
pub async fn game_share_result(
    state: State<'_, AppState>,
    id: GameId,
    run: ShareRunDto,
) -> Result<ShareSnippetDto, IpcError> {
    Ok(state.core.game_share_result(id, run).await?)
}
