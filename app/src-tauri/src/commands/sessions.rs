//! Play, stop and the session log (ARCHITECTURE §7, §11, §16.2 `/game/[id]`).

use crate::sink::ChannelSink;
use crate::state::AppState;
use std::sync::Arc;
use tauri::State;
use tauri::ipc::Channel;
use wintomac_core::api::{FrameSeries, IpcError, PlayOptions, SessionIdDto, StopModeDto};
use wintomac_core::model::{GameId, LogLine, SessionId};

#[tauri::command]
#[specta::specta]
pub async fn game_play(
    state: State<'_, AppState>,
    id: GameId,
    options: PlayOptions,
) -> Result<SessionIdDto, IpcError> {
    state.quit.refuse_new_work()?;
    let started = state.core.game_play(id.clone(), options).await?;
    // A crash notification names the game (`notify`): its title, from the library.
    if let Ok(d) = state.core.game_get(id).await {
        state
            .notifier
            .title(started.session.clone(), d.summary.title);
    }
    Ok(started)
}

#[tauri::command]
#[specta::specta]
pub async fn session_stop(
    state: State<'_, AppState>,
    id: SessionId,
    mode: StopModeDto,
) -> Result<(), IpcError> {
    Ok(state.core.session_stop(id, mode).await?)
}

/// Streams the session's log (a 2,000-line ring) over `on_line` until the session ends.
#[tauri::command]
#[specta::specta]
pub async fn session_log_tail(
    state: State<'_, AppState>,
    id: SessionId,
    on_line: Channel<LogLine>,
) -> Result<(), IpcError> {
    Ok(state
        .core
        .session_log_tail(id, Arc::new(ChannelSink::new(on_line)))
        .await?)
}

/// The session's frame times for the chart, at most `max_points` points.
#[tauri::command]
#[specta::specta]
pub async fn session_frames(
    state: State<'_, AppState>,
    session: SessionId,
    max_points: u32,
) -> Result<FrameSeries, IpcError> {
    Ok(state.core.session_frames(session, max_points).await?)
}
