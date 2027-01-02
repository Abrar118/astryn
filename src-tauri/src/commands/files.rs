//! Commands for the Files screen.

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, State};
use time::OffsetDateTime;

use super::{AppState, CmdError};
use crate::db::docs::DocNode;
use crate::files::{folder, store};
use crate::google::calendar;
use crate::modules::ModuleId;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileListing {
    pub nodes: Vec<DocNode>,
    pub truncated: bool,
}

/// The checked folder path for `folder_id`.
async fn root(state: &AppState, folder_id: i64) -> Result<PathBuf, CmdError> {
    let row = store::folder(&state.pool, folder_id)
        .await
        .map_err(CmdError::Files)?;
    folder::check_root(&PathBuf::from(row.path)).map_err(CmdError::Files)
}

/// Runs blocking file work off the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, CmdError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn list_file_folders(
    state: State<'_, AppState>,
) -> Result<Vec<store::FolderRow>, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    store::folders(&state.pool).await.map_err(CmdError::Files)
}

#[tauri::command]
pub async fn add_file_folder(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<store::FolderRow>, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    use tauri_plugin_dialog::DialogExt;
    // blocking_pick_folder() must not run on the main thread.
    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
            .await
            .map_err(|_| CmdError::Internal)?;
    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map_err(|_| CmdError::Files(folder::BAD_FOLDER_MSG.to_string()))?;
    let path = folder::check_root(&path).map_err(CmdError::Files)?;
    let text = path
        .to_str()
        .ok_or_else(|| CmdError::Files(folder::BAD_FOLDER_MSG.to_string()))?;
    let now = calendar::format_instant(OffsetDateTime::now_utc());
    store::add_folder(&state.pool, text, &now)
        .await
        .map(Some)
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn remove_file_folder(state: State<'_, AppState>, id: i64) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    store::remove_folder(&state.pool, id)
        .await
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn list_files(
    state: State<'_, AppState>,
    folder_id: i64,
) -> Result<FileListing, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    let root = root(&state, folder_id).await?;
    blocking(move || folder::list(&root))
        .await
        .map(|(nodes, truncated)| FileListing { nodes, truncated })
}

#[tauri::command]
pub async fn read_file_text(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
) -> Result<folder::TextFile, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    let root = root(&state, folder_id).await?;
    blocking(move || folder::read_text(&root, &path)).await
}

#[tauri::command]
pub async fn read_file_pdf(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
) -> Result<tauri::ipc::Response, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    let root = root(&state, folder_id).await?;
    blocking(move || folder::read_pdf(&root, &path))
        .await
        .map(tauri::ipc::Response::new)
}

#[tauri::command]
pub async fn file_fingerprint(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
) -> Result<String, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    let root = root(&state, folder_id).await?;
    blocking(move || folder::current_fingerprint(&root, &path)).await
}

#[tauri::command]
pub async fn save_file_text(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
    content: String,
    fingerprint: String,
) -> Result<String, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    let root = root(&state, folder_id).await?;
    blocking(move || folder::save_text(&root, &path, &content, &fingerprint)).await
}
