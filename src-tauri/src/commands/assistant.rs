//! Tauri commands for the local assistant: status, settings, brief, triage,
//! attention labels, chat, memories, reminders, and approvals.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use time::OffsetDateTime;

use super::doc_search::sync_docs_gpu_engine;
use super::reports::get_llm_config_logic;
use super::{AppState, CmdError};
use crate::assistant::router::{ChatEvent, ModelState, RouterError};
use crate::assistant::triage::RankedItem;
use crate::assistant::{
    approvals, channels, chat, engine, items, knowledge, projects, remote_model, schedule, server,
    sessions, store, tools, trace, triage,
};
use crate::db;
use crate::doc_search::engine::Engine;
use crate::google::calendar;

pub(crate) const MAX_HISTORY_LIST: i64 = 100;
pub(crate) const MAX_DONE_REMINDERS: i64 = 20;
const MAX_APPROVAL_LIST: i64 = 100;

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AssistantStatus {
    pub enabled: bool,
    pub configured: bool,
    pub router: &'static str,
    pub our_model: Option<String>,
    pub our_model_loaded: bool,
    pub other_model: Option<String>,
    /// True when the desktop's model answers for this computer.
    pub remote: bool,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalView {
    #[serde(flatten)]
    pub row: store::ApprovalRow,
    pub digest: String,
}

async fn set_assistant_settings_logic(
    state: &AppState,
    settings: engine::Settings,
) -> Result<engine::Settings, CmdError> {
    let before = engine::load_settings(&state.pool)
        .await
        .map_err(CmdError::Assistant)?;
    // A time that already passed today must not load the model right away.
    if settings.enabled && (!before.enabled || before.brief_times != settings.brief_times) {
        schedule::skip_past_briefs(&state.pool, OffsetDateTime::now_utc())
            .await
            .map_err(|_| CmdError::Internal)?;
    }
    engine::save_settings(&state.pool, &settings)
        .await
        .map_err(CmdError::Assistant)?;
    if before.enabled && !settings.enabled {
        engine::shut_down(state).await;
    }
    engine::load_settings(&state.pool)
        .await
        .map_err(CmdError::Assistant)
}

pub(crate) async fn label_attention_logic(
    state: &AppState,
    item_key: &str,
    urgent: bool,
    now: OffsetDateTime,
) -> Result<(), CmdError> {
    let current = items::collect(state, now)
        .await
        .map_err(|_| CmdError::Internal)?;
    let item = current
        .iter()
        .find(|i| i.key == item_key)
        .ok_or(CmdError::InvalidInput)?;
    let now_str = calendar::format_instant(now);
    store::save_label(&state.pool, &item.key, &item.version, urgent, &now_str)
        .await
        .map_err(|_| CmdError::Internal)
}

/// The status when the desktop's model answers for this computer.
async fn desktop_status(state: &AppState, enabled: bool) -> Result<AssistantStatus, CmdError> {
    let mut status = AssistantStatus {
        enabled,
        configured: true,
        router: "off",
        our_model: None,
        our_model_loaded: false,
        other_model: None,
        remote: true,
    };
    let desktop = match remote_model::chosen(state).await {
        Ok(Some(desktop)) => desktop,
        _ => {
            status.router = "pairAgain";
            return Ok(status);
        }
    };
    if !enabled {
        return Ok(status);
    }
    match desktop.info().await {
        Ok(view) => {
            status.router = if !view.on {
                "desktopOff"
            } else if view.busy {
                "desktopBusy"
            } else {
                "ready"
            };
            status.our_model = view.model;
            status.our_model_loaded = view.loaded;
        }
        Err(RouterError::PairAgain) => status.router = "pairAgain",
        Err(_) => status.router = "desktopOffline",
    }
    Ok(status)
}

/// Which computer runs the model, for Settings.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelSettings {
    pub on: bool,
    pub host: Option<String>,
    pub paired: bool,
}

async fn remote_model_settings(state: &AppState) -> Result<RemoteModelSettings, CmdError> {
    let on = remote_model::is_on(&state.pool)
        .await
        .map_err(CmdError::Assistant)?;
    let host = remote_model::load_host(&state.pool)
        .await
        .map_err(CmdError::Assistant)?;
    let paired = host.is_some()
        && remote_model::load_token(state)
            .await
            .map_err(CmdError::Assistant)?
            .is_some();
    Ok(RemoteModelSettings { on, host, paired })
}

