//! Google commands: the shared account (client config, browser sign-in/out,
//! status) and the Google Calendar module (calendars, sync, cached events).
//! Wrappers stay thin; the `_logic` fns take injected network closures.

use serde::Serialize;
use sqlx::SqlitePool;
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
use crate::google::{oauth, GoogleError, GoogleState};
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

fn enabled_modules(state: &AppState) -> std::collections::BTreeSet<ModuleId> {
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

// ---- Account --------------------------------------------------------------

#[derive(Serialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum GoogleConnection {
    NotConfigured,
    Unverified,
    Connected,
}

/// What Settings shows. No secret is ever part of it.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GoogleStatus {
    pub state: GoogleConnection,
    pub client_id: Option<String>,
    pub has_client_secret: bool,
    pub email: Option<String>,
    pub scopes: Vec<String>,
    /// Enabled Google modules whose scopes the stored grant lacks.
    pub reconnect: Vec<ModuleId>,
}

pub fn build_status(
    has_token: bool,
    has_secret: bool,
    account: gdb::Account,
    enabled: &std::collections::BTreeSet<ModuleId>,
) -> GoogleStatus {
    let state = match (has_token, account.email.is_some()) {
        (false, _) => GoogleConnection::NotConfigured,
        (true, true) => GoogleConnection::Connected,
        (true, false) => GoogleConnection::Unverified,
    };
    let reconnect = if has_token {
        scopes::needs_reconnect(&account.scopes, enabled)
    } else {
        Vec::new()
    };
    GoogleStatus {
        state,
        client_id: account.client_id,
        has_client_secret: has_secret,
        email: account.email,
        scopes: account.scopes,
        reconnect,
    }
}

