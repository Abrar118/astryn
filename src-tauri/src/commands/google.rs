//! Google commands: shared OAuth client config, multi-account browser
//! sign-in/out, per-account service assignment, status, and Google Calendar
//! (per-account calendars, sync, cached events). Wrappers stay thin; the
//! `_logic` fns take injected network closures.

use serde::Serialize;
use sqlx::SqlitePool;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tauri::State;
use time::{Duration, OffsetDateTime};
use tokio::sync::Notify;

use super::{AppState, CmdError};
use crate::db::google as gdb;
use crate::google::calendar::{self, EventChange, EventQuery, ParsedCalendar, ParsedEvent};
use crate::google::client::{paginate, Paged};
use crate::google::scopes;
use crate::google::{
    new_account_id, oauth, valid_account_id, GoogleAccountHandle, GoogleError, GoogleState,
};
use crate::modules::{ModuleId, ModuleState};

/// Pages read per calendar or list (250 per page).
const MAX_EVENT_PAGES: usize = 40;
const MAX_CALENDAR_PAGES: usize = 10;

pub fn map_google_err(e: GoogleError) -> CmdError {
    match e {
        GoogleError::Network | GoogleError::Server => CmdError::GoogleUnreachable,
        GoogleError::Auth => CmdError::GoogleAuth,
        GoogleError::InvalidClient => CmdError::GoogleInvalidConfig,
        GoogleError::Forbidden => CmdError::GoogleForbidden,
        GoogleError::RateLimited(_) => CmdError::RateLimited,
        GoogleError::NotConfigured => CmdError::GoogleNotConfigured,
        GoogleError::SignInFailed => CmdError::GoogleSignInFailed,
        GoogleError::NotFound
        | GoogleError::Gone
        | GoogleError::Malformed
        | GoogleError::Api(_) => CmdError::GoogleApi,
    }
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncErrorKind {
    Auth,
    Forbidden,
    Network,
    RateLimited,
    NotConfigured,
    Api,
    WorkspaceChanged,
    Internal,
}

pub fn classify_sync_error(e: &CmdError) -> SyncErrorKind {
    match e {
        CmdError::GoogleAuth => SyncErrorKind::Auth,
        CmdError::GoogleForbidden => SyncErrorKind::Forbidden,
        CmdError::GoogleUnreachable => SyncErrorKind::Network,
        CmdError::RateLimited => SyncErrorKind::RateLimited,
        CmdError::GoogleNotConfigured => SyncErrorKind::NotConfigured,
        CmdError::WorkspaceChanged => SyncErrorKind::WorkspaceChanged,
        CmdError::GoogleApi | CmdError::GoogleInvalidConfig | CmdError::GoogleSignInFailed => {
            SyncErrorKind::Api
        }
        _ => SyncErrorKind::Internal,
    }
}

/// Per-account outcome returned by multi-account syncs (Calendar, Gmail).
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountSyncResult {
    pub account_id: String,
    pub email: Option<String>,
    pub ok: bool,
    pub error: Option<SyncErrorKind>,
    pub message: Option<String>,
}

impl AccountSyncResult {
    pub fn ok(account_id: String, email: Option<String>) -> Self {
        Self {
            account_id,
            email,
            ok: true,
            error: None,
            message: None,
        }
    }

    pub fn err(account_id: String, email: Option<String>, err: &CmdError) -> Self {
        Self {
            account_id,
            email,
            ok: false,
            error: Some(classify_sync_error(err)),
            message: Some(err.to_string()),
        }
    }
}

/// Account commands are shared by every Google module, so no single module owns
/// them: they work while any Google module is on.
pub fn require_google_in(state: &ModuleState) -> Result<(), CmdError> {
    if scopes::enabled_google_modules(&state.enabled).is_empty() {
        Err(CmdError::ModuleDisabled)
    } else {
        Ok(())
    }
}

fn require_google(state: &AppState) -> Result<(), CmdError> {
    require_google_in(&state.modules.read().unwrap_or_else(|e| e.into_inner()))
}

fn enabled_modules(state: &AppState) -> BTreeSet<ModuleId> {
    state
        .modules
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .enabled
        .clone()
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, crate::secrets::SecretError> + Send + 'static,
) -> Result<T, CmdError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)
}

fn same_email(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

// ---- Accounts & status ----------------------------------------------------

#[derive(Serialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum GoogleConnection {
    NotConfigured,
    Unverified,
    Connected,
}

#[derive(Serialize, Debug, PartialEq, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GoogleAccountStatus {
    pub id: String,
    pub state: GoogleConnection,
    pub email: Option<String>,
    pub scopes: Vec<String>,
    pub services: Vec<ModuleId>,
    /// Assigned and enabled Google modules whose scopes this account's grant lacks.
    pub reconnect: Vec<ModuleId>,
}

/// What Settings shows. No secret is ever part of it.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GoogleStatus {
    pub client_id: Option<String>,
    pub has_client_secret: bool,
    pub accounts: Vec<GoogleAccountStatus>,
}

/// Extra OAuth scopes needed while the assistant is allowed to create calendar
/// events or to change Gmail.
pub async fn calendar_extra_scopes(pool: &SqlitePool) -> Vec<&'static str> {
    let Ok(settings) = crate::assistant::engine::load_settings(pool).await else {
        return Vec::new();
    };
    [
        (settings.calendar_write, scopes::CALENDAR_EVENTS),
        (settings.gmail_write, scopes::GMAIL_MODIFY),
        (settings.chat_write, scopes::CHAT_CREATE),
    ]
    .into_iter()
    .filter_map(|(on, scope)| on.then_some(scope))
    .collect()
}