#[tauri::command]
pub async fn get_remote_model(state: State<'_, AppState>) -> Result<RemoteModelSettings, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    remote_model_settings(&state).await
}

#[tauri::command]
pub async fn set_remote_model_on(
    state: State<'_, AppState>,
    on: bool,
) -> Result<RemoteModelSettings, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    remote_model::set_on(&state.pool, on)
        .await
        .map_err(CmdError::Assistant)?;
    remote_model_settings(&state).await
}

#[tauri::command]
pub async fn pair_remote_model(
    state: State<'_, AppState>,
    host: String,
    code: String,
) -> Result<RemoteModelSettings, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let host = remote_model::clean_host(&host);
    let name = if cfg!(target_os = "macos") {
        "Astryn on a Mac"
    } else if cfg!(target_os = "linux") {
        "Astryn on Linux"
    } else {
        "Astryn on Windows"
    };
    let token = remote_model::pair(&host, &code, name)
        .await
        .map_err(CmdError::Assistant)?;
    remote_model::save_pairing(&state, &host, token)
        .await
        .map_err(CmdError::Assistant)?;
    remote_model_settings(&state).await
}

#[tauri::command]
pub async fn forget_remote_model(
    state: State<'_, AppState>,
) -> Result<RemoteModelSettings, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    remote_model::forget(&state)
        .await
        .map_err(CmdError::Assistant)?;
    remote_model_settings(&state).await
}

pub(crate) async fn assistant_status_logic(state: &AppState) -> Result<AssistantStatus, CmdError> {
    let settings = engine::load_settings(&state.pool)
        .await
        .map_err(CmdError::Assistant)?;
    if remote_model::is_on(&state.pool)
        .await
        .map_err(CmdError::Assistant)?
    {
        return desktop_status(state, settings.enabled).await;
    }
    let cfg = get_llm_config_logic(state.secret_store.clone(), &state.pool).await?;
    let is_llamacpp = cfg.as_ref().is_some_and(|c| !c.model.trim().is_empty());
    let our_model = if is_llamacpp {
        cfg.as_ref().map(|c| c.model.clone())
    } else {
        None
    };
    if !settings.enabled || !is_llamacpp {
        return Ok(AssistantStatus {
            enabled: settings.enabled,
            configured: is_llamacpp,
            router: "off",
            our_model,
            our_model_loaded: false,
            other_model: None,
            remote: false,
        });
    }
    let Ok((router, model)) = engine::connect(state).await else {
        return Ok(AssistantStatus {
            enabled: true,
            configured: true,
            router: "error",
            our_model,
            our_model_loaded: false,
            other_model: None,
            remote: false,
        });
    };
    match router.models().await {
        Ok(list) => {
            let our_model_loaded = list.iter().any(|m| {
                m.id == model && matches!(m.state, ModelState::Loaded | ModelState::Sleeping)
            });
            let other_model = list
                .iter()
                .find(|m| {
                    m.id != model
                        && matches!(
                            m.state,
                            ModelState::Loading | ModelState::Loaded | ModelState::Sleeping
                        )
                })
                .map(|m| m.id.clone());
            Ok(AssistantStatus {
                enabled: true,
                configured: true,
                router: "ready",
                our_model: Some(model),
                our_model_loaded,
                other_model,
                remote: false,
            })
        }
        Err(RouterError::Down) => Ok(AssistantStatus {
            enabled: true,
            configured: true,
            router: "down",
            our_model: Some(model),
            our_model_loaded: false,
            other_model: None,
            remote: false,
        }),
        Err(RouterError::Unauthorized) => Ok(AssistantStatus {
            enabled: true,
            configured: true,
            router: "unauthorized",
            our_model: Some(model),
            our_model_loaded: false,
            other_model: None,
            remote: false,
        }),
        Err(_) => Ok(AssistantStatus {
            enabled: true,
            configured: true,
            router: "error",
            our_model: Some(model),
            our_model_loaded: false,
            other_model: None,
            remote: false,
        }),
    }
}

pub(crate) fn cancel_chat_logic(state: &AppState) {
    state
        .assistant
        .chat_generation
        .fetch_add(1, Ordering::SeqCst);
}

