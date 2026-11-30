//! Steam commands (ARCHITECTURE §12, §16.2 `/steam`). Sign-in is a QR scan in the Steam mobile
//! app; there is no password field anywhere (CLAUDE.md hard rule 1).

use crate::state::AppState;
use tauri::State;
use wintomac_core::api::{
    InstallOptions, IpcError, JobIdDto, LibraryFolderView, QrChallengeDto, SteamStatus,
};

#[tauri::command]
#[specta::specta]
pub async fn steam_signin_begin(state: State<'_, AppState>) -> Result<QrChallengeDto, IpcError> {
    Ok(state.core.steam_signin_begin().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn steam_signin_cancel(state: State<'_, AppState>) -> Result<(), IpcError> {
    Ok(state.core.steam_signin_cancel().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn steam_signout(
    state: State<'_, AppState>,
    delete_client_prefix: bool,
) -> Result<(), IpcError> {
    Ok(state.core.steam_signout(delete_client_prefix).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn steam_status(state: State<'_, AppState>) -> Result<SteamStatus, IpcError> {
    Ok(state.core.steam_status().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn steam_library_refresh(state: State<'_, AppState>) -> Result<JobIdDto, IpcError> {
    Ok(state.core.steam_library_refresh().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn steam_install(
    state: State<'_, AppState>,
    appid: u32,
    options: InstallOptions,
) -> Result<JobIdDto, IpcError> {
    state.quit.refuse_new_work()?;
    Ok(state.core.steam_install(appid, options).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn steam_uninstall(
    state: State<'_, AppState>,
    appid: u32,
    delete_files: bool,
) -> Result<JobIdDto, IpcError> {
    Ok(state.core.steam_uninstall(appid, delete_files).await?)
}

/// Removes only the extra copy of `appid` in the library folder `folder` (decision 28: the game
/// page's "Delete that copy…", after the user confirmed).
#[tauri::command]
#[specta::specta]
pub async fn steam_uninstall_copy(
    state: State<'_, AppState>,
    appid: u32,
    folder: String,
    delete_files: bool,
) -> Result<JobIdDto, IpcError> {
    Ok(state
        .core
        .steam_uninstall_copy(appid, folder, delete_files)
        .await?)
}

#[tauri::command]
#[specta::specta]
pub async fn steam_verify(state: State<'_, AppState>, appid: u32) -> Result<JobIdDto, IpcError> {
    state.quit.refuse_new_work()?;
    Ok(state.core.steam_verify(appid).await?)
}

/// Adopts an existing Steam library folder the user picked (`pick_path("folder")`).
#[tauri::command]
#[specta::specta]
pub async fn steam_adopt(state: State<'_, AppState>, path: String) -> Result<JobIdDto, IpcError> {
    Ok(state.core.steam_adopt(path).await?)
}

/// "Show Steam window": brings the Windows Steam client's window forward.
#[tauri::command]
#[specta::specta]
pub async fn steam_client_show(state: State<'_, AppState>) -> Result<(), IpcError> {
    state.quit.refuse_new_work()?;
    Ok(state.core.steam_client_show().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn steam_client_stop(state: State<'_, AppState>) -> Result<(), IpcError> {
    Ok(state.core.steam_client_stop().await?)
}

/// Repair (or, with `rebuild`, rebuild) the Windows Steam client prefix.
#[tauri::command]
#[specta::specta]
pub async fn steam_client_repair(
    state: State<'_, AppState>,
    rebuild: bool,
) -> Result<JobIdDto, IpcError> {
    state.quit.refuse_new_work()?;
    Ok(state.core.steam_client_repair(rebuild).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn library_folders_list(
    state: State<'_, AppState>,
) -> Result<Vec<LibraryFolderView>, IpcError> {
    Ok(state.core.library_folders_list().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn library_folder_add(
    state: State<'_, AppState>,
    path: String,
) -> Result<LibraryFolderView, IpcError> {
    Ok(state.core.library_folder_add(path).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn library_folder_remove(state: State<'_, AppState>, id: String) -> Result<(), IpcError> {
    Ok(state.core.library_folder_remove(id).await?)
}
