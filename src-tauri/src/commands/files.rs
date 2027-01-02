//! Commands for the Files screen.

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, State};
use time::OffsetDateTime;

use super::{AppState, CmdError};
use crate::db::docs::DocNode;
use crate::files::{container, edits, folder, jobs, latex, mermaid, store};
use crate::google::calendar;
use crate::web;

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

#[tauri::command]
pub async fn list_file_edits(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
) -> Result<Option<edits::Pending>, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    edits::pending(&state.pool, folder_id, &path)
        .await
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn accept_file_edits(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    edits::accept(&state.pool, folder_id, &path)
        .await
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn undo_file_edits(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
    all: bool,
) -> Result<bool, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    let root = root(&state, folder_id).await?;
    edits::undo(&state.pool, folder_id, &root, &path, all)
        .await
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn list_file_notes(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
) -> Result<Vec<store::NoteRow>, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    store::notes(&state.pool, folder_id, &path)
        .await
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn add_file_note(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
    page: Option<i64>,
    quote: String,
    comment: String,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    // The path is only kept if it names a file in the folder.
    let root = root(&state, folder_id).await?;
    folder::resolve(&root, &path).map_err(CmdError::Files)?;
    let now = calendar::format_instant(OffsetDateTime::now_utc());
    store::add_note(&state.pool, folder_id, &path, page, &quote, &comment, &now)
        .await
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn set_file_note_done(
    state: State<'_, AppState>,
    id: i64,
    done: bool,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    store::set_note_done(&state.pool, id, done)
        .await
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn delete_file_note(state: State<'_, AppState>, id: i64) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    store::delete_note(&state.pool, id)
        .await
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn build_latex(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
    replace: bool,
) -> Result<latex::Outcome, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    let root = root(&state, folder_id).await?;
    latex::build(&state.pool, folder_id, &root, &path, replace)
        .await
        .map_err(CmdError::Files)
}

/// A picture's bytes, shown as an image and never as a page.
#[tauri::command]
pub async fn read_file_image(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
) -> Result<tauri::ipc::Response, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    let root = root(&state, folder_id).await?;
    blocking(move || folder::read_bytes(&root, &path))
        .await
        .map(tauri::ipc::Response::new)
}

/// A Word file or deck as a PDF, made in the container.
#[tauri::command]
pub async fn preview_file(
    state: State<'_, AppState>,
    folder_id: i64,
    path: String,
) -> Result<tauri::ipc::Response, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    let root = root(&state, folder_id).await?;
    jobs::preview(&root, &path)
        .await
        .map(tauri::ipc::Response::new)
        .map_err(CmdError::Files)
}

#[tauri::command]
pub async fn tools_status(state: State<'_, AppState>) -> Result<container::ToolsStatus, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    tauri::async_runtime::spawn_blocking(container::status)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn build_tools_image(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    let packages = container::packages(&state.pool)
        .await
        .map_err(CmdError::Files)?;
    tauri::async_runtime::spawn_blocking(move || container::build_image(&packages))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(CmdError::Files)
}

/// The window's drawing of a Mermaid diagram it was asked for.
#[tauri::command]
pub async fn mermaid_rendered(
    state: State<'_, AppState>,
    id: u64,
    svg: Option<String>,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    mermaid::answer(id, svg);
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebTools {
    pub on: bool,
    /// The search container: `missing`, `stopped` or `running`.
    pub search: &'static str,
}

async fn web_tools(state: &AppState) -> Result<WebTools, CmdError> {
    let search = tauri::async_runtime::spawn_blocking(web::search::status)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(WebTools {
        on: web::is_on(&state.pool).await,
        search,
    })
}

#[tauri::command]
pub async fn get_web_tools(state: State<'_, AppState>) -> Result<WebTools, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    web_tools(&state).await
}

/// Turning web tools on starts the search container; off removes it.
#[tauri::command]
pub async fn set_web_tools(
    app: AppHandle,
    state: State<'_, AppState>,
    on: bool,
) -> Result<WebTools, CmdError> {
    state.require(crate::modules::ModuleId::Files)?;
    use tauri::Manager;
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|_| CmdError::Internal)?
        .join("searxng");
    web::set_on(&state.pool, on)
        .await
        .map_err(CmdError::Files)?;
    let started = tauri::async_runtime::spawn_blocking(move || {
        if on {
            web::search::start(&dir)
        } else {
            web::search::stop();
            Ok(())
        }
    })
    .await
    .map_err(|_| CmdError::Internal)?;
    // Reading a page works without Docker, so the setting stays on either way.
    started.map_err(CmdError::Files)?;
    web_tools(&state).await
}
