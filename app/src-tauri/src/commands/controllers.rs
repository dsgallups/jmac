//! Controllers (ARCHITECTURE §11.4, §16.2 `/controllers`).

use crate::sink::ChannelSink;
use crate::state::AppState;
use std::sync::Arc;
use tauri::State;
use tauri::ipc::Channel;
use wintomac_core::api::{InputEvent, IpcError, Pad, SessionIdDto};

#[tauri::command]
#[specta::specta]
pub async fn controllers_list(state: State<'_, AppState>) -> Result<Vec<Pad>, IpcError> {
    Ok(state.core.controllers_list().await?)
}

/// Starts the input test (a scratch prefix running `inputtest.exe`); inputs stream over
/// `on_event`, and `session_stop` ends it.
#[tauri::command]
#[specta::specta]
pub async fn controllers_test(
    state: State<'_, AppState>,
    on_event: Channel<InputEvent>,
) -> Result<SessionIdDto, IpcError> {
    Ok(state
        .core
        .controllers_test(Arc::new(ChannelSink::new(on_event)))
        .await?)
}

/// Sets a pad's raw HID knob (`null`: Wine's choice); returns the new list.
#[tauri::command]
#[specta::specta]
pub async fn controllers_set_raw_hid(
    state: State<'_, AppState>,
    pad: String,
    raw_hid: Option<bool>,
) -> Result<Vec<Pad>, IpcError> {
    Ok(state.core.controllers_set_raw_hid(pad, raw_hid).await?)
}