pub(crate) async fn assistant_history_logic(
    state: &AppState,
    channel_id: i64,
) -> Result<Vec<store::MessageRow>, CmdError> {
    channels::get(&state.pool, channel_id)
        .await
        .map_err(|_| CmdError::Internal)?
        .ok_or_else(|| CmdError::Assistant(channels::NOT_FOUND_MSG.to_string()))?;
    store::list_messages(&state.pool, channel_id, MAX_HISTORY_LIST)
        .await
        .map_err(|_| CmdError::Internal)
}

pub(crate) async fn complete_assistant_reminder_logic(
    state: &AppState,
    id: i64,
) -> Result<bool, CmdError> {
    let now_str = calendar::format_instant(OffsetDateTime::now_utc());
    store::complete_reminder(&state.pool, id, &now_str)
        .await
        .map_err(|_| CmdError::Internal)
}

pub(crate) async fn list_assistant_approvals_logic(
    state: &AppState,
) -> Result<Vec<ApprovalView>, CmdError> {
    let rows = store::list_approvals(&state.pool, MAX_APPROVAL_LIST)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let digest = approvals::digest(&row.kind, &row.payload);
            ApprovalView { row, digest }
        })
        .collect())
}

#[tauri::command]
pub async fn assistant_status(state: State<'_, AppState>) -> Result<AssistantStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    assistant_status_logic(&state).await
}

#[tauri::command]
pub async fn get_assistant_settings(
    state: State<'_, AppState>,
) -> Result<engine::Settings, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    engine::load_settings(&state.pool)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn set_assistant_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: engine::Settings,
) -> Result<engine::Settings, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let updated = set_assistant_settings_logic(&state, settings).await?;
    state.phone.apply(&app).await;
    Ok(updated)
}

