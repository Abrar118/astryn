//! WhatsApp accounts: list, add, open and remove.

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use super::{AppState, CmdError};
use crate::whatsapp::{self, Account, Unread};

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    pub name: String,
    pub unread: u32,
}

#[tauri::command]
pub async fn list_whatsapp_accounts(
    state: State<'_, AppState>,
    unread: State<'_, Unread>,
) -> Result<Vec<AccountView>, CmdError> {
    state.require(crate::modules::ModuleId::Whatsapp)?;
    let accounts = whatsapp::load_accounts(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let counts = unread.0.lock().map_err(|_| CmdError::Internal)?;
    Ok(accounts
        .into_iter()
        .map(|a| AccountView {
            unread: counts.get(&a.id).copied().unwrap_or(0),
            id: a.id,
            name: a.name,
        })
        .collect())
}

#[tauri::command]
pub async fn add_whatsapp_account(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Whatsapp)?;
    let name = whatsapp::clean_name(&name).ok_or(CmdError::InvalidInput)?;
    let mut accounts = whatsapp::load_accounts(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    if accounts.len() >= whatsapp::MAX_ACCOUNTS {
        return Err(CmdError::InvalidInput);
    }
    let account = Account {
        id: whatsapp::new_id().ok_or(CmdError::Internal)?,
        name,
    };
    accounts.push(account.clone());
    whatsapp::save_accounts(&state.pool, &accounts)
        .await
        .map_err(|_| CmdError::Internal)?;
    whatsapp::open_window(&app, &account, true).map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn open_whatsapp_account(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Whatsapp)?;
    let account = whatsapp::load_accounts(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)?
        .into_iter()
        .find(|a| a.id == id)
        .ok_or(CmdError::InvalidInput)?;
    whatsapp::open_window(&app, &account, true).map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn remove_whatsapp_account(
    app: AppHandle,
    state: State<'_, AppState>,
    unread: State<'_, Unread>,
    id: String,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Whatsapp)?;
    let mut accounts = whatsapp::load_accounts(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let Some(at) = accounts.iter().position(|a| a.id == id) else {
        return Err(CmdError::InvalidInput);
    };
    // Wipe the login while a window exists to do it, then close that window.
    whatsapp::open_window(&app, &accounts[at], false).map_err(|_| CmdError::Internal)?;
    if let Some(window) = app.get_webview_window(&whatsapp::label(&id)) {
        let _ = window.clear_all_browsing_data();
        let _ = window.destroy();
    }
    accounts.remove(at);
    whatsapp::save_accounts(&state.pool, &accounts)
        .await
        .map_err(|_| CmdError::Internal)?;
    if let Ok(mut counts) = unread.0.lock() {
        counts.remove(&id);
    }
    if let Some(root) = whatsapp::data_root(&app) {
        // Best effort: Windows may still hold the folder for a moment.
        let _ = std::fs::remove_dir_all(root.join(&id));
    }
    Ok(())
}
