//! Commands for inbox sorting, and the run that tags new mail.

use std::sync::atomic::Ordering;

use serde::Serialize;
use serde_json::{json, Value};
use tauri::State;
use time::OffsetDateTime;

use super::{AppState, CmdError};
use crate::assistant::router::Router;
use crate::assistant::{engine, mail_sort, remote_model, tools};
use crate::db::google as gdb;
use crate::google::{calendar, gmail_send, scopes};
use crate::modules::ModuleId;

const NOT_ALLOWED_MSG: &str =
    "Turn on \"Let the assistant change Gmail\" and sign in to that account again first.";
const PERSONAL_MSG: &str = "Only personal Gmail addresses can be sorted.";

/// A Gmail account that may be changed, with its address.
async fn writable(state: &AppState, account_id: &str) -> Result<String, CmdError> {
    let account = gdb::load_account(&state.pool, account_id)
        .await
        .map_err(|_| CmdError::Internal)?
        .filter(|a| a.services.contains(&ModuleId::Gmail))
        .ok_or(CmdError::InvalidInput)?;
    if !tools::gmail_write_active(state).await
        || !account.scopes.iter().any(|s| s == scopes::GMAIL_MODIFY)
    {
        return Err(CmdError::Assistant(NOT_ALLOWED_MSG.to_string()));
    }
    account.email.ok_or(CmdError::InvalidInput)
}

async fn post(
    state: &AppState,
    account_id: &str,
    url: &str,
    body: &Value,
) -> Result<Value, String> {
    state
        .google
        .account(account_id)
        .send_json(reqwest::Method::POST, url, Some(body))
        .await
        .map_err(|e| crate::commands::google::map_google_err(e).to_string())
}