#[tauri::command]
pub async fn run_assistant_brief(
    app: AppHandle,
    state: State<'_, AppState>,
    replace: bool,
) -> Result<store::BriefRow, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    schedule::run_brief(&app, replace)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn get_assistant_brief(
    state: State<'_, AppState>,
) -> Result<Option<store::BriefRow>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    store::latest_brief(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn list_attention(state: State<'_, AppState>) -> Result<Vec<RankedItem>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    triage::current_ranked(&state, OffsetDateTime::now_utc())
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn triage_now(state: State<'_, AppState>, replace: bool) -> Result<usize, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let now = OffsetDateTime::now_utc();
    let now_str = calendar::format_instant(now);
    let state_ref: &AppState = &state;
    let generation = state_ref.assistant.generation.load(Ordering::SeqCst);
    let keep_going = || state_ref.assistant.generation.load(Ordering::SeqCst) == generation;
    let current = items::collect(&state, now)
        .await
        .map_err(CmdError::Assistant)?;
    let current_ref = &current;
    let now_str_ref = &now_str;
    let keep_ref: &(dyn Fn() -> bool + Send + Sync) = &keep_going;
    let sorting = engine::with_model(state_ref, replace, keep_ref, |router, model| async move {
        triage::run(
            &router,
            &model,
            &state_ref.pool,
            current_ref,
            now_str_ref,
            keep_ref,
        )
        .await
        .map_err(|e| e.to_string())
    });
    let task = "Sort mail and messages by priority.".to_string();
    trace::run("mail-triage", None, task, sorting, |saved| {
        format!("Sorted {saved} items.")
    })
    .await
    .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn get_langfuse_settings(state: State<'_, AppState>) -> Result<trace::Status, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    trace::status(&state.pool, &state.secret_store)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn set_langfuse_settings(
    state: State<'_, AppState>,
    enabled: bool,
    host: String,
    public_key: String,
    secret_key: String,
) -> Result<trace::Status, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    trace::save(
        &state.pool,
        &state.secret_store,
        enabled,
        &host,
        &public_key,
        &secret_key,
    )
    .await
    .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn send_langfuse_test_trace(state: State<'_, AppState>) -> Result<String, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    trace::send_test(&state.pool, &state.secret_store)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn remove_langfuse_keys(state: State<'_, AppState>) -> Result<trace::Status, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    trace::remove_keys(&state.pool, &state.secret_store)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn label_attention(
    state: State<'_, AppState>,
    item_key: String,
    urgent: bool,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    label_attention_logic(&state, &item_key, urgent, OffsetDateTime::now_utc()).await
}

#[tauri::command]
pub async fn get_label_stats(state: State<'_, AppState>) -> Result<store::LabelStats, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    store::label_stats(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn assistant_send(
    app: AppHandle,
    state: State<'_, AppState>,
    channel_id: i64,
    text: String,
    replace: bool,
    file: Option<crate::files::chat::FilePart>,
    on_event: Channel<ChatEvent>,
) -> Result<store::MessageRow, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    chat::send(&app, channel_id, text, replace, file, &mut |event| {
        let _ = on_event.send(event);
    })
    .await
    .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn assistant_cancel(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    cancel_chat_logic(&state);
    Ok(())
}

#[tauri::command]
pub async fn assistant_history(
    state: State<'_, AppState>,
    channel_id: i64,
) -> Result<Vec<store::MessageRow>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    assistant_history_logic(&state, channel_id).await
}

#[tauri::command]
pub async fn assistant_clear_history(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    store::clear_messages(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn list_assistant_channels(
    state: State<'_, AppState>,
) -> Result<Vec<channels::ChannelView>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    channels::list(&state.pool)
        .await
        .map_err(|_| CmdError::Assistant("Internal error.".to_string()))
}

#[tauri::command]
pub async fn create_assistant_channel(
    state: State<'_, AppState>,
    name: String,
    purpose: String,
) -> Result<channels::ChannelView, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let now = calendar::format_instant(OffsetDateTime::now_utc());
    channels::create(&state.pool, &name, &purpose, &now)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn update_assistant_channel(
    state: State<'_, AppState>,
    id: i64,
    name: String,
    purpose: String,
) -> Result<channels::ChannelView, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    channels::update(&state.pool, id, &name, &purpose)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn delete_assistant_channel(state: State<'_, AppState>, id: i64) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    channels::delete(&state.pool, id)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn mark_assistant_channel_read(
    state: State<'_, AppState>,
    id: i64,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    channels::mark_read(&state.pool, id)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn list_assistant_memories(
    state: State<'_, AppState>,
) -> Result<Vec<store::MemoryRow>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    store::list_memories(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn get_knowledge_status(
    state: State<'_, AppState>,
) -> Result<knowledge::KnowledgeStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    knowledge::status(&state.pool)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn choose_knowledge_folder(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<knowledge::KnowledgeStatus>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    use tauri_plugin_dialog::DialogExt;
    let handle = app.clone();
    // blocking_pick_folder() must not run on the main thread.
    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
            .await
            .map_err(|_| CmdError::Internal)?;
    let Some(picked) = picked else {
        return Ok(None);
    };
    let folder = picked
        .into_path()
        .map_err(|_| CmdError::Assistant("That folder can't be read.".to_string()))?;
    let now = calendar::format_instant(OffsetDateTime::now_utc());
    knowledge::set_data_dir(&state.pool, folder, &now)
        .await
        .map_err(CmdError::Assistant)?;
    knowledge::refresh_index(&state.pool, &now)
        .await
        .map_err(CmdError::Assistant)?;
    crate::commands::doc_search::spawn_embedding(&handle);
    knowledge::status(&state.pool)
        .await
        .map(Some)
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn clear_knowledge_folder(
    state: State<'_, AppState>,
) -> Result<knowledge::KnowledgeStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    knowledge::clear_data_dir(&state.pool)
        .await
        .map_err(CmdError::Assistant)?;
    knowledge::status(&state.pool)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn delete_assistant_memory(state: State<'_, AppState>, id: i64) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    store::delete_memory(&state.pool, id)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(())
}

#[tauri::command]
pub async fn list_assistant_reminders(
    state: State<'_, AppState>,
) -> Result<Vec<store::ReminderRow>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    store::list_reminders(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)
}

/// Latest completed reminders, for the Done list.
#[tauri::command]
pub async fn list_done_assistant_reminders(
    state: State<'_, AppState>,
) -> Result<Vec<store::ReminderRow>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    store::list_done_reminders(&state.pool, MAX_DONE_REMINDERS)
        .await
        .map_err(|_| CmdError::Internal)
}

/// The owner's own Undo, so it needs no approval card.
#[tauri::command]
pub async fn reopen_assistant_reminder(
    state: State<'_, AppState>,
    id: i64,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let now_str = calendar::format_instant(OffsetDateTime::now_utc());
    store::reopen_reminder(&state.pool, id, &now_str)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(())
}

#[tauri::command]
pub async fn add_assistant_reminder(
    state: State<'_, AppState>,
    text: String,
    due_at: String,
) -> Result<store::ReminderRow, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let now = OffsetDateTime::now_utc();
    let (clean_text, due_utc) =
        tools::check_reminder(&text, &due_at, now).map_err(CmdError::Assistant)?;
    let now_str = calendar::format_instant(now);
    let id = store::add_reminder(&state.pool, &clean_text, &due_utc, &now_str)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(store::ReminderRow {
        id,
        text: clean_text,
        due_at: due_utc,
        notified_at: None,
        done_at: None,
        created_at: now_str,
    })
}

#[tauri::command]
pub async fn complete_assistant_reminder(
    state: State<'_, AppState>,
    id: i64,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    complete_assistant_reminder_logic(&state, id).await?;
    Ok(())
}

#[tauri::command]
pub async fn delete_assistant_reminder(
    state: State<'_, AppState>,
    id: i64,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    store::delete_reminder(&state.pool, id)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(())
}

#[tauri::command]
pub async fn list_assistant_approvals(
    state: State<'_, AppState>,
) -> Result<Vec<ApprovalView>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    list_assistant_approvals_logic(&state).await
}

#[tauri::command]
pub async fn approve_assistant_action(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    digest: String,
) -> Result<store::ApprovalRow, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    approvals::approve(&app, id, &digest)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn reject_assistant_action(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> Result<store::ApprovalRow, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    approvals::reject(&app, id)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn list_assistant_projects(
    state: State<'_, AppState>,
) -> Result<Vec<projects::ProjectRow>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    projects::list(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn add_assistant_project(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<projects::ProjectRow>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    use tauri_plugin_dialog::DialogExt;
    // blocking_pick_folder() must not run on the main thread.
    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
            .await
            .map_err(|_| CmdError::Internal)?;
    let Some(picked) = picked else {
        return Ok(None);
    };
    let folder = picked
        .into_path()
        .map_err(|_| CmdError::Assistant("That folder can't be read.".to_string()))?;
    let chosen = folder
        .to_str()
        .ok_or_else(|| CmdError::Assistant("Project path isn't valid UTF-8.".to_string()))?
        .to_string();
    let now = calendar::format_instant(OffsetDateTime::now_utc());
    projects::add(&state.pool, &chosen, &now)
        .await
        .map(Some)
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn remove_assistant_project(state: State<'_, AppState>, id: i64) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    projects::remove(&state.pool, id)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(())
}

#[tauri::command]
pub async fn list_assistant_sessions(
    state: State<'_, AppState>,
) -> Result<Vec<sessions::SessionView>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    sessions::list_sessions(&state.pool)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn model_server_status(
    state: State<'_, AppState>,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    Ok(state.model_server.status(&state).await)
}

#[tauri::command]
pub async fn start_model_server(
    state: State<'_, AppState>,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let always = || true;
    state
        .model_server
        .start(&state, &always)
        .await
        .map_err(CmdError::Assistant)?;
    Ok(state.model_server.status(&state).await)
}

#[tauri::command]
pub async fn stop_model_server(
    state: State<'_, AppState>,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    state
        .model_server
        .stop(&state)
        .await
        .map_err(CmdError::Assistant)?;
    Ok(state.model_server.status(&state).await)
}

#[tauri::command]
pub async fn choose_llama_server(
    app: AppHandle,
    state: State<'_, AppState>,
    engine: State<'_, Arc<Engine>>,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    use tauri_plugin_dialog::DialogExt;
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let dialog = app.dialog().file();
        #[cfg(windows)]
        let dialog = dialog.add_filter("llama-server", &["exe"]);
        dialog.blocking_pick_file()
    })
    .await
    .map_err(|_| CmdError::Internal)?;
    let Some(picked) = picked else {
        return Ok(state.model_server.status(&state).await);
    };
    let path = picked
        .into_path()
        .map_err(|_| CmdError::Assistant("That file can't be read.".to_string()))?;
    let check_path = path.clone();
    tokio::task::spawn_blocking(move || server::validate_llama_server_path(&check_path))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(CmdError::Assistant)?;
    let text = path
        .to_str()
        .ok_or_else(|| CmdError::Assistant("That file path isn't valid UTF-8.".to_string()))?;
    db::save_setting(&state.pool, server::LLAMA_SERVER_PATH_KEY, text)
        .await
        .map_err(|_| CmdError::Internal)?;
    sync_docs_gpu_engine(&state.pool, &engine).await;
    state.model_server.notify_changed();
    Ok(state.model_server.status(&state).await)
}

#[tauri::command]
pub async fn choose_models_file(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    use tauri_plugin_dialog::DialogExt;
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter("Models list", &["ini"])
            .blocking_pick_file()
    })
    .await
    .map_err(|_| CmdError::Internal)?;
    let Some(picked) = picked else {
        return Ok(state.model_server.status(&state).await);
    };
    let path = picked
        .into_path()
        .map_err(|_| CmdError::Assistant("That file can't be read.".to_string()))?;
    let check_path = path.clone();
    tokio::task::spawn_blocking(move || server::validate_models_file_path(&check_path))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(CmdError::Assistant)?;
    let text = path
        .to_str()
        .ok_or_else(|| CmdError::Assistant("That file path isn't valid UTF-8.".to_string()))?;
    db::save_setting(&state.pool, server::LLAMA_MODELS_KEY, text)
        .await
        .map_err(|_| CmdError::Internal)?;
    state.model_server.notify_changed();
    Ok(state.model_server.status(&state).await)
}

#[tauri::command]
pub async fn choose_models_folder(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    use tauri_plugin_dialog::DialogExt;
    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
            .await
            .map_err(|_| CmdError::Internal)?;
    let Some(picked) = picked else {
        return Ok(state.model_server.status(&state).await);
    };
    let path = picked
        .into_path()
        .map_err(|_| CmdError::Assistant("That folder can't be read.".to_string()))?;
    let check_path = path.clone();
    tokio::task::spawn_blocking(move || server::validate_models_folder_path(&check_path))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(CmdError::Assistant)?;
    let text = path
        .to_str()
        .ok_or_else(|| CmdError::Assistant("That folder path isn't valid UTF-8.".to_string()))?;
    db::save_setting(&state.pool, server::LLAMA_MODELS_KEY, text)
        .await
        .map_err(|_| CmdError::Internal)?;
    state.model_server.notify_changed();
    Ok(state.model_server.status(&state).await)
}

#[tauri::command]
pub async fn clear_llama_server(
    state: State<'_, AppState>,
    engine: State<'_, Arc<Engine>>,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    state
        .model_server
        .stop(&state)
        .await
        .map_err(CmdError::Assistant)?;
    sqlx::query("DELETE FROM settings WHERE key IN (?1, ?2, ?3)")
        .bind(server::LLAMA_SERVER_PATH_KEY)
        .bind(server::LLAMA_MODELS_KEY)
        .bind(server::LLAMA_AUTOSTART_KEY)
        .execute(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    sync_docs_gpu_engine(&state.pool, &engine).await;
    state.model_server.notify_changed();
    Ok(state.model_server.status(&state).await)
}

#[tauri::command]
pub async fn set_model_server_autostart(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    server::save_autostart(&state.pool, enabled)
        .await
        .map_err(CmdError::Assistant)?;
    state.model_server.notify_changed();
    Ok(state.model_server.status(&state).await)
}

#[tauri::command]
pub async fn load_server_model(
    state: State<'_, AppState>,
    model: String,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    state
        .model_server
        .load_model(&state, &model)
        .await
        .map_err(CmdError::Assistant)?;
    Ok(state.model_server.status(&state).await)
}

#[tauri::command]
pub async fn unload_server_model(
    state: State<'_, AppState>,
    model: String,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    state
        .model_server
        .unload_model(&state, &model)
        .await
        .map_err(CmdError::Assistant)?;
    Ok(state.model_server.status(&state).await)
}

#[tauri::command]
pub async fn set_assistant_model(
    state: State<'_, AppState>,
    model: String,
) -> Result<server::ModelServerStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    state
        .model_server
        .set_assistant_model(&state, &model)
        .await
        .map_err(CmdError::Assistant)?;
    Ok(state.model_server.status(&state).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::router::LoadTiming;
    use crate::commands::reports::set_llm_config_logic;
    use crate::commands::test_state;
    use crate::modules::ModuleId;
    use serde_json::{json, Value};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    async fn read_request(sock: &mut TcpStream) -> Option<(String, String)> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let n = sock.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let line = head.lines().next()?.trim_end_matches('\r').to_string();
        let content_len = head
            .lines()
            .skip(1)
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("content-length") {
                    v.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_len {
            let n = sock.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let body =
            String::from_utf8_lossy(&buf[header_end..(header_end + content_len).min(buf.len())])
                .into_owned();
        Some((line, body))
    }

    async fn serve(
        responses: Vec<(&'static str, Value)>,
    ) -> (String, Arc<Mutex<Vec<(String, String)>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let rec = recorded.clone();
        let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let Some((line, body)) = read_request(&mut sock).await else {
                    continue;
                };
                rec.lock().unwrap().push((line, body));
                let (status, payload) = queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(("500 Internal Server Error", json!({})));
                let bytes = payload.to_string();
                let resp = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{bytes}",
                    bytes.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        (format!("http://{addr}"), recorded)
    }

    fn fast_timing() -> LoadTiming {
        LoadTiming {
            poll: Duration::from_millis(5),
            limit: Duration::from_millis(500),
        }
    }

    fn always() -> bool {
        true
    }

    #[tokio::test]
    async fn label_attention_refuses_unknown_key() {
        let (_d, state) = test_state(&[ModuleId::Llm]).await;
        let now = calendar::parse_instant("2026-12-30T10:00:00Z").unwrap();
        let err = label_attention_logic(&state, "ticket:linear:does-not-exist", true, now)
            .await
            .unwrap_err();
        assert!(matches!(err, CmdError::InvalidInput));
        assert!(store::load_labels(&state.pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn turning_off_assistant_unloads_only_our_model() {
        // Case 1: Astryn loaded `ours` -> turning off unloads `ours`.
        let (url, recorded) = serve(vec![
            (
                "200 OK",
                json!({ "data": [{ "id": "ours", "status": { "value": "unloaded" } }] }),
            ),
            ("200 OK", json!({})),
            (
                "200 OK",
                json!({ "data": [{ "id": "ours", "status": { "value": "loaded" } }] }),
            ),
            ("200 OK", json!({})),
        ])
        .await;
        let (_d1, state) = test_state(&[ModuleId::Llm]).await;
        set_llm_config_logic(
            state.secret_store.clone(),
            &state.pool,
            url,
            "ours".to_string(),
            None,
        )
        .await
        .unwrap();
        engine::save_settings(
            &state.pool,
            &engine::Settings {
                enabled: true,
                ..engine::Settings::default()
            },
        )
        .await
        .unwrap();
        engine::with_model_timed(&state, false, fast_timing(), &always, |_, _| async {
            Ok(())
        })
        .await
        .unwrap();

        set_assistant_settings_logic(
            &state,
            engine::Settings {
                enabled: false,
                ..engine::Settings::default()
            },
        )
        .await
        .unwrap();

        let log = recorded.lock().unwrap();
        assert_eq!(log.last().unwrap().0, "POST /models/unload HTTP/1.1");
        assert_eq!(
            serde_json::from_str::<Value>(&log.last().unwrap().1).unwrap(),
            json!({ "model": "ours" })
        );
        drop(log);

        // Case 2: `ours` was already loaded by the owner -> turning off sends no unload.
        let (url2, recorded2) = serve(vec![(
            "200 OK",
            json!({ "data": [{ "id": "ours", "status": { "value": "loaded" } }] }),
        )])
        .await;
        let (_d2, state2) = test_state(&[ModuleId::Llm]).await;
        set_llm_config_logic(
            state2.secret_store.clone(),
            &state2.pool,
            url2,
            "ours".to_string(),
            None,
        )
        .await
        .unwrap();
        engine::save_settings(
            &state2.pool,
            &engine::Settings {
                enabled: true,
                ..engine::Settings::default()
            },
        )
        .await
        .unwrap();
        engine::with_model_timed(&state2, false, fast_timing(), &always, |_, _| async {
            Ok(())
        })
        .await
        .unwrap();

        set_assistant_settings_logic(
            &state2,
            engine::Settings {
                enabled: false,
                ..engine::Settings::default()
            },
        )
        .await
        .unwrap();

        let log2 = recorded2.lock().unwrap();
        assert!(log2.iter().all(|(line, _)| !line.starts_with("POST ")));
    }
}
