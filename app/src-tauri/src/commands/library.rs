//! Library commands (ARCHITECTURE §16.2 `/library`, `/game/[id]`).

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::{
    AddLocalGame, EffectiveConfigView, GameDetail, GamePage, GameQuery, GameSummary, IpcError,
    JobIdDto, UserOverridesDto, UserOverridesView,
};
use wintomac_core::model::GameId;

#[tauri::command]
#[specta::specta]
pub async fn games_list(
    state: State<'_, AppState>,
    query: GameQuery,
) -> Result<GamePage, IpcError> {
    Ok(state.core.games_list(query).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn game_get(state: State<'_, AppState>, id: GameId) -> Result<GameDetail, IpcError> {
    Ok(state.core.game_get(id).await?)
}

/// Adds a Windows program the user picked (`pick_path("executable")`).
#[tauri::command]
#[specta::specta]
pub async fn game_add_local(
    state: State<'_, AppState>,
    request: AddLocalGame,
) -> Result<GameSummary, IpcError> {
    Ok(state.core.game_add_local(request).await?)
}

/// Runs a Windows installer the user picked (`pick_path("installer")`).
#[tauri::command]
#[specta::specta]
pub async fn game_run_installer(
    state: State<'_, AppState>,
    path: String,
) -> Result<JobIdDto, IpcError> {
    state.quit.refuse_new_work()?;
    // `--title`/`--interactive` are the CLI's (M4 contracts E7): the app takes the defaults.
    Ok(state
        .core
        .game_run_installer(path, wintomac_core::api::InstallerOptions::default())
        .await?)
}

/// "Why?": the effective configuration, layer by layer.
#[tauri::command]
#[specta::specta]
pub async fn game_explain(
    state: State<'_, AppState>,
    id: GameId,
) -> Result<EffectiveConfigView, IpcError> {
    Ok(state.core.game_explain(id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn game_overrides_set(
    state: State<'_, AppState>,
    id: GameId,
    overrides: UserOverridesDto,
) -> Result<EffectiveConfigView, IpcError> {
    Ok(state.core.game_overrides_set(id, overrides).await?)
}

/// The stored user layer (every field `null` when nothing is stored), to send back whole to
/// `game_overrides_set`.
#[tauri::command]
#[specta::specta]
pub async fn game_overrides_get(
    state: State<'_, AppState>,
    id: GameId,
) -> Result<UserOverridesView, IpcError> {
    Ok(state.core.game_overrides_get(id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn game_reset_learned(state: State<'_, AppState>, id: GameId) -> Result<(), IpcError> {
    Ok(state.core.game_reset_learned(id).await?)
}

/// Speculative warm (hover/selection): the next Play starts fast.
#[tauri::command]
#[specta::specta]
pub async fn game_warm(state: State<'_, AppState>, id: GameId) -> Result<(), IpcError> {
    state.quit.refuse_new_work()?;
    Ok(state.core.game_warm(id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn game_remove(
    state: State<'_, AppState>,
    id: GameId,
    delete_files: bool,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.game_remove(id, delete_files).await?)
}
