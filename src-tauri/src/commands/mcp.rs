//! Settings commands for agent access (the MCP server). Management commands,
//! always callable. None of them returns the access token.

use tauri::{AppHandle, Manager, State};

use super::CmdError;
use crate::mcp::{McpSettings, McpState, McpStatus};

#[tauri::command]
pub fn get_mcp_status(mcp: State<'_, McpState>) -> McpStatus {
    mcp.status()
}

#[tauri::command]
pub async fn set_mcp_access(
    app: AppHandle,
    enabled: bool,
    read_write: bool,
    chat: bool,
    mail: Option<bool>,
) -> Result<McpStatus, CmdError> {
    let current_mail = app.state::<McpState>().status().mail;
    let next = McpSettings {
        enabled,
        read_write,
        chat,
        mail: mail.unwrap_or(current_mail),
    };
    crate::mcp::set_access(&app, next).await
}

#[tauri::command]
pub async fn regenerate_mcp_token(app: AppHandle) -> Result<McpStatus, CmdError> {
    crate::mcp::regenerate_token(&app).await
}