pub fn build_account_status(
    has_token: bool,
    account: gdb::AccountRecord,
    enabled: &BTreeSet<ModuleId>,
    calendar_extra: &[&'static str],
) -> GoogleAccountStatus {
    let state = match (has_token, account.email.is_some()) {
        (false, _) => GoogleConnection::NotConfigured,
        (true, true) => GoogleConnection::Connected,
        (true, false) => GoogleConnection::Unverified,
    };
    let reconnect = if has_token {
        scopes::needs_reconnect_for(&account.scopes, &account.services, enabled, calendar_extra)
    } else {
        scopes::enabled_google_modules(enabled)
            .into_iter()
            .filter(|m| account.services.contains(m))
            .collect()
    };
    GoogleAccountStatus {
        id: account.id,
        state,
        email: account.email,
        scopes: account.scopes,
        services: account.services,
        reconnect,
    }
}

pub async fn status_logic(
    g: &GoogleState,
    enabled: &BTreeSet<ModuleId>,
) -> Result<GoogleStatus, CmdError> {
    let client_id = gdb::load_client_id(&g.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let accounts = gdb::list_accounts(&g.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let calendar_extra = calendar_extra_scopes(&g.pool).await;
    let ids: Vec<String> = accounts.iter().map(|a| a.id.clone()).collect();
    let creds = g.creds.clone();
    let (has_secret, tokens) = blocking(move || {
        let secret = creds.client_secret()?.is_some();
        let mut present = Vec::with_capacity(ids.len());
        for id in ids {
            present.push(creds.refresh_token(&id)?.is_some());
        }
        Ok((secret, present))
    })
    .await?;
    let statuses = accounts
        .into_iter()
        .zip(tokens)
        .map(|(a, has_token)| build_account_status(has_token, a, enabled, &calendar_extra))
        .collect();
    Ok(GoogleStatus {
        client_id,
        has_client_secret: has_secret,
        accounts: statuses,
    })
}

/// Sign out one Google account locally: remove only its keychain token,
/// in-memory access token, calendars/events, Gmail messages, Drive cached
/// files, and (if it owned them) Chat/Tasks caches. If the keychain delete
/// fails, report it and leave the DB row so the user can retry.
pub async fn clear_one_account_logic(g: &GoogleState, account_id: &str) -> Result<(), CmdError> {
    if !valid_account_id(account_id) {
        return Err(CmdError::InvalidInput);
    }
    let _w = g.lock.lock().await;
    let _cal = g.calendar_lock.lock().await;
    let _tasks = g.tasks_lock.lock().await;
    let _drive = g.drive_lock.lock().await;
    let _chat = g.chat_lock.lock().await;
    let _gmail = g.gmail_lock.lock().await;

    let acct = gdb::load_account(&g.pool, account_id)
        .await
        .map_err(|_| CmdError::Internal)?;
    g.drop_account_handle(account_id).await;

    // Delete the keychain entry before mutating the DB: if secure storage fails,
    // we report the error and do not claim the account was removed.
    let creds = g.creds.clone();
    let aid = account_id.to_string();
    blocking(move || creds.clear_account(&aid)).await?;

    g.generation.fetch_add(1, Ordering::SeqCst);
    g.calendar_generation.fetch_add(1, Ordering::SeqCst);
    g.gmail_generation.fetch_add(1, Ordering::SeqCst);
    g.drive_generation.fetch_add(1, Ordering::SeqCst);

    let e = |_| CmdError::Internal;
    gdb::wipe_calendar_cache_for_account(&g.pool, account_id)
        .await
        .map_err(e)?;
    crate::db::gmail::wipe_gmail_cache_for_account(&g.pool, account_id)
        .await
        .map_err(e)?;
    crate::db::docs::wipe_gdrive_cache_for_account(&g.pool, account_id, true)
        .await
        .map_err(e)?;
    if let Some(ref acct) = acct {
        if acct.services.contains(&ModuleId::GoogleChat) {
            g.chat_generation.fetch_add(1, Ordering::SeqCst);
            crate::db::google_chat::wipe_chat_cache(&g.pool)
                .await
                .map_err(e)?;
        }
        if acct.services.contains(&ModuleId::GoogleTasks) {
            g.tasks_generation.fetch_add(1, Ordering::SeqCst);
            crate::db::google_tasks::wipe_tasks_cache(&g.pool)
                .await
                .map_err(e)?;
        }
    }
    gdb::delete_account(&g.pool, account_id).await.map_err(e)
}

/// Sign out every Google account (used when the shared OAuth client ID changes).
pub async fn clear_all_accounts_logic(g: &GoogleState) -> Result<(), CmdError> {
    let _w = g.lock.lock().await;
    let _cal = g.calendar_lock.lock().await;
    let _tasks = g.tasks_lock.lock().await;
    let _drive = g.drive_lock.lock().await;
    let _chat = g.chat_lock.lock().await;
    let _gmail = g.gmail_lock.lock().await;

    let accounts = gdb::list_accounts(&g.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let ids: Vec<String> = accounts.iter().map(|a| a.id.clone()).collect();
    g.drop_all_handles().await;

    let creds = g.creds.clone();
    let del_ids = ids.clone();
    blocking(move || {
        for id in del_ids {
            creds.clear_account(&id)?;
        }
        Ok(())
    })
    .await?;

    g.generation.fetch_add(1, Ordering::SeqCst);
    g.calendar_generation.fetch_add(1, Ordering::SeqCst);
    g.chat_generation.fetch_add(1, Ordering::SeqCst);
    g.gmail_generation.fetch_add(1, Ordering::SeqCst);
    g.drive_generation.fetch_add(1, Ordering::SeqCst);
    g.tasks_generation.fetch_add(1, Ordering::SeqCst);

    let e = |_| CmdError::Internal;
    gdb::wipe_calendar_cache(&g.pool).await.map_err(e)?;
    crate::db::google_chat::wipe_chat_cache(&g.pool)
        .await
        .map_err(e)?;
    crate::db::gmail::wipe_gmail_cache(&g.pool)
        .await
        .map_err(e)?;
    crate::db::google_tasks::wipe_tasks_cache(&g.pool)
        .await
        .map_err(e)?;
    for id in &ids {
        crate::db::docs::wipe_gdrive_cache_for_account(&g.pool, id, true)
            .await
            .map_err(e)?;
        gdb::delete_account(&g.pool, id).await.map_err(e)?;
    }
    Ok(())
}

/// Save the user's OAuth client. A different client ID invalidates all stored
/// grants, so all accounts are signed out; the secret is kept when none is given.
pub async fn set_client_logic(
    g: &GoogleState,
    client_id: String,
    client_secret: Option<String>,
) -> Result<(), CmdError> {
    let client_id = client_id.trim().to_string();
    if !oauth::valid_client_id(&client_id) {
        return Err(CmdError::GoogleInvalidConfig);
    }
    let secret = client_secret
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if secret.as_ref().is_some_and(|s| s.len() > 200) {
        return Err(CmdError::GoogleInvalidConfig);
    }
    let creds = g.creds.clone();
    let have_secret = blocking(move || creds.client_secret()).await?.is_some();
    if secret.is_none() && !have_secret {
        return Err(CmdError::GoogleInvalidConfig);
    }
    let previous = gdb::load_client_id(&g.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    if previous.as_deref().is_some_and(|p| p != client_id) {
        clear_all_accounts_logic(g).await?;
    }
    if let Some(secret) = secret {
        let creds = g.creds.clone();
        blocking(move || creds.save_client_secret(&secret)).await?;
        // Cached access tokens were issued to the old secret's session.
        g.clear_all_tokens().await;
    }
    crate::db::save_setting(&g.pool, crate::google::CLIENT_ID_KEY, &client_id)
        .await
        .map_err(|_| CmdError::Internal)
}

/// Compute the OAuth scope list and optional `login_hint` for a sign-in.
/// Requests only identity scopes plus `services` (unioned with the account's
/// already-assigned services when reconnecting).
pub async fn plan_sign_in_scopes(
    pool: &SqlitePool,
    services: &[ModuleId],
    reconnect_account_id: Option<&str>,
) -> Result<(Vec<String>, Option<String>), CmdError> {
    if services.iter().any(|m| !scopes::is_google_module(*m)) {
        return Err(CmdError::InvalidInput);
    }
    let mut wanted: BTreeSet<ModuleId> = services.iter().copied().collect();
    let mut login_hint = None;
    if let Some(id) = reconnect_account_id {
        if !valid_account_id(id) {
            return Err(CmdError::InvalidInput);
        }
        let acct = gdb::load_account(pool, id)
            .await
            .map_err(|_| CmdError::Internal)?
            .ok_or(CmdError::InvalidInput)?;
        for m in acct.services {
            wanted.insert(m);
        }
        login_hint = acct.email;
    }
    let calendar_extra = calendar_extra_scopes(pool).await;
    Ok((
        scopes::scopes_for_modules(&wanted, &calendar_extra),
        login_hint,
    ))
}

/// Store a finished sign-in.
/// - Reconnecting account A with a different email fails with
///   `GoogleAccountMismatch` and changes nothing.
/// - Adding an account whose email matches an existing account (case-insensitive)
///   updates that account instead of adding a duplicate.
/// - Plain reconnect / re-auth of the same email never wipes caches.
/// - Assigning a single-account service (Chat or Tasks) moves it from any prior
///   owner and wipes that service's old cache.
pub async fn finish_sign_in_logic(
    g: &GoogleState,
    grant: oauth::TokenGrant,
    services: &[ModuleId],
    reconnect_account_id: Option<&str>,
) -> Result<String, CmdError> {
    if services.iter().any(|m| !scopes::is_google_module(*m)) {
        return Err(CmdError::InvalidInput);
    }
    let refresh = grant
        .refresh_token
        .clone()
        .ok_or(CmdError::GoogleSignInFailed)?;

    let _w = g.lock.lock().await;
    let accounts = gdb::list_accounts(&g.pool)
        .await
        .map_err(|_| CmdError::Internal)?;

    let target_id = if let Some(req_id) = reconnect_account_id {
        if !valid_account_id(req_id) {
            return Err(CmdError::InvalidInput);
        }
        let target = accounts
            .iter()
            .find(|a| a.id == req_id)
            .ok_or(CmdError::InvalidInput)?;
        match (target.email.as_deref(), grant.email.as_deref()) {
            (Some(expected), Some(actual)) if !same_email(expected, actual) => {
                return Err(CmdError::GoogleAccountMismatch);
            }
            (Some(_), None) => {
                return Err(CmdError::GoogleAccountMismatch);
            }
            (None, Some(actual)) => {
                if accounts.iter().any(|a| {
                    a.id != target.id && a.email.as_deref().is_some_and(|e| same_email(e, actual))
                }) {
                    return Err(CmdError::GoogleAccountMismatch);
                }
            }
            _ => {}
        }
        req_id.to_string()
    } else if let Some(actual) = grant.email.as_deref() {
        if let Some(existing) = accounts
            .iter()
            .find(|a| a.email.as_deref().is_some_and(|e| same_email(e, actual)))
        {
            existing.id.clone()
        } else {
            new_account_id().map_err(map_google_err)?
        }
    } else {
        new_account_id().map_err(map_google_err)?
    };

    // Determine whether assigning `services` moves Chat or Tasks away from another account.
    let moves_single = |m: ModuleId| -> bool {
        services.contains(&m)
            && accounts
                .iter()
                .any(|a| a.id != target_id && a.services.contains(&m))
    };
    let move_chat = moves_single(ModuleId::GoogleChat);
    let move_tasks = moves_single(ModuleId::GoogleTasks);

    // Save refresh token first so a keychain failure leaves the DB untouched.
    let creds = g.creds.clone();
    let aid = target_id.clone();
    blocking(move || creds.save_refresh_token(&aid, &refresh)).await?;

    let e = |_| CmdError::Internal;
    // Hold moved service locks (tasks before chat, matching
    // clear_one_account_logic) through upsert_account and assign_service so no
    // sync can resolve the old owner between wipe and reassignment.
    let _t = if move_tasks {
        Some(g.tasks_lock.lock().await)
    } else {
        None
    };
    let _c = if move_chat {
        Some(g.chat_lock.lock().await)
    } else {
        None
    };
    if move_tasks {
        g.tasks_generation.fetch_add(1, Ordering::SeqCst);
        crate::db::google_tasks::wipe_tasks_cache(&g.pool)
            .await
            .map_err(e)?;
    }
    if move_chat {
        g.chat_generation.fetch_add(1, Ordering::SeqCst);
        crate::db::google_chat::wipe_chat_cache(&g.pool)
            .await
            .map_err(e)?;
    }

    let now = now_iso(OffsetDateTime::now_utc());
    gdb::upsert_account(
        &g.pool,
        &target_id,
        grant.email.as_deref(),
        &grant.scopes,
        &now,
    )
    .await
    .map_err(e)?;
    for &m in services {
        gdb::assign_service(&g.pool, &target_id, m)
            .await
            .map_err(e)?;
    }
    drop(_c);
    drop(_t);

    g.set_account_token(
        &target_id,
        crate::google::CachedToken::new(
            grant.access_token,
            grant.expires_in,
            std::time::Instant::now(),
        ),
    )
    .await;
    g.generation.fetch_add(1, Ordering::SeqCst);
    Ok(target_id)
}

/// Enable or disable one Google service on one account.
/// - Gmail, Calendar and Drive accept any number of accounts.
/// - Chat and Tasks accept exactly one: turning one on moves it and wipes its
///   old cache under its lock and generation guard.
/// - Turning a service off wipes only that account's cache for that service.
pub async fn set_account_service_logic(
    g: &GoogleState,
    account_id: &str,
    module: ModuleId,
    enabled: bool,
) -> Result<(), CmdError> {
    if !valid_account_id(account_id) || !scopes::is_google_module(module) {
        return Err(CmdError::InvalidInput);
    }
    let _w = g.lock.lock().await;
    let e = |_| CmdError::Internal;
    let acct = gdb::load_account(&g.pool, account_id)
        .await
        .map_err(e)?
        .ok_or(CmdError::InvalidInput)?;

    if enabled {
        if acct.services.contains(&module) {
            return Ok(());
        }
        match module {
            ModuleId::GoogleChat => {
                let _c = g.chat_lock.lock().await;
                g.chat_generation.fetch_add(1, Ordering::SeqCst);
                crate::db::google_chat::wipe_chat_cache(&g.pool)
                    .await
                    .map_err(e)?;
                gdb::assign_service(&g.pool, account_id, module)
                    .await
                    .map_err(e)?;
            }
            ModuleId::GoogleTasks => {
                let _t = g.tasks_lock.lock().await;
                g.tasks_generation.fetch_add(1, Ordering::SeqCst);
                crate::db::google_tasks::wipe_tasks_cache(&g.pool)
                    .await
                    .map_err(e)?;
                gdb::assign_service(&g.pool, account_id, module)
                    .await
                    .map_err(e)?;
            }
            _ => {
                gdb::assign_service(&g.pool, account_id, module)
                    .await
                    .map_err(e)?;
            }
        }
    } else {
        if !acct.services.contains(&module) {
            return Ok(());
        }
        match module {
            ModuleId::GoogleCalendar => {
                let _c = g.calendar_lock.lock().await;
                g.calendar_generation.fetch_add(1, Ordering::SeqCst);
                gdb::unassign_service(&g.pool, account_id, module)
                    .await
                    .map_err(e)?;
                gdb::wipe_calendar_cache_for_account(&g.pool, account_id)
                    .await
                    .map_err(e)?;
            }
            ModuleId::Gmail => {
                let _m = g.gmail_lock.lock().await;
                g.gmail_generation.fetch_add(1, Ordering::SeqCst);
                gdb::unassign_service(&g.pool, account_id, module)
                    .await
                    .map_err(e)?;
                crate::db::gmail::wipe_gmail_cache_for_account(&g.pool, account_id)
                    .await
                    .map_err(e)?;
            }
            ModuleId::GoogleDrive => {
                let _d = g.drive_lock.lock().await;
                g.drive_generation.fetch_add(1, Ordering::SeqCst);
                gdb::unassign_service(&g.pool, account_id, module)
                    .await
                    .map_err(e)?;
                crate::db::docs::wipe_gdrive_cache_for_account(&g.pool, account_id, false)
                    .await
                    .map_err(e)?;
            }
            ModuleId::GoogleChat => {
                let _c = g.chat_lock.lock().await;
                g.chat_generation.fetch_add(1, Ordering::SeqCst);
                gdb::unassign_service(&g.pool, account_id, module)
                    .await
                    .map_err(e)?;
                crate::db::google_chat::wipe_chat_cache(&g.pool)
                    .await
                    .map_err(e)?;
            }
            ModuleId::GoogleTasks => {
                let _t = g.tasks_lock.lock().await;
                g.tasks_generation.fetch_add(1, Ordering::SeqCst);
                gdb::unassign_service(&g.pool, account_id, module)
                    .await
                    .map_err(e)?;
                crate::db::google_tasks::wipe_tasks_cache(&g.pool)
                    .await
                    .map_err(e)?;
            }
            // Read live: nothing is cached for Classroom.
            ModuleId::GoogleClassroom => {
                gdb::unassign_service(&g.pool, account_id, module)
                    .await
                    .map_err(e)?;
            }
            _ => return Err(CmdError::InvalidInput),
        }
    }
    g.generation.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

/// Browser sign-in: bind a loopback port, open the consent page with only the
/// requested services' scopes, wait for the callback, exchange the code, and
/// store the grant.
async fn sign_in_logic(
    g: &GoogleState,
    services: Vec<ModuleId>,
    reconnect_account_id: Option<String>,
    cancel: Arc<Notify>,
    open: impl FnOnce(&str) -> bool,
) -> Result<(), CmdError> {
    let client_id = gdb::load_client_id(&g.pool)
        .await
        .map_err(|_| CmdError::Internal)?
        .ok_or(CmdError::GoogleNotConfigured)?;
    let creds = g.creds.clone();
    let secret = blocking(move || creds.client_secret())
        .await?
        .ok_or(CmdError::GoogleNotConfigured)?;
    let (scope_list, login_hint) =
        plan_sign_in_scopes(&g.pool, &services, reconnect_account_id.as_deref()).await?;

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|_| CmdError::GoogleSignInFailed)?;
    let port = listener
        .local_addr()
        .map_err(|_| CmdError::GoogleSignInFailed)?
        .port();
    let redirect = format!("http://127.0.0.1:{port}{}", oauth::CALLBACK_PATH);
    let verifier = oauth::new_verifier().map_err(map_google_err)?;
    let state = oauth::new_state().map_err(map_google_err)?;
    let prompt = if reconnect_account_id.is_some() {
        Some("consent")
    } else {
        Some("select_account consent")
    };
    let url = oauth::auth_url(&oauth::AuthParams {
        client_id: &client_id,
        redirect_uri: &redirect,
        challenge: &oauth::challenge_s256(&verifier),
        state: &state,
        scopes: &scope_list,
        prompt,
        login_hint: login_hint.as_deref(),
    });
    if !open(&url) {
        return Err(CmdError::GoogleSignInFailed);
    }
    let code = oauth::wait_for_code(listener, &state, oauth::SIGN_IN_TIMEOUT, cancel)
        .await
        .map_err(map_google_err)?;
    let grant = g
        .api
        .exchange_code(&client_id, &secret, &redirect, &code, &verifier)
        .await
        .map_err(|e| match e {
            // A bad code/verifier is a failed sign-in, not an expired session.
            GoogleError::Auth => CmdError::GoogleSignInFailed,
            other => map_google_err(other),
        })?;
    finish_sign_in_logic(g, grant, &services, reconnect_account_id.as_deref())
        .await
        .map(|_| ())
}

// ---- Calendar sync --------------------------------------------------------

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CalendarSyncSummary {
    pub calendars: i64,
    pub events: i64,
    pub accounts: Vec<AccountSyncResult>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CalendarList {
    pub calendars: Vec<gdb::CalendarRow>,
    pub last_synced_at: Option<String>,
}

/// How one calendar is read.
#[derive(Debug, Clone, PartialEq)]
pub enum SyncRequest {
    Full { time_min: String, time_max: String },
    Incremental { sync_token: String },
}

fn recently_full(full_synced_at: Option<&str>, now: OffsetDateTime) -> bool {
    full_synced_at
        .and_then(calendar::parse_instant)
        .is_some_and(|t| now - t < Duration::days(calendar::FULL_RESYNC_DAYS))
}

fn now_iso(now: OffsetDateTime) -> String {
    calendar::format_instant(now)
}

/// Read, then write, one calendar of one account. `Ok(None)` means the
/// generation changed (sign-out, module disabled) and nothing was written.
async fn sync_one<FE, FEF>(
    pool: &SqlitePool,
    account_id: &str,
    generation: &AtomicU64,
    gen0: u64,
    now: OffsetDateTime,
    state: &gdb::SyncState,
    fetch_events: &FE,
) -> Result<Option<i64>, CmdError>
where
    FE: Fn(String, SyncRequest) -> FEF,
    FEF: std::future::Future<Output = Result<Paged, GoogleError>>,
{
    let w = calendar::window(now);
    let full = SyncRequest::Full {
        time_min: w.time_min.clone(),
        time_max: w.time_max.clone(),
    };
    let incremental = state
        .sync_token
        .clone()
        .filter(|_| recently_full(state.full_synced_at.as_deref(), now));
    let (paged, was_full) = match incremental {
        Some(tok) => match fetch_events(
            state.id.clone(),
            SyncRequest::Incremental { sync_token: tok },
        )
        .await
        {
            // The token expired: read the window in full instead.
            Err(e) if calendar::needs_full_resync(&e) => (
                fetch_events(state.id.clone(), full)
                    .await
                    .map_err(map_google_err)?,
                true,
            ),
            other => (other.map_err(map_google_err)?, false),
        },
        None => (
            fetch_events(state.id.clone(), full)
                .await
                .map_err(map_google_err)?,
            true,
        ),
    };

    let mut upserts: Vec<ParsedEvent> = Vec::new();
    let mut deletes: Vec<String> = Vec::new();
    for item in &paged.items {
        match calendar::event_change(item) {
            Some(EventChange::Upsert(e)) => upserts.push(*e),
            Some(EventChange::Delete(id)) => deletes.push(id),
            None => {}
        }
    }
    if generation.load(Ordering::SeqCst) != gen0 {
        return Ok(None);
    }
    let count = upserts.len() as i64;
    let write = if was_full {
        gdb::replace_events(
            pool,
            account_id,
            &state.id,
            &upserts,
            paged.next_sync_token.as_deref(),
            &now_iso(now),
        )
        .await
    } else {
        gdb::apply_changes(
            pool,
            account_id,
            &state.id,
            &upserts,
            &deletes,
            paged.next_sync_token.as_deref(),
            &w.first_day,
        )
        .await
    };
    write.map_err(|_| CmdError::Internal)?;
    Ok(Some(count))
}

/// Refresh one account's calendar list and shown calendars.
pub async fn sync_calendar_account_logic<LC, LCF, FE, FEF>(
    pool: &SqlitePool,
    account_id: &str,
    generation: &AtomicU64,
    now: OffsetDateTime,
    list_calendars: LC,
    fetch_events: FE,
) -> Result<(i64, i64), CmdError>
where
    LC: FnOnce() -> LCF,
    LCF: std::future::Future<Output = Result<Vec<ParsedCalendar>, GoogleError>>,
    FE: Fn(String, SyncRequest) -> FEF,
    FEF: std::future::Future<Output = Result<Paged, GoogleError>>,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let db_err = |_| CmdError::Internal;
    let calendars = list_calendars().await.map_err(map_google_err)?;
    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    gdb::upsert_calendars(pool, account_id, &calendars)
        .await
        .map_err(db_err)?;
    let states = gdb::selected_sync_states(pool, account_id)
        .await
        .map_err(db_err)?;
    let mut events = 0;
    for st in &states {
        match sync_one(pool, account_id, generation, gen0, now, st, &fetch_events).await {
            Ok(Some(n)) => events += n,
            Ok(None) => return Err(CmdError::WorkspaceChanged),
            // A calendar the account can't read (or an odd payload) is skipped.
            Err(CmdError::GoogleForbidden | CmdError::GoogleApi) => {}
            Err(e) => return Err(e),
        }
    }
    gdb::save_sync_value(pool, account_id, gdb::CALENDAR_SYNCED_AT_KEY, &now_iso(now))
        .await
        .map_err(db_err)?;
    Ok((states.len() as i64, events))
}

/// Sync all Calendar-assigned accounts one by one. One account failing never
/// stops or wipes the others.
pub async fn sync_all_calendars_logic<LC, LCF, FE, FEF>(
    pool: &SqlitePool,
    generation: &AtomicU64,
    now: OffsetDateTime,
    list_calendars: LC,
    fetch_events: FE,
) -> Result<CalendarSyncSummary, CmdError>
where
    LC: Fn(String) -> LCF,
    LCF: std::future::Future<Output = Result<Vec<ParsedCalendar>, GoogleError>>,
    FE: Fn(String, String, SyncRequest) -> FEF,
    FEF: std::future::Future<Output = Result<Paged, GoogleError>>,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let assigned = gdb::accounts_for_service(pool, ModuleId::GoogleCalendar)
        .await
        .map_err(|_| CmdError::Internal)?;
    let mut total_cals = 0;
    let mut total_events = 0;
    let mut results = Vec::with_capacity(assigned.len());

    for acct in assigned {
        if generation.load(Ordering::SeqCst) != gen0 {
            return Err(CmdError::WorkspaceChanged);
        }
        let aid = acct.id.clone();
        let aid_events = acct.id.clone();
        let res = sync_calendar_account_logic(
            pool,
            &acct.id,
            generation,
            now,
            || list_calendars(aid),
            |cal_id, req| fetch_events(aid_events.clone(), cal_id, req),
        )
        .await;
        match res {
            Ok((cals, events)) => {
                total_cals += cals;
                total_events += events;
                results.push(AccountSyncResult::ok(acct.id, acct.email));
            }
            Err(CmdError::WorkspaceChanged) => return Err(CmdError::WorkspaceChanged),
            Err(err) => results.push(AccountSyncResult::err(acct.id, acct.email, &err)),
        }
    }
    Ok(CalendarSyncSummary {
        calendars: total_cals,
        events: total_events,
        accounts: results,
    })
}

async fn live_calendar_list(
    handle: &GoogleAccountHandle,
) -> Result<Vec<ParsedCalendar>, GoogleError> {
    let paged = paginate("items", MAX_CALENDAR_PAGES, |t| async move {
        handle
            .get_json(&calendar::calendar_list_url(t.as_deref()))
            .await
    })
    .await?;
    Ok(calendar::parse_calendar_list(&paged.items))
}

async fn live_events(
    handle: &GoogleAccountHandle,
    calendar_id: String,
    req: SyncRequest,
) -> Result<Paged, GoogleError> {
    paginate("items", MAX_EVENT_PAGES, |t| {
        let query = match &req {
            SyncRequest::Full { time_min, time_max } => EventQuery::Full { time_min, time_max },
            SyncRequest::Incremental { sync_token } => EventQuery::Incremental { sync_token },
        };
        let url = calendar::events_url(&calendar_id, &query, t.as_deref());
        async move { handle.get_json(&url).await }
    })
    .await
}

fn valid_day(s: &str) -> bool {
    s.len() == 10
        && time::Date::parse(s, &time::format_description::well_known::Iso8601::DATE).is_ok()
}

// ---- Tauri commands -------------------------------------------------------

#[tauri::command]
pub async fn get_google_status(state: State<'_, AppState>) -> Result<GoogleStatus, CmdError> {
    status_logic(&state.google, &enabled_modules(&state)).await
}

#[tauri::command]
pub async fn set_google_client(
    state: State<'_, AppState>,
    client_id: String,
    client_secret: Option<String>,
) -> Result<(), CmdError> {
    require_google(&state)?;
    set_client_logic(&state.google, client_id, client_secret).await
}

/// Open the system browser for consent for the requested services (or to
/// reconnect one existing account) and wait for the callback (up to 5 minutes).
/// A newer sign-in or `cancel_google_sign_in` ends this one.
#[tauri::command]
pub async fn google_sign_in(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    services: Vec<ModuleId>,
    reconnect_account_id: Option<String>,
) -> Result<(), CmdError> {
    use tauri_plugin_opener::OpenerExt;
    require_google(&state)?;
    let cancel = Arc::new(Notify::new());
    if let Some(previous) = state.google.sign_in.lock().await.replace(cancel.clone()) {
        previous.notify_one();
    }
    let result = sign_in_logic(
        &state.google,
        services,
        reconnect_account_id,
        cancel.clone(),
        |url| app.opener().open_url(url, None::<&str>).is_ok(),
    )
    .await;
    let mut slot = state.google.sign_in.lock().await;
    if slot.as_ref().is_some_and(|c| Arc::ptr_eq(c, &cancel)) {
        *slot = None;
    }
    result
}

#[tauri::command]
pub async fn cancel_google_sign_in(state: State<'_, AppState>) -> Result<(), CmdError> {
    require_google(&state)?;
    if let Some(cancel) = state.google.sign_in.lock().await.take() {
        cancel.notify_one();
    }
    Ok(())
}

/// Revoke one account's grant at Google (best effort), then forget only that account locally.
#[tauri::command]
pub async fn google_sign_out(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<(), CmdError> {
    require_google(&state)?;
    if !valid_account_id(&account_id) {
        return Err(CmdError::InvalidInput);
    }
    let g = &state.google;
    let creds = g.creds.clone();
    let aid = account_id.clone();
    if let Some(token) = blocking(move || creds.refresh_token(&aid)).await? {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(8), g.api.revoke(&token)).await;
    }
    clear_one_account_logic(g, &account_id).await
}

#[tauri::command]
pub async fn set_google_account_service(
    state: State<'_, AppState>,
    account_id: String,
    module: ModuleId,
    enabled: bool,
) -> Result<(), CmdError> {
    require_google(&state)?;
    set_account_service_logic(&state.google, &account_id, module, enabled).await
}

#[tauri::command]
pub async fn list_google_calendars(state: State<'_, AppState>) -> Result<CalendarList, CmdError> {
    state.require(crate::modules::ModuleId::GoogleCalendar)?;
    let e = |_| CmdError::Internal;
    Ok(CalendarList {
        calendars: gdb::list_calendars(&state.pool).await.map_err(e)?,
        last_synced_at: gdb::latest_sync_value(&state.pool, gdb::CALENDAR_SYNCED_AT_KEY)
            .await
            .map_err(e)?,
    })
}

#[tauri::command]
pub async fn set_google_calendars(
    state: State<'_, AppState>,
    account_id: String,
    ids: Vec<String>,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::GoogleCalendar)?;
    if !valid_account_id(&account_id) {
        return Err(CmdError::InvalidInput);
    }
    let _g = state.google.calendar_lock.lock().await;
    // It may have been turned off while this waited for the lock.
    state.require(crate::modules::ModuleId::GoogleCalendar)?;
    gdb::set_selected(&state.pool, &account_id, &ids)
        .await
        .map_err(|_| CmdError::Internal)
}

pub async fn sync_google_calendar_live(state: &AppState) -> Result<CalendarSyncSummary, CmdError> {
    state.require(crate::modules::ModuleId::GoogleCalendar)?;
    let _g = state.google.calendar_lock.lock().await;
    // It may have been turned off while this waited for the lock.
    state.require(crate::modules::ModuleId::GoogleCalendar)?;
    let g = &state.google;
    sync_all_calendars_logic(
        &state.pool,
        &g.calendar_generation,
        OffsetDateTime::now_utc(),
        |aid| {
            let handle = g.account(&aid);
            async move { live_calendar_list(&handle).await }
        },
        |aid, cal_id, req| {
            let handle = g.account(&aid);
            async move { live_events(&handle, cal_id, req).await }
        },
    )
    .await
}

#[tauri::command]
pub async fn sync_google_calendar(
    state: State<'_, AppState>,
) -> Result<CalendarSyncSummary, CmdError> {
    state.require(crate::modules::ModuleId::GoogleCalendar)?;
    sync_google_calendar_live(&state).await
}

#[tauri::command]
pub async fn list_google_events(
    state: State<'_, AppState>,
    start: String,
    end: String,
) -> Result<Vec<gdb::EventRow>, CmdError> {
    state.require(crate::modules::ModuleId::GoogleCalendar)?;
    if !valid_day(&start) || !valid_day(&end) {
        return Err(CmdError::InvalidInput);
    }
    gdb::list_events(&state.pool, &start, &end)
        .await
        .map_err(|_| CmdError::Internal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::client::GoogleApi;
    use crate::secrets::{SecretError, SecretStore};
    use serde_json::json;
    use std::sync::Mutex;

    async fn google() -> (tempfile::TempDir, GoogleState) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        let g = GoogleState::new(
            crate::google::fake::creds(),
            GoogleApi::new().unwrap(),
            pool,
        );
        (dir, g)
    }

    const CID: &str = "123-abc.apps.googleusercontent.com";

    fn on(ids: &[ModuleId]) -> BTreeSet<ModuleId> {
        ids.iter().copied().collect()
    }

    fn grant(email: &str, rt: Option<&str>, scope_list: &[&str]) -> oauth::TokenGrant {
        oauth::TokenGrant {
            access_token: format!("at-{email}"),
            refresh_token: rt.map(str::to_string),
            expires_in: 3600,
            scopes: scope_list.iter().map(|s| s.to_string()).collect(),
            email: Some(email.into()),
        }
    }

    #[test]
    fn account_commands_need_some_google_module() {
        let st = |ids: &[ModuleId]| ModuleState {
            enabled: on(ids),
            onboarded: true,
        };
        assert!(matches!(
            require_google_in(&st(&[ModuleId::Slack])),
            Err(CmdError::ModuleDisabled)
        ));
        assert!(require_google_in(&st(&[ModuleId::GoogleCalendar])).is_ok());
    }

    #[test]
    fn reconnect_is_per_account_based_on_assigned_and_enabled_services() {
        let mk = |scopes: &[&str], services: &[ModuleId]| gdb::AccountRecord {
            id: "a1".into(),
            email: Some("me@corp.example".into()),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
            created_at: "now".into(),
            services: services.to_vec(),
        };
        let enabled = on(&[ModuleId::GoogleCalendar, ModuleId::Gmail]);
        // Only assigned to Calendar -> missing Gmail scope never triggers reconnect.
        let s = build_account_status(
            true,
            mk(
                &["openid", scopes::CALENDAR_READONLY],
                &[ModuleId::GoogleCalendar],
            ),
            &enabled,
            &[],
        );
        assert_eq!(s.state, GoogleConnection::Connected);
        assert!(s.reconnect.is_empty());

        // Assigned to Calendar + Gmail, only Calendar granted -> only Gmail needs reconnect.
        let s = build_account_status(
            true,
            mk(
                &["openid", scopes::CALENDAR_READONLY],
                &[ModuleId::GoogleCalendar, ModuleId::Gmail],
            ),
            &enabled,
            &[],
        );
        assert_eq!(s.reconnect, vec![ModuleId::Gmail]);

        // Missing token marks account NotConfigured and flags assigned enabled services.
        let s = build_account_status(false, mk(&[], &[ModuleId::Gmail]), &enabled, &[]);
        assert_eq!(s.state, GoogleConnection::NotConfigured);
        assert_eq!(s.reconnect, vec![ModuleId::Gmail]);
    }

    #[tokio::test]
    async fn calendar_write_setting_adds_events_scope_only_while_on() {
        let (_d, g) = google().await;
        let id = finish_sign_in_logic(
            &g,
            grant(
                "alice@corp.example",
                Some("rt1"),
                &["openid", "email", scopes::CALENDAR_READONLY],
            ),
            &[ModuleId::GoogleCalendar],
            None,
        )
        .await
        .unwrap();
        let enabled = on(&[ModuleId::GoogleCalendar, ModuleId::Gmail]);

        // Setting off: readonly only, no reconnect needed.
        let (scopes_off, _) = plan_sign_in_scopes(&g.pool, &[ModuleId::GoogleCalendar], Some(&id))
            .await
            .unwrap();
        assert_eq!(
            scopes_off,
            vec!["openid", "email", scopes::CALENDAR_READONLY]
        );
        let st_off = status_logic(&g, &enabled).await.unwrap();
        assert!(st_off.accounts[0].reconnect.is_empty());

        // Setting on: calendar.events added to sign-in and flags reconnect.
        crate::assistant::engine::save_settings(
            &g.pool,
            &crate::assistant::engine::Settings {
                calendar_write: true,
                gmail_write: false,
                chat_write: false,
                ..crate::assistant::engine::Settings::default()
            },
        )
        .await
        .unwrap();
        let (scopes_on, _) = plan_sign_in_scopes(&g.pool, &[ModuleId::GoogleCalendar], Some(&id))
            .await
            .unwrap();
        assert_eq!(
            scopes_on,
            vec![
                "openid",
                "email",
                scopes::CALENDAR_READONLY,
                scopes::CALENDAR_EVENTS
            ]
        );
        let st_on = status_logic(&g, &enabled).await.unwrap();
        assert_eq!(st_on.accounts[0].reconnect, vec![ModuleId::GoogleCalendar]);

        // Gmail-only sign-in never requests calendar.events even when the setting is on.
        let (gmail_scopes, _) = plan_sign_in_scopes(&g.pool, &[ModuleId::Gmail], None)
            .await
            .unwrap();
        assert_eq!(
            gmail_scopes,
            vec!["openid", "email", scopes::GMAIL_READONLY]
        );
    }

    #[test]
    fn status_serializes_no_secret_fields() {
        let s = GoogleStatus {
            client_id: Some(CID.into()),
            has_client_secret: true,
            accounts: vec![],
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(
            json.contains("hasClientSecret")
                && !json.contains("refresh")
                && !json.contains("\"secret")
        );
    }

    #[tokio::test]
    async fn requested_scopes_match_only_the_chosen_services_and_union_on_reconnect() {
        let (_d, g) = google().await;
        let (scopes_new, hint) = plan_sign_in_scopes(&g.pool, &[ModuleId::Gmail], None)
            .await
            .unwrap();
        assert_eq!(scopes_new, vec!["openid", "email", scopes::GMAIL_READONLY]);
        assert_eq!(hint, None);

        let id = finish_sign_in_logic(
            &g,
            grant(
                "work@corp.example",
                Some("rt1"),
                &["openid", scopes::GMAIL_READONLY],
            ),
            &[ModuleId::Gmail],
            None,
        )
        .await
        .unwrap();

        // Reconnecting with Calendar unions the account's already-assigned Gmail with Calendar,
        // without pulling in Drive, Chat or Tasks.
        let (scopes_rec, hint) =
            plan_sign_in_scopes(&g.pool, &[ModuleId::GoogleCalendar], Some(&id))
                .await
                .unwrap();
        assert_eq!(
            scopes_rec,
            vec![
                "openid",
                "email",
                scopes::CALENDAR_READONLY,
                scopes::GMAIL_READONLY
            ]
        );
        assert_eq!(hint.as_deref(), Some("work@corp.example"));
    }

    #[tokio::test]
    async fn reconnect_with_wrong_email_fails_and_changes_nothing() {
        let (_d, g) = google().await;
        let id = finish_sign_in_logic(
            &g,
            grant(
                "alice@corp.example",
                Some("rt-alice"),
                &["openid", scopes::GMAIL_READONLY],
            ),
            &[ModuleId::Gmail],
            None,
        )
        .await
        .unwrap();

        let res = finish_sign_in_logic(
            &g,
            grant(
                "bob@corp.example",
                Some("rt-bob"),
                &["openid", scopes::GMAIL_READONLY, scopes::CALENDAR_READONLY],
            ),
            &[ModuleId::GoogleCalendar],
            Some(&id),
        )
        .await;
        assert!(matches!(res, Err(CmdError::GoogleAccountMismatch)));

        // Alice's token, email, scopes and services are completely unchanged.
        assert_eq!(
            g.creds.refresh_token(&id).unwrap().as_deref(),
            Some("rt-alice")
        );
        let accounts = gdb::list_accounts(&g.pool).await.unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].email.as_deref(), Some("alice@corp.example"));
        assert_eq!(accounts[0].services, vec![ModuleId::Gmail]);
        assert_eq!(accounts[0].scopes.len(), 2);
    }

    #[tokio::test]
    async fn plain_reconnect_and_same_email_signin_update_without_duplicates_or_cache_wipe() {
        let (_d, g) = google().await;
        let id = finish_sign_in_logic(
            &g,
            grant(
                "Alice@Corp.Example",
                Some("rt1"),
                &["openid", scopes::GMAIL_READONLY],
            ),
            &[ModuleId::Gmail],
            None,
        )
        .await
        .unwrap();
        crate::db::gmail::replace_all(
            &g.pool,
            &id,
            &[crate::google::gmail::ParsedMail {
                id: "m1".into(),
                thread_id: "t1".into(),
                from_name: None,
                from_addr: None,
                subject: "Keep me".into(),
                snippet: String::new(),
                date_ms: 1,
                category: "primary".into(),
                important: false,
                starred: false,
                unread: true,
                in_inbox: true,
                ..Default::default()
            }],
            Some("h1"),
            "now",
        )
        .await
        .unwrap();

        // Adding again with same email (different case) updates existing account instead of duplicating.
        let id2 = finish_sign_in_logic(
            &g,
            grant(
                "alice@corp.example",
                Some("rt2"),
                &["openid", scopes::GMAIL_READONLY, scopes::CALENDAR_READONLY],
            ),
            &[ModuleId::GoogleCalendar],
            None,
        )
        .await
        .unwrap();
        assert_eq!(id2, id);
        assert_eq!(gdb::list_accounts(&g.pool).await.unwrap().len(), 1);
        assert_eq!(g.creds.refresh_token(&id).unwrap().as_deref(), Some("rt2"));
        // Cached mail was NOT wiped.
        assert_eq!(
            crate::db::gmail::list_mails(&g.pool).await.unwrap().len(),
            1
        );

        // Explicit reconnect with same email also keeps caches intact.
        let id3 = finish_sign_in_logic(
            &g,
            grant(
                "ALICE@corp.example",
                Some("rt3"),
                &["openid", scopes::GMAIL_READONLY, scopes::CALENDAR_READONLY],
            ),
            &[],
            Some(&id),
        )
        .await
        .unwrap();
        assert_eq!(id3, id);
        assert_eq!(
            crate::db::gmail::list_mails(&g.pool).await.unwrap().len(),
            1
        );
    }

    #[tokio::test]
    async fn signing_out_one_account_leaves_the_others_token_rows_and_choices() {
        let (_d, g) = google().await;
        let a1 = finish_sign_in_logic(
            &g,
            grant(
                "one@corp.example",
                Some("rt1"),
                &[
                    "openid",
                    scopes::GMAIL_READONLY,
                    scopes::CALENDAR_READONLY,
                    scopes::DRIVE_READONLY,
                ],
            ),
            &[
                ModuleId::Gmail,
                ModuleId::GoogleCalendar,
                ModuleId::GoogleDrive,
            ],
            None,
        )
        .await
        .unwrap();
        let a2 = finish_sign_in_logic(
            &g,
            grant(
                "two@gmail.example",
                Some("rt2"),
                &[
                    "openid",
                    scopes::GMAIL_READONLY,
                    scopes::CALENDAR_READONLY,
                    scopes::DRIVE_READONLY,
                ],
            ),
            &[
                ModuleId::Gmail,
                ModuleId::GoogleCalendar,
                ModuleId::GoogleDrive,
            ],
            None,
        )
        .await
        .unwrap();

        // Populate calendars, events, mail and Drive sources for both accounts.
        let cal = |id: &str| ParsedCalendar {
            id: id.into(),
            name: id.into(),
            color: None,
            primary: true,
            access_role: None,
        };
        let ev = |id: &str| ParsedEvent {
            id: id.into(),
            title: id.into(),
            description: None,
            location: None,
            html_link: None,
            meet_link: None,
            all_day: true,
            start_at: "2026-12-10".into(),
            end_at: "2026-12-11".into(),
            start_day: "2026-12-10".into(),
            end_day: "2026-12-10".into(),
            attendee_count: 0,
        };
        for aid in [&a1, &a2] {
            gdb::upsert_calendars(&g.pool, aid, &[cal("shared")])
                .await
                .unwrap();
            gdb::replace_events(&g.pool, aid, "shared", &[ev("e1")], Some("tok"), "n")
                .await
                .unwrap();
            crate::db::gmail::replace_all(
                &g.pool,
                aid,
                &[crate::google::gmail::ParsedMail {
                    id: "m1".into(),
                    thread_id: "t1".into(),
                    from_name: None,
                    from_addr: None,
                    subject: format!("mail for {aid}"),
                    snippet: String::new(),
                    date_ms: 100,
                    category: "primary".into(),
                    important: false,
                    starred: false,
                    unread: true,
                    in_inbox: true,
                    ..Default::default()
                }],
                Some("h"),
                "n",
            )
            .await
            .unwrap();
        }
        crate::db::docs::insert_gdrive_docs_source(&g.pool, "Work Docs", "folder/F1", &a1, "n")
            .await
            .unwrap();
        crate::db::docs::insert_gdrive_docs_source(&g.pool, "Home Docs", "folder/F2", &a2, "n")
            .await
            .unwrap();
        let doc = |p: &str| crate::db::docs::DocFile {
            path: p.into(),
            name: p.into(),
            kind: "blob".into(),
            parent_path: "".into(),
            sha: "s".into(),
            content: Some("hi".into()),
        };
        crate::db::docs::replace_docs(&g.pool, "gdrive:folder/F1", &[doc("d1")], "n", None, false)
            .await
            .unwrap();
        crate::db::docs::replace_docs(&g.pool, "gdrive:folder/F2", &[doc("d2")], "n", None, false)
            .await
            .unwrap();

        clear_one_account_logic(&g, &a1).await.unwrap();

        // Account 1 is completely gone.
        assert_eq!(g.creds.refresh_token(&a1).unwrap(), None);
        assert!(gdb::load_account(&g.pool, &a1).await.unwrap().is_none());
        assert!(crate::db::docs::list_docs(&g.pool, "gdrive:folder/F1")
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            crate::db::docs::load_docs_source(&g.pool, "gdrive:folder/F1")
                .await
                .unwrap()
                .unwrap()
                .account_id,
            None
        );

        // Account 2's token, calendar choice, event, mail and Drive cache are untouched.
        assert_eq!(g.creds.refresh_token(&a2).unwrap().as_deref(), Some("rt2"));
        let remaining_cals = gdb::list_calendars(&g.pool).await.unwrap();
        assert_eq!(remaining_cals.len(), 1);
        assert_eq!(remaining_cals[0].account_id, a2);
        assert!(remaining_cals[0].selected);
        let remaining_events = gdb::list_events(&g.pool, "2026-12-01", "2026-12-31")
            .await
            .unwrap();
        assert_eq!(remaining_events.len(), 1);
        assert_eq!(remaining_events[0].account_id, a2);
        let remaining_mail = crate::db::gmail::list_mails(&g.pool).await.unwrap();
        assert_eq!(remaining_mail.len(), 1);
        assert_eq!(remaining_mail[0].account_id, a2);
        assert_eq!(
            crate::db::docs::list_docs(&g.pool, "gdrive:folder/F2")
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            crate::db::docs::load_docs_source(&g.pool, "gdrive:folder/F2")
                .await
                .unwrap()
                .unwrap()
                .account_id
                .as_deref(),
            Some(a2.as_str())
        );
    }

    #[tokio::test]
    async fn sign_out_reports_keychain_delete_failure_without_removing_account() {
        #[derive(Default)]
        struct FailDeleteStore {
            inner: crate::secrets::fake::FakeSecretStore,
        }
        impl SecretStore for FailDeleteStore {
            fn get(&self, a: &str) -> Result<Option<String>, SecretError> {
                self.inner.get(a)
            }
            fn set(&self, a: &str, s: &str) -> Result<(), SecretError> {
                self.inner.set(a, s)
            }
            fn delete(&self, _a: &str) -> Result<(), SecretError> {
                Err(SecretError::Backend)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        let creds = Arc::new(crate::google::KeychainGoogleCredentials::new(Arc::new(
            FailDeleteStore::default(),
        )));
        let g = GoogleState::new(creds, GoogleApi::new().unwrap(), pool);
        let a1 = finish_sign_in_logic(
            &g,
            grant("one@corp.example", Some("rt1"), &["openid"]),
            &[ModuleId::Gmail],
            None,
        )
        .await
        .unwrap();
        let err = clear_one_account_logic(&g, &a1).await;
        assert!(matches!(err, Err(CmdError::SecretStore)));
        // Account row stays so the user can retry.
        assert!(gdb::load_account(&g.pool, &a1).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn moving_chat_or_tasks_to_another_account_wipes_old_cache_and_bumps_generation() {
        let (_d, g) = google().await;
        let a1 = finish_sign_in_logic(
            &g,
            grant("one@corp.example", Some("rt1"), &["openid"]),
            &[ModuleId::GoogleChat, ModuleId::GoogleTasks],
            None,
        )
        .await
        .unwrap();
        let a2 = finish_sign_in_logic(
            &g,
            grant("two@corp.example", Some("rt2"), &["openid"]),
            &[ModuleId::Gmail],
            None,
        )
        .await
        .unwrap();

        // Populate Chat and Tasks caches for a1.
        crate::db::google_chat::replace_catchup(
            &g.pool,
            &a1,
            &[crate::db::google_chat::SpaceInsert {
                id: "S1".into(),
                kind: "dm".into(),
                name: Some("Grace".into()),
                unread_count: 1,
                has_mention: false,
                latest_at: Some("2026-12-10T00:00:00Z".into()),
                latest_message_id: Some("m1".into()),
                latest_snippet: Some("hi".into()),
            }],
            &[],
            &[],
            Some("users/1"),
            "n",
        )
        .await
        .unwrap();
        crate::db::google_tasks::upsert_lists(
            &g.pool,
            &[crate::google::tasks::ParsedList {
                id: "L1".into(),
                title: "Work".into(),
            }],
        )
        .await
        .unwrap();

        let chat_gen0 = g.chat_generation.load(Ordering::SeqCst);
        set_account_service_logic(&g, &a2, ModuleId::GoogleChat, true)
            .await
            .unwrap();
        assert!(g.chat_generation.load(Ordering::SeqCst) > chat_gen0);
        assert!(crate::db::google_chat::list_conversations(&g.pool)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            gdb::accounts_for_service(&g.pool, ModuleId::GoogleChat)
                .await
                .unwrap()
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            [a2.as_str()]
        );

        let tasks_gen0 = g.tasks_generation.load(Ordering::SeqCst);
        set_account_service_logic(&g, &a2, ModuleId::GoogleTasks, true)
            .await
            .unwrap();
        assert!(g.tasks_generation.load(Ordering::SeqCst) > tasks_gen0);
        assert!(crate::db::google_tasks::list_options(&g.pool)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            gdb::accounts_for_service(&g.pool, ModuleId::GoogleTasks)
                .await
                .unwrap()
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            [a2.as_str()]
        );
    }

    #[tokio::test]
    async fn disabling_classroom_just_unassigns_it() {
        let (_d, g) = google().await;
        let a1 = finish_sign_in_logic(
            &g,
            grant("one@corp.example", Some("rt1"), &["openid"]),
            &[ModuleId::GoogleClassroom],
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            gdb::accounts_for_service(&g.pool, ModuleId::GoogleClassroom)
                .await
                .unwrap()
                .len(),
            1
        );
        set_account_service_logic(&g, &a1, ModuleId::GoogleClassroom, false)
            .await
            .unwrap();
        assert!(
            gdb::accounts_for_service(&g.pool, ModuleId::GoogleClassroom)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn client_config_validates_and_a_new_client_id_signs_all_accounts_out() {
        let (_d, g) = google().await;
        assert!(matches!(
            set_client_logic(&g, "nope".into(), Some("s".into())).await,
            Err(CmdError::GoogleInvalidConfig)
        ));
        assert!(matches!(
            set_client_logic(&g, CID.into(), None).await,
            Err(CmdError::GoogleInvalidConfig)
        ));
        set_client_logic(&g, CID.into(), Some("secret".into()))
            .await
            .unwrap();
        let a1 = finish_sign_in_logic(
            &g,
            grant("one@corp.example", Some("rt1"), &["openid"]),
            &[ModuleId::Gmail],
            None,
        )
        .await
        .unwrap();
        // Same id, no new secret: keeps the account and secret.
        set_client_logic(&g, CID.into(), None).await.unwrap();
        assert!(g.creds.refresh_token(&a1).unwrap().is_some());
        // Different client ID signs out all accounts.
        set_client_logic(&g, "999-zzz.apps.googleusercontent.com".into(), None)
            .await
            .unwrap();
        assert_eq!(g.creds.refresh_token(&a1).unwrap(), None);
        assert_eq!(g.creds.client_secret().unwrap().as_deref(), Some("secret"));
        assert!(gdb::list_accounts(&g.pool).await.unwrap().is_empty());
    }

    fn now() -> OffsetDateTime {
        calendar::parse_instant("2026-12-06T00:00:00Z").unwrap()
    }

    fn cals() -> Vec<ParsedCalendar> {
        vec![ParsedCalendar {
            id: "me".into(),
            name: "me".into(),
            color: None,
            primary: true,
            access_role: None,
        }]
    }

    fn page(items: Vec<serde_json::Value>, token: &str) -> Paged {
        Paged {
            items,
            next_sync_token: Some(token.into()),
            truncated: false,
        }
    }

    fn timed(id: &str, start: &str, end: &str) -> serde_json::Value {
        json!({"id":id,"summary":id,"start":{"dateTime":start},"end":{"dateTime":end}})
    }

    #[tokio::test]
    async fn a_failing_calendar_account_does_not_stop_or_wipe_the_other() {
        let (_d, g) = google().await;
        let a1 = finish_sign_in_logic(
            &g,
            grant(
                "fail@corp.example",
                Some("rt1"),
                &["openid", scopes::CALENDAR_READONLY],
            ),
            &[ModuleId::GoogleCalendar],
            None,
        )
        .await
        .unwrap();
        let a2 = finish_sign_in_logic(
            &g,
            grant(
                "good@gmail.example",
                Some("rt2"),
                &["openid", scopes::CALENDAR_READONLY],
            ),
            &[ModuleId::GoogleCalendar],
            None,
        )
        .await
        .unwrap();

        // Pre-populate a1 with a cached event to verify a failure doesn't wipe it.
        gdb::upsert_calendars(&g.pool, &a1, &cals()).await.unwrap();
        gdb::replace_events(
            &g.pool,
            &a1,
            "me",
            &[ParsedEvent {
                id: "cached".into(),
                title: "Cached".into(),
                description: None,
                location: None,
                html_link: None,
                meet_link: None,
                all_day: true,
                start_at: "2026-12-07".into(),
                end_at: "2026-12-08".into(),
                start_day: "2026-12-07".into(),
                end_day: "2026-12-07".into(),
                attendee_count: 0,
            }],
            None,
            "n",
        )
        .await
        .unwrap();

        let summary = sync_all_calendars_logic(
            &g.pool,
            &g.calendar_generation,
            now(),
            |aid| {
                let fail = aid == a1;
                async move {
                    if fail {
                        Err(GoogleError::Auth)
                    } else {
                        Ok(cals())
                    }
                }
            },
            |_aid, _cal, _req| async move {
                Ok(page(
                    vec![timed(
                        "fresh",
                        "2026-12-07T04:00:00Z",
                        "2026-12-07T05:00:00Z",
                    )],
                    "t1",
                ))
            },
        )
        .await
        .unwrap();

        assert_eq!(summary.accounts.len(), 2);
        assert!(!summary.accounts[0].ok);
        assert_eq!(summary.accounts[0].error, Some(SyncErrorKind::Auth));
        assert_eq!(
            summary.accounts[0].email.as_deref(),
            Some("fail@corp.example")
        );
        assert!(summary.accounts[1].ok);
        assert_eq!(
            summary.accounts[1].email.as_deref(),
            Some("good@gmail.example")
        );

        let events = gdb::list_events(&g.pool, "2026-12-01", "2026-12-31")
            .await
            .unwrap();
        assert_eq!(events.len(), 2);
        assert!(events
            .iter()
            .any(|e| e.account_id == a1 && e.id == "cached"));
        assert!(events.iter().any(|e| e.account_id == a2 && e.id == "fresh"));
    }

    #[tokio::test]
    async fn first_sync_reads_the_window_then_incremental_applies_changes_and_410_resyncs() {
        let (_d, g) = google().await;
        gdb::upsert_account(&g.pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let calls: Mutex<Vec<SyncRequest>> = Mutex::new(Vec::new());
        let run = |responses: Vec<Result<Paged, GoogleError>>| {
            let responses = Mutex::new(responses.into_iter());
            let calls = &calls;
            let pool = g.pool.clone();
            let gen = &g.calendar_generation;
            async move {
                sync_calendar_account_logic(
                    &pool,
                    "a1",
                    gen,
                    now(),
                    || async { Ok(cals()) },
                    |_, req| {
                        calls.lock().unwrap().push(req);
                        let next = responses.lock().unwrap().next().unwrap();
                        async move { next }
                    },
                )
                .await
            }
        };

        let first = run(vec![Ok(page(
            vec![
                timed("a", "2026-12-07T04:00:00Z", "2026-12-07T05:00:00Z"),
                timed("b", "2026-12-08T04:00:00Z", "2026-12-08T05:00:00Z"),
            ],
            "t1",
        ))])
        .await
        .unwrap();
        assert_eq!(first, (1, 2));
        assert!(matches!(calls.lock().unwrap()[0], SyncRequest::Full { .. }));
        assert_eq!(
            gdb::list_events(&g.pool, "2026-12-01", "2026-12-31")
                .await
                .unwrap()
                .len(),
            2
        );

        calls.lock().unwrap().clear();
        run(vec![Ok(page(
            vec![
                json!({"id":"b","status":"cancelled"}),
                timed("a", "2026-12-07T06:00:00Z", "2026-12-07T07:00:00Z"),
            ],
            "t2",
        ))])
        .await
        .unwrap();
        assert_eq!(
            calls.lock().unwrap()[0],
            SyncRequest::Incremental {
                sync_token: "t1".into()
            }
        );

        calls.lock().unwrap().clear();
        run(vec![
            Err(GoogleError::Gone),
            Ok(page(
                vec![timed("c", "2026-12-09T04:00:00Z", "2026-12-09T05:00:00Z")],
                "t3",
            )),
        ])
        .await
        .unwrap();
        let rows = gdb::list_events(&g.pool, "2026-12-01", "2026-12-31")
            .await
            .unwrap();
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["c"]
        );
    }

    #[test]
    fn day_arguments_are_validated() {
        assert!(valid_day("2026-12-06"));
        assert!(!valid_day("2026-13-06") && !valid_day("12/06/2026") && !valid_day(""));
    }
}
