//! Commands for the optional on-device report model: status, a consented
//! download (progress as `local-model:progress` events, cancellable, resumable)
//! and removal. Nothing is fetched until the user starts the download.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::reports::{clear_llm_config_logic, get_llm_config_logic};
use super::{AppState, CmdError};
use crate::generators::presets;
use crate::local_llm::download::{self, DownloadError};
use crate::local_llm::{self, LocalLlm};

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelStatus {
    pub model: &'static str,
    pub present: bool,
    pub downloading: bool,
    /// Bytes to download in total (shown before the user consents).
    pub total_bytes: u64,
    /// Bytes already on disk from an interrupted download.
    pub partial_bytes: u64,
}

fn status(local: &LocalLlm) -> LocalModelStatus {
    LocalModelStatus {
        model: local_llm::MODEL_ID,
        present: local.model_present(),
        downloading: local.downloading.load(Ordering::SeqCst),
        total_bytes: local_llm::total_bytes(),
        partial_bytes: local.partial_bytes(),
    }
}

/// `local-model:progress` payload. `state` is `downloading`, `done`,
/// `canceled` or `failed` (then `error` says why, in plain words).
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ProgressEvent {
    state: &'static str,
    done: u64,
    total: u64,
    error: Option<&'static str>,
}

fn failure_text(e: DownloadError) -> &'static str {
    match e {
        DownloadError::Network => "The download was interrupted. Retry to resume it.",
        DownloadError::BadChecksum => {
            "The downloaded file didn't match its checksum and was discarded."
        }
        DownloadError::Io => "Couldn't write the model to disk.",
        DownloadError::Canceled => "Canceled.",
    }
}

#[tauri::command]
pub async fn get_local_model_status(
    state: State<'_, AppState>,
    local: State<'_, Arc<LocalLlm>>,
) -> Result<LocalModelStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    Ok(status(&local))
}

/// Start downloading the model in the background (the webview asks first and
/// shows the size). Returns at once; progress arrives as events.
#[tauri::command]
pub async fn download_local_model(
    app: AppHandle,
    state: State<'_, AppState>,
    local: State<'_, Arc<LocalLlm>>,
) -> Result<LocalModelStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    if local.downloading.swap(true, Ordering::SeqCst) {
        return Err(CmdError::InvalidInput);
    }
    local.cancel_download.store(false, Ordering::SeqCst);
    let http = match download::client() {
        Ok(c) => c,
        Err(_) => {
            local.downloading.store(false, Ordering::SeqCst);
            return Err(CmdError::Internal);
        }
    };
    let task_app = app.clone();
    tauri::async_runtime::spawn(async move {
        let local = task_app.state::<Arc<LocalLlm>>();
        let total = local_llm::total_bytes();
        let emit = |state, done, error| {
            let _ = task_app.emit(
                "local-model:progress",
                ProgressEvent {
                    state,
                    done,
                    total,
                    error,
                },
            );
        };
        emit("downloading", local.partial_bytes(), None);
        let mut last = Instant::now();
        let result = download::download_files(
            &http,
            local.dir(),
            &local_llm::FILES,
            &local.cancel_download,
            |done, _| {
                if last.elapsed() >= Duration::from_millis(200) {
                    last = Instant::now();
                    emit("downloading", done, None);
                }
            },
        )
        .await;
        local.downloading.store(false, Ordering::SeqCst);
        match result {
            Ok(()) => emit("done", total, None),
            Err(DownloadError::Canceled) => emit("canceled", local.partial_bytes(), None),
            Err(e) => emit("failed", local.partial_bytes(), Some(failure_text(e))),
        }
    });
    Ok(status(&local))
}

/// Stop a running download. The partial file is kept so a retry resumes.
#[tauri::command]
pub async fn cancel_local_model_download(
    state: State<'_, AppState>,
    local: State<'_, Arc<LocalLlm>>,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    local.cancel_download.store(true, Ordering::SeqCst);
    Ok(())
}

/// Delete the model and any partial download, and stop using it for reports.
#[tauri::command]
pub async fn remove_local_model(
    state: State<'_, AppState>,
    local: State<'_, Arc<LocalLlm>>,
) -> Result<LocalModelStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    if local.downloading.load(Ordering::SeqCst) {
        return Err(CmdError::InvalidInput);
    }
    let l = local.inner().clone();
    tokio::task::spawn_blocking(move || l.remove_files())
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::Internal)?;
    let cfg = get_llm_config_logic(state.secret_store.clone(), &state.pool).await?;
    if cfg.is_some_and(|c| c.provider == presets::LOCAL) {
        clear_llm_config_logic(state.secret_store.clone(), &state.pool).await?;
    }
    Ok(status(&local))
}
