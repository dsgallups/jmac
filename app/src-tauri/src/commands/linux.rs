//! Mac-native and Linux-only titles (ARCHITECTURE §13): the hand-off to the Mac app that plays
//! them.

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::{HandOffView, IpcError};
use wintomac_core::model::GameId;

/// "Play in Steam" / "Open in steamac": hands the title to that Mac app, or opens the handler's
/// download page when it is missing.
#[tauri::command]
#[specta::specta]
pub async fn game_open_external(
    state: State<'_, AppState>,
    id: GameId,
) -> Result<HandOffView, IpcError> {
    Ok(state.core.game_open_external(id).await?)
}