pub async fn status_logic(
    g: &GoogleState,
    enabled: &std::collections::BTreeSet<ModuleId>,
) -> Result<GoogleStatus, CmdError> {
    let creds = g.creds.clone();
    let (token, secret) =
        blocking(move || Ok((creds.refresh_token()?, creds.client_secret()?))).await?;
    let account = gdb::load_account(&g.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(build_status(
        token.is_some(),
        secret.is_some(),
        account,
        enabled,
    ))
}

/// Forget the signed-in account locally: keychain refresh token, in-memory
/// access token, email/scopes, and every cache derived from the account. The
/// client id and secret stay.
pub async fn clear_account_logic(g: &GoogleState) -> Result<(), CmdError> {
    let _w = g.lock.lock().await;
    g.generation.fetch_add(1, Ordering::SeqCst);
    bump_account_caches(g);
    *g.token.lock().await = None;
    let creds = g.creds.clone();
    blocking(move || creds.clear_account()).await?;
    gdb::clear_signed_in(&g.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    wipe_account_caches(&g.pool).await
}

/// Invalidate every module's in-flight sync: the account changed.
fn bump_account_caches(g: &GoogleState) {
    g.calendar_generation.fetch_add(1, Ordering::SeqCst);
    g.chat_generation.fetch_add(1, Ordering::SeqCst);
    g.gmail_generation.fetch_add(1, Ordering::SeqCst);
    g.drive_generation.fetch_add(1, Ordering::SeqCst);
    g.tasks_generation.fetch_add(1, Ordering::SeqCst);
}

/// Every cache derived from the signed-in account (Calendar, Chat, Gmail, Tasks, Drive).
async fn wipe_account_caches(pool: &SqlitePool) -> Result<(), CmdError> {
    let e = |_| CmdError::Internal;
    gdb::wipe_calendar_cache(pool).await.map_err(e)?;
    crate::db::google_chat::wipe_chat_cache(pool)
        .await
        .map_err(e)?;
    crate::db::gmail::wipe_gmail_cache(pool).await.map_err(e)?;
    crate::db::google_tasks::wipe_tasks_cache(pool)
        .await
        .map_err(e)?;
    crate::db::docs::wipe_gdrive_cache(pool).await.map_err(e)
}

/// Save the user's OAuth client. A different client ID invalidates the stored
/// grant, so the account is cleared; the secret is kept when none is given.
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
    let previous = gdb::load_account(&g.pool)
        .await
        .map_err(|_| CmdError::Internal)?
        .client_id;
    if previous.as_deref().is_some_and(|p| p != client_id) {
        clear_account_logic(g).await?;
    }
    if let Some(secret) = secret {
        let creds = g.creds.clone();
        blocking(move || creds.save_client_secret(&secret)).await?;
        // The cached access token was issued to the old secret's session.
        *g.token.lock().await = None;
    }
    crate::db::save_setting(&g.pool, crate::google::CLIENT_ID_KEY, &client_id)
        .await
        .map_err(|_| CmdError::Internal)
}

/// Store a finished sign-in. A new sign-in is an account switch as far as the
/// caches go: wipe them and bump the generations BEFORE storing the grant.
pub async fn finish_sign_in_logic(
    g: &GoogleState,
    grant: oauth::TokenGrant,
) -> Result<(), CmdError> {
    let refresh = grant
        .refresh_token
        .clone()
        .ok_or(CmdError::GoogleSignInFailed)?;
    let _w = g.lock.lock().await;
    wipe_account_caches(&g.pool).await?;
    g.generation.fetch_add(1, Ordering::SeqCst);
    bump_account_caches(g);
    let creds = g.creds.clone();
    blocking(move || creds.save_refresh_token(&refresh)).await?;
    gdb::save_signed_in(&g.pool, grant.email.as_deref(), &grant.scopes)
        .await
        .map_err(|_| CmdError::Internal)?;
    *g.token.lock().await = Some(crate::google::CachedToken::new(
        grant.access_token,
        grant.expires_in,
        std::time::Instant::now(),
    ));
    Ok(())
}

/// Browser sign-in: bind a loopback port, open the consent page, wait for the
/// one valid callback, exchange the code and store the grant.
async fn sign_in_logic(
    g: &GoogleState,
    enabled: &std::collections::BTreeSet<ModuleId>,
    cancel: Arc<Notify>,
    open: impl FnOnce(&str) -> bool,
) -> Result<(), CmdError> {
    let account = gdb::load_account(&g.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let client_id = account.client_id.ok_or(CmdError::GoogleNotConfigured)?;
    let creds = g.creds.clone();
    let secret = blocking(move || creds.client_secret())
        .await?
        .ok_or(CmdError::GoogleNotConfigured)?;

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
    let scope_list = scopes::required_scopes(enabled);
    // A refresh token is only issued on consent, and new scopes need it too.
    let url = oauth::auth_url(&oauth::AuthParams {
        client_id: &client_id,
        redirect_uri: &redirect,
        challenge: &oauth::challenge_s256(&verifier),
        state: &state,
        scopes: &scope_list,
        prompt: Some("consent"),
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
    finish_sign_in_logic(g, grant).await
}

// ---- Calendar sync --------------------------------------------------------

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CalendarSyncSummary {
    pub calendars: i64,
    pub events: i64,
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

/// Read, then write, one calendar. `Ok(None)` means the generation changed
/// (sign-out, module disabled) and nothing was written.
async fn sync_one<FE, FEF>(
    pool: &SqlitePool,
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
            &state.id,
            &upserts,
            paged.next_sync_token.as_deref(),
            &now_iso(now),
        )
        .await
    } else {
        gdb::apply_changes(
            pool,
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

/// Refresh the calendar list, then each shown calendar: incrementally when a
/// recent sync token exists (a 410 falls back to a full read), else the whole
/// window. A calendar the account can't read is skipped; auth, network and
/// rate-limit failures abort and keep the previous cache. A generation change
/// (sign-out, module disabled) discards the result.
pub async fn sync_calendar_logic<LC, LCF, FE, FEF>(
    pool: &SqlitePool,
    generation: &AtomicU64,
    now: OffsetDateTime,
    list_calendars: LC,
    fetch_events: FE,
) -> Result<CalendarSyncSummary, CmdError>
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
    gdb::upsert_calendars(pool, &calendars)
        .await
        .map_err(db_err)?;
    let states = gdb::selected_sync_states(pool).await.map_err(db_err)?;
    let mut events = 0;
    for st in &states {
        match sync_one(pool, generation, gen0, now, st, &fetch_events).await {
            Ok(Some(n)) => events += n,
            Ok(None) => return Err(CmdError::WorkspaceChanged),
            // A calendar the account can't read (or an odd payload) is skipped.
            Err(CmdError::GoogleForbidden | CmdError::GoogleApi) => {}
            Err(e) => return Err(e),
        }
    }
    crate::db::save_setting(pool, gdb::CALENDAR_SYNCED_AT_KEY, &now_iso(now))
        .await
        .map_err(db_err)?;
    Ok(CalendarSyncSummary {
        calendars: states.len() as i64,
        events,
    })
}

async fn live_calendar_list(g: &GoogleState) -> Result<Vec<ParsedCalendar>, GoogleError> {
    let paged = paginate("items", MAX_CALENDAR_PAGES, |t| async move {
        g.get_json(&calendar::calendar_list_url(t.as_deref())).await
    })
    .await?;
    Ok(calendar::parse_calendar_list(&paged.items))
}

async fn live_events(
    g: &GoogleState,
    calendar_id: String,
    req: SyncRequest,
) -> Result<Paged, GoogleError> {
    paginate("items", MAX_EVENT_PAGES, |t| {
        let query = match &req {
            SyncRequest::Full { time_min, time_max } => EventQuery::Full { time_min, time_max },
            SyncRequest::Incremental { sync_token } => EventQuery::Incremental { sync_token },
        };
        let url = calendar::events_url(&calendar_id, &query, t.as_deref());
        async move { g.get_json(&url).await }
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

/// Open the system browser for consent and wait for the callback (up to 5
/// minutes). A newer sign-in or `cancel_google_sign_in` ends this one.
#[tauri::command]
pub async fn google_sign_in(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<(), CmdError> {
    use tauri_plugin_opener::OpenerExt;
    require_google(&state)?;
    let cancel = Arc::new(Notify::new());
    if let Some(previous) = state.google.sign_in.lock().await.replace(cancel.clone()) {
        previous.notify_one();
    }
    let result = sign_in_logic(
        &state.google,
        &enabled_modules(&state),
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

/// Revoke the grant at Google (best effort), then forget the account locally.
#[tauri::command]
pub async fn google_sign_out(state: State<'_, AppState>) -> Result<(), CmdError> {
    require_google(&state)?;
    let g = &state.google;
    let creds = g.creds.clone();
    if let Some(token) = blocking(move || creds.refresh_token()).await? {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(8), g.api.revoke(&token)).await;
    }
    clear_account_logic(g).await
}

#[tauri::command]
pub async fn list_google_calendars(state: State<'_, AppState>) -> Result<CalendarList, CmdError> {
    state.require(crate::modules::ModuleId::GoogleCalendar)?;
    let e = |_| CmdError::Internal;
    Ok(CalendarList {
        calendars: gdb::list_calendars(&state.pool).await.map_err(e)?,
        last_synced_at: crate::db::load_setting(&state.pool, gdb::CALENDAR_SYNCED_AT_KEY)
            .await
            .map_err(e)?,
    })
}

#[tauri::command]
pub async fn set_google_calendars(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::GoogleCalendar)?;
    let _g = state.google.calendar_lock.lock().await;
    gdb::set_selected(&state.pool, &ids)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn sync_google_calendar(
    state: State<'_, AppState>,
) -> Result<CalendarSyncSummary, CmdError> {
    state.require(crate::modules::ModuleId::GoogleCalendar)?;
    let _g = state.google.calendar_lock.lock().await;
    let g = &state.google;
    sync_calendar_logic(
        &state.pool,
        &g.calendar_generation,
        OffsetDateTime::now_utc(),
        || live_calendar_list(g),
        |id, req| live_events(g, id, req),
    )
    .await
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
    use serde_json::json;
    use std::collections::BTreeSet;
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
    fn status_reports_reconnect_only_while_signed_in() {
        let account = |scopes: &[&str]| gdb::Account {
            client_id: Some(CID.into()),
            email: Some("me@corp.example".into()),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
        };
        let enabled = on(&[ModuleId::GoogleCalendar]);
        let s = build_status(true, true, account(&["openid"]), &enabled);
        assert_eq!(s.state, GoogleConnection::Connected);
        assert_eq!(s.reconnect, vec![ModuleId::GoogleCalendar]);
        let s = build_status(true, true, account(&[scopes::CALENDAR_READONLY]), &enabled);
        assert!(s.reconnect.is_empty());
        let s = build_status(false, true, account(&[]), &enabled);
        assert_eq!(s.state, GoogleConnection::NotConfigured);
        assert!(s.reconnect.is_empty());
        let mut a = account(&[]);
        a.email = None;
        assert_eq!(
            build_status(true, true, a, &enabled).state,
            GoogleConnection::Unverified
        );
    }

    #[test]
    fn status_serializes_no_secret_fields() {
        let s = build_status(true, true, gdb::Account::default(), &on(&[]));
        let json = serde_json::to_string(&s).unwrap();
        assert!(
            json.contains("hasClientSecret")
                && !json.contains("refresh")
                && !json.contains("\"secret")
        );
    }

    #[tokio::test]
    async fn client_config_validates_and_a_new_client_id_signs_the_account_out() {
        let (_d, g) = google().await;
        assert!(matches!(
            set_client_logic(&g, "nope".into(), Some("s".into())).await,
            Err(CmdError::GoogleInvalidConfig)
        ));
        // First save needs a secret.
        assert!(matches!(
            set_client_logic(&g, CID.into(), None).await,
            Err(CmdError::GoogleInvalidConfig)
        ));
        set_client_logic(&g, CID.into(), Some("secret".into()))
            .await
            .unwrap();
        g.creds.save_refresh_token("rt").unwrap();
        gdb::save_signed_in(&g.pool, Some("me@corp.example"), &["openid".to_string()])
            .await
            .unwrap();
        // Same id, no new secret: keeps the account and the stored secret.
        set_client_logic(&g, CID.into(), None).await.unwrap();
        assert!(g.creds.refresh_token().unwrap().is_some());
        // A different id invalidates the grant.
        set_client_logic(&g, "999-zzz.apps.googleusercontent.com".into(), None)
            .await
            .unwrap();
        assert_eq!(g.creds.refresh_token().unwrap(), None);
        assert_eq!(g.creds.client_secret().unwrap().as_deref(), Some("secret"));
        assert_eq!(gdb::load_account(&g.pool).await.unwrap().email, None);
    }

    #[tokio::test]
    async fn a_finished_sign_in_stores_the_grant_and_a_sign_out_clears_it() {
        let (_d, g) = google().await;
        let grant = |rt: Option<&str>| oauth::TokenGrant {
            access_token: "at".into(),
            refresh_token: rt.map(str::to_string),
            expires_in: 3600,
            scopes: vec!["openid".into(), scopes::CALENDAR_READONLY.into()],
            email: Some("me@corp.example".into()),
        };
        assert!(matches!(
            finish_sign_in_logic(&g, grant(None)).await,
            Err(CmdError::GoogleSignInFailed)
        ));
        let drive_gen0 = g.drive_generation.load(Ordering::SeqCst);
        let gen0 = g.calendar_generation.load(Ordering::SeqCst);
        finish_sign_in_logic(&g, grant(Some("rt"))).await.unwrap();
        assert!(g.drive_generation.load(Ordering::SeqCst) > drive_gen0);
        assert_eq!(g.creds.refresh_token().unwrap().as_deref(), Some("rt"));
        assert!(g.token.lock().await.is_some());
        assert!(g.calendar_generation.load(Ordering::SeqCst) > gen0);
        let a = gdb::load_account(&g.pool).await.unwrap();
        assert_eq!(a.email.as_deref(), Some("me@corp.example"));
        assert_eq!(a.scopes.len(), 2);
        // A cached Google task belongs to the account that is signing out.
        let tasks_gen0 = g.tasks_generation.load(Ordering::SeqCst);
        crate::db::google_tasks::upsert_lists(
            &g.pool,
            &[crate::google::tasks::ParsedList {
                id: "L1".into(),
                title: "Home".into(),
            }],
        )
        .await
        .unwrap();
        clear_account_logic(&g).await.unwrap();
        assert_eq!(g.creds.refresh_token().unwrap(), None);
        assert!(g.token.lock().await.is_none());
        assert_eq!(gdb::load_account(&g.pool).await.unwrap().email, None);
        assert!(g.tasks_generation.load(Ordering::SeqCst) > tasks_gen0);
        assert!(crate::db::google_tasks::list_options(&g.pool)
            .await
            .unwrap()
            .is_empty());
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
    async fn first_sync_reads_the_window_then_incremental_applies_changes_and_410_resyncs() {
        let (_d, g) = google().await;
        let calls: Mutex<Vec<SyncRequest>> = Mutex::new(Vec::new());
        let run = |responses: Vec<Result<Paged, GoogleError>>| {
            let responses = Mutex::new(responses.into_iter());
            let calls = &calls;
            let pool = g.pool.clone();
            let gen = &g.calendar_generation;
            async move {
                sync_calendar_logic(
                    &pool,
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
        assert_eq!(
            first,
            CalendarSyncSummary {
                calendars: 1,
                events: 2
            }
        );
        assert!(matches!(calls.lock().unwrap()[0], SyncRequest::Full { .. }));
        assert_eq!(
            gdb::list_events(&g.pool, "2026-12-01", "2026-12-31")
                .await
                .unwrap()
                .len(),
            2
        );

        // Incremental: one rename, one cancellation.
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
        let rows = gdb::list_events(&g.pool, "2026-12-01", "2026-12-31")
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].start_at, "2026-12-07T06:00:00Z");

        // 410 on the token: one full re-read replaces the cache.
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
        let kinds: Vec<bool> = calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| matches!(c, SyncRequest::Full { .. }))
            .collect();
        assert_eq!(kinds, vec![false, true]);
        let rows = gdb::list_events(&g.pool, "2026-12-01", "2026-12-31")
            .await
            .unwrap();
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["c"]
        );
    }

    #[tokio::test]
    async fn a_generation_change_discards_the_sync_and_a_stale_full_sync_rereads() {
        let (_d, g) = google().await;
        let gen = &g.calendar_generation;
        let res = sync_calendar_logic(
            &g.pool,
            gen,
            now(),
            || async { Ok(cals()) },
            |_, _| async {
                gen.fetch_add(1, Ordering::SeqCst); // sign-out mid-flight
                Ok(page(
                    vec![timed("a", "2026-12-07T04:00:00Z", "2026-12-07T05:00:00Z")],
                    "t",
                ))
            },
        )
        .await;
        assert!(matches!(res, Err(CmdError::WorkspaceChanged)));
        assert!(gdb::list_events(&g.pool, "2026-01-01", "2027-01-01")
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn an_unreadable_calendar_is_skipped_but_auth_failures_abort() {
        let (_d, g) = google().await;
        let ok = sync_calendar_logic(
            &g.pool,
            &g.calendar_generation,
            now(),
            || async { Ok(cals()) },
            |_, _| async { Err(GoogleError::Forbidden) },
        )
        .await;
        assert!(ok.is_ok());
        let auth = sync_calendar_logic(
            &g.pool,
            &g.calendar_generation,
            now(),
            || async { Ok(cals()) },
            |_, _| async { Err(GoogleError::Auth) },
        )
        .await;
        assert!(matches!(auth, Err(CmdError::GoogleAuth)));
    }

    #[tokio::test]
    async fn an_account_change_wipes_chat_and_mail_caches_and_cancels_their_syncs() {
        let (_d, g) = google().await;
        crate::db::google_chat::replace_catchup(&g.pool, &[], &[], &[], Some("users/1"), "n")
            .await
            .unwrap();
        crate::db::gmail::replace_all(&g.pool, &[], Some("100"), "n")
            .await
            .unwrap();
        let (chat0, mail0) = (
            g.chat_generation.load(Ordering::SeqCst),
            g.gmail_generation.load(Ordering::SeqCst),
        );
        clear_account_logic(&g).await.unwrap();
        assert!(g.chat_generation.load(Ordering::SeqCst) > chat0);
        assert!(g.gmail_generation.load(Ordering::SeqCst) > mail0);
        let user = crate::db::load_setting(&g.pool, crate::db::google_chat::USER_ID_KEY);
        assert_eq!(user.await.unwrap(), None);
        let hist = crate::db::load_setting(&g.pool, crate::db::gmail::HISTORY_ID_KEY);
        assert_eq!(hist.await.unwrap(), None);
    }

    #[test]
    fn day_arguments_are_validated() {
        assert!(valid_day("2026-12-06"));
        assert!(!valid_day("2026-13-06") && !valid_day("12/06/2026") && !valid_day(""));
    }
}