/// The ids of the three labels, creating the ones that aren't there yet.
async fn ensure_labels(state: &AppState, account_id: &str) -> Result<[String; 3], String> {
    let listed = state
        .google
        .account(account_id)
        .get_json(&gmail_send::labels_url())
        .await
        .map_err(|e| crate::commands::google::map_google_err(e).to_string())?;
    let find = |name: &str| {
        listed["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|l| l["name"] == name)
            .and_then(|l| l["id"].as_str())
            .map(str::to_string)
    };
    let mut ids: [String; 3] = Default::default();
    for (slot, (_, name)) in ids.iter_mut().zip(mail_sort::TAGS) {
        *slot = match find(name) {
            Some(id) => id,
            None => {
                let body = json!({
                    "name": name,
                    "labelListVisibility": "labelShow",
                    "messageListVisibility": "show"
                });
                post(state, account_id, &gmail_send::labels_url(), &body).await?["id"]
                    .as_str()
                    .ok_or_else(|| "Couldn't create the labels.".to_string())?
                    .to_string()
            }
        };
    }
    Ok(ids)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SortAccount {
    pub account_id: String,
    pub email: String,
    pub personal: bool,
    pub on: bool,
    pub cleanup_done: bool,
    /// Tagged threads not yet labelled in Gmail.
    pub preview: Vec<mail_sort::Group>,
}

async fn sort_account(
    state: &AppState,
    account_id: String,
    email: String,
) -> Result<SortAccount, CmdError> {
    let saved = mail_sort::account(&state.pool, &account_id)
        .await
        .map_err(CmdError::Assistant)?;
    Ok(SortAccount {
        personal: mail_sort::is_personal(&email),
        on: saved.is_some(),
        cleanup_done: saved.is_some_and(|a| a.cleanup_done),
        preview: mail_sort::preview(&state.pool, &account_id)
            .await
            .map_err(CmdError::Assistant)?,
        account_id,
        email,
    })
}

#[tauri::command]
pub async fn get_mail_sort(state: State<'_, AppState>) -> Result<Vec<SortAccount>, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    let accounts = gdb::list_accounts(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let mut out = Vec::new();
    for a in accounts {
        if !a.services.contains(&ModuleId::Gmail) {
            continue;
        }
        if let Some(email) = a.email {
            out.push(sort_account(&state, a.id, email).await?);
        }
    }
    Ok(out)
}

#[tauri::command]
pub async fn set_mail_sort(
    state: State<'_, AppState>,
    account_id: String,
    on: bool,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    if !on {
        return mail_sort::turn_off(&state.pool, &account_id)
            .await
            .map_err(CmdError::Assistant);
    }
    let email = writable(&state, &account_id).await?;
    if !mail_sort::is_personal(&email) {
        return Err(CmdError::Assistant(PERSONAL_MSG.to_string()));
    }
    let labels = ensure_labels(&state, &account_id)
        .await
        .map_err(CmdError::Assistant)?;
    mail_sort::turn_on(
        &state.pool,
        &account_id,
        [&labels[0], &labels[1], &labels[2]],
    )
    .await
    .map_err(CmdError::Assistant)
}

async fn ask(
    router: &Router,
    model: &str,
    body: Value,
    keep: &(dyn Fn() -> bool + Send + Sync),
) -> Result<String, String> {
    router
        .chat(
            model,
            body,
            crate::assistant::chat::CALL_LIMIT,
            keep,
            &mut |_| {},
        )
        .await
        .map(|reply| reply.text)
        .map_err(|e| e.to_string())
}

/// Tags one batch for the preview and returns how many are left. Nothing in
/// Gmail changes.
#[tauri::command]
pub async fn preview_mail_sort(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<usize, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    state.require(crate::modules::ModuleId::Llm)?;
    writable(&state, &account_id).await?;
    let state: &AppState = &state;
    let generation = state.assistant.generation.load(Ordering::SeqCst);
    let keep = move || state.assistant.generation.load(Ordering::SeqCst) == generation;
    let keep: &(dyn Fn() -> bool + Send + Sync) = &keep;
    let id = account_id.as_str();
    engine::with_model(state, false, keep, |router, model| async move {
        mail_sort::sort_batch(&state.pool, id, |body| async move {
            ask(&router, &model, body, keep).await
        })
        .await
    })
    .await
    .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn set_mail_sort_sender(
    state: State<'_, AppState>,
    account_id: String,
    sender: String,
    tag: String,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    let now = calendar::format_instant(OffsetDateTime::now_utc());
    mail_sort::choose(&state.pool, &account_id, &sender, &tag, &now)
        .await
        .map_err(CmdError::Assistant)
}

async fn apply(state: &AppState, account: &mail_sort::Account) -> Result<usize, String> {
    mail_sort::apply(&state.pool, account, |url, body| async move {
        post(state, &account.account_id, &url, &body)
            .await
            .map(|_| ())
    })
    .await
}

#[tauri::command]
pub async fn apply_mail_sort(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<usize, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    writable(&state, &account_id).await?;
    let account = mail_sort::account(&state.pool, &account_id)
        .await
        .map_err(CmdError::Assistant)?
        .ok_or(CmdError::InvalidInput)?;
    apply(&state, &account).await.map_err(CmdError::Assistant)
}

/// Learns from label changes and tags new mail, on accounts whose first
/// cleanup was applied. Skips when the model is busy.
pub(crate) async fn run_due(state: &AppState) {
    if !state.module_active(ModuleId::Gmail) || !state.module_active(ModuleId::Llm) {
        return;
    }
    // The desktop does this; a client only holds files.
    if remote_model::is_on(&state.pool).await.unwrap_or(true) {
        return;
    }
    let Ok(accounts) = mail_sort::accounts(&state.pool).await else {
        return;
    };
    for account in accounts.iter().filter(|a| a.cleanup_done) {
        if writable(state, &account.account_id).await.is_err() {
            continue;
        }
        let now = calendar::format_instant(OffsetDateTime::now_utc());
        let _ = mail_sort::learn(&state.pool, account, &now).await;
        let waiting = mail_sort::unsorted(&state.pool, &account.account_id).await;
        if waiting.is_ok_and(|w| !w.is_empty()) {
            let generation = state.assistant.generation.load(Ordering::SeqCst);
            let keep = move || state.assistant.generation.load(Ordering::SeqCst) == generation;
            let keep: &(dyn Fn() -> bool + Send + Sync) = &keep;
            let id = account.account_id.as_str();
            let _ = engine::try_with_model(state, false, keep, |router, model| async move {
                mail_sort::sort_batch(&state.pool, id, |body| async move {
                    ask(&router, &model, body, keep).await
                })
                .await
            })
            .await;
        }
        let _ = apply(state, account).await;
    }
}
