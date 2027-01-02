//! Jira Cloud tracker commands. Read-only: Astryn lists and shows tickets and
//! never writes to Jira. Payload shapes are the tracker-neutral ones the
//! Issues and Calendar screens already read.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;
use tauri::State;

use super::{now_epoch, AppState, CmdError, Me};
use crate::db::issues::{CalendarIssue, FilterOptions, IssueListItem};
use crate::db::jira::{self as jdb, Filters, JiraDetail, StatusOption, UserOption};
use crate::jira::issues::{
    build_jql, build_status_rows, field_list, find_sprint_field, parse_board_columns,
    parse_comments, parse_first_board_id, parse_issue, parse_myself, parse_project_page,
    parse_project_statuses, parse_search_page, search_body, since_bound, valid_project_key,
    JiraProject, StatusRow, COMMENT_LIMIT, MAX_PAGES, PROJECT_MAX_PAGES,
};
use crate::jira::{
    basic_authorization, normalize_site, valid_credentials, JiraConn, JiraCredentialProvider,
    JiraError, JiraRequest,
};
use crate::linear::sync::{SyncMode, SyncResult};
use crate::secrets::SecretStore;

pub const JIRA_TOKEN_ACCOUNT: &str = "jira_api_token";
const SPRINT_FIELD_KEY: &str = "jira_sprint_field";
/// Picked projects are capped so one JQL stays small.
const MAX_PROJECTS: usize = 50;
/// Board layouts change rarely; a poll refreshes them at most this often (seconds).
const COLUMNS_MAX_AGE: u64 = 3600;

impl From<JiraError> for CmdError {
    fn from(e: JiraError) -> Self {
        match e {
            JiraError::Network | JiraError::Server => CmdError::Network,
            JiraError::RateLimited(_) => CmdError::RateLimited,
            JiraError::Auth => CmdError::JiraAuth,
            JiraError::Forbidden => CmdError::JiraForbidden,
            JiraError::BadRequest | JiraError::NotFound | JiraError::Api | JiraError::Malformed => {
                CmdError::JiraApi
            }
        }
    }
}

/// Arm the backoff window on a 429 (Retry-After when sent, else 60 s).
pub(crate) fn arm_rate_limit(retry_after: Option<u64>, rate_limited_until: &AtomicU64) {
    rate_limited_until.store(now_epoch() + retry_after.unwrap_or(60), Ordering::SeqCst);
}

/// Arm the backoff window on a 429 (Retry-After when sent, else 60 s), then map the error.
fn arm(e: JiraError, rate_limited_until: &AtomicU64) -> CmdError {
    if let JiraError::RateLimited(secs) = e {
        arm_rate_limit(secs, rate_limited_until);
    }
    CmdError::from(e)
}

fn changed(generation: &AtomicU64, gen0: u64) -> Result<(), CmdError> {
    if generation.load(Ordering::SeqCst) == gen0 {
        Ok(())
    } else {
        Err(CmdError::WorkspaceChanged)
    }
}

fn db_err(_: sqlx::Error) -> CmdError {
    CmdError::Internal
}

#[derive(Serialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    NotConfigured,
    Unverified,
    Connected,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JiraStatus {
    pub state: ConnectionState,
    /// The verified account's display name.
    pub name: Option<String>,
    pub site: Option<String>,
    pub email: Option<String>,
    pub project_keys: Vec<String>,
}

/// True when the Jira module is enabled and the account is verified as connected.
pub(crate) async fn jira_connected(state: &AppState) -> bool {
    state.module_active(crate::modules::ModuleId::Jira)
        && get_jira_status_logic(state.jira.credentials.clone(), &state.pool)
            .await
            .is_ok_and(|s| s.state == ConnectionState::Connected)
}

/// Site, email and token, or `JiraNotConfigured`. The token read runs off the executor.
pub(crate) async fn load_conn(
    credentials: Arc<dyn JiraCredentialProvider>,
    pool: &SqlitePool,
) -> Result<JiraConn, CmdError> {
    let site = crate::db::load_setting(pool, jdb::SITE_KEY)
        .await
        .map_err(db_err)?
        .and_then(|s| normalize_site(&s));
    let email = crate::db::load_setting(pool, jdb::EMAIL_KEY)
        .await
        .map_err(db_err)?;
    let token = tokio::task::spawn_blocking(move || credentials.token())
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?;
    match (site, email, token) {
        (Some(site), Some(email), Some(token)) => Ok(JiraConn {
            authorization: basic_authorization(&email, &token),
            site,
        }),
        _ => Err(CmdError::JiraNotConfigured),
    }
}

pub async fn get_jira_status_logic(
    credentials: Arc<dyn JiraCredentialProvider>,
    pool: &SqlitePool,
) -> Result<JiraStatus, CmdError> {
    let token = tokio::task::spawn_blocking(move || credentials.token())
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?;
    let site = crate::db::load_setting(pool, jdb::SITE_KEY)
        .await
        .map_err(db_err)?;
    let email = crate::db::load_setting(pool, jdb::EMAIL_KEY)
        .await
        .map_err(db_err)?;
    let name = crate::db::load_setting(pool, jdb::ACCOUNT_NAME_KEY)
        .await
        .map_err(db_err)?;
    let configured = token.is_some() && site.is_some() && email.is_some();
    Ok(JiraStatus {
        state: match (configured, &name) {
            (false, _) => ConnectionState::NotConfigured,
            (true, Some(_)) => ConnectionState::Connected,
            (true, None) => ConnectionState::Unverified,
        },
        name: name.filter(|_| configured),
        site: site.filter(|_| configured),
        email: email.filter(|_| configured),
        project_keys: if configured {
            jdb::load_project_keys(pool).await.map_err(db_err)?
        } else {
            Vec::new()
        },
    })
}

pub async fn set_jira_credentials_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
    generation: &AtomicU64,
    site: String,
    email: String,
    token: String,
) -> Result<(), CmdError> {
    let site = normalize_site(&site).ok_or(CmdError::InvalidUrl)?;
    let (email, token) = (email.trim().to_string(), token.trim().to_string());
    if !valid_credentials(&email, &token) {
        return Err(CmdError::InvalidInput);
    }
    // Wipe + bump FIRST so a later failure leaves an empty cache, never the new
    // credential paired with the previous account's data.
    jdb::wipe_all(pool).await.map_err(db_err)?;
    generation.fetch_add(1, Ordering::SeqCst);
    crate::db::save_setting(pool, jdb::SITE_KEY, &site)
        .await
        .map_err(db_err)?;
    crate::db::save_setting(pool, jdb::EMAIL_KEY, &email)
        .await
        .map_err(db_err)?;
    tokio::task::spawn_blocking(move || store.set(JIRA_TOKEN_ACCOUNT, &token))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)
}

/// Remove the token, the settings and the cache.
pub async fn clear_jira_credentials_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
    generation: &AtomicU64,
) -> Result<(), CmdError> {
    jdb::wipe_all(pool).await.map_err(db_err)?;
    generation.fetch_add(1, Ordering::SeqCst);
    tokio::task::spawn_blocking(move || store.delete(JIRA_TOKEN_ACCOUNT))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)
}

pub async fn test_jira_connection_logic<F, Fut, S, SFut>(
    pool: &SqlitePool,
    status: S,
    fetch: F,
) -> Result<JiraStatus, CmdError>
where
    F: Fn(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
    S: FnOnce() -> SFut,
    SFut: Future<Output = Result<JiraStatus, CmdError>>,
{
    let me = fetch(JiraRequest::get("/rest/api/3/myself")).await?;
    let (id, name) = parse_myself(&me)?;
    jdb::save_viewer(pool, &id, &name).await.map_err(db_err)?;
    status().await
}

/// The projects the account can see, for the picker.
pub async fn list_jira_projects_logic<F, Fut>(fetch: F) -> Result<Vec<JiraProject>, CmdError>
where
    F: Fn(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
{
    let mut all: Vec<JiraProject> = Vec::new();
    for page in 0..PROJECT_MAX_PAGES {
        let path = format!(
            "/rest/api/3/project/search?startAt={}&maxResults=50&orderBy=name",
            page * 50
        );
        let (projects, last) = parse_project_page(&fetch(JiraRequest::get(path)).await?)?;
        let empty = projects.is_empty();
        for p in projects {
            if !all.iter().any(|q| q.id == p.id) {
                all.push(p);
            }
        }
        if last || empty {
            break;
        }
    }
    Ok(all)
}

/// Persist the picked projects (validated: they end up inside JQL).
pub async fn set_jira_projects_logic(
    pool: &SqlitePool,
    generation: &AtomicU64,
    keys: Vec<String>,
) -> Result<Vec<String>, CmdError> {
    let mut clean: Vec<String> = Vec::new();
    for key in keys {
        let key = key.trim().to_ascii_uppercase();
        if !valid_project_key(&key) {
            return Err(CmdError::InvalidInput);
        }
        if !clean.contains(&key) {
            clean.push(key);
        }
    }
    if clean.len() > MAX_PROJECTS {
        return Err(CmdError::InvalidInput);
    }
    let before = jdb::load_project_keys(pool).await.map_err(db_err)?;
    jdb::save_project_keys(pool, &clean).await.map_err(db_err)?;
    if before != clean {
        generation.fetch_add(1, Ordering::SeqCst);
    }
    Ok(clean)
}

/// Refresh each picked project's workflow statuses and board columns. A project
/// without a board (or whose board the account cannot read) keeps one column per
/// status. Only rate limiting and auth failures stop the run; anything else
/// skips that project, so a board problem never fails the issue sync.
async fn sync_board_layout<F, Fut>(
    pool: &SqlitePool,
    generation: &AtomicU64,
    gen0: u64,
    keys: &[String],
    fetch: &F,
) -> Result<(), JiraError>
where
    F: Fn(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
{
    let fatal = |e: &JiraError| matches!(e, JiraError::RateLimited(_) | JiraError::Auth);
    let mut projects: Vec<(String, Vec<StatusRow>)> = Vec::new();
    for key in keys.iter().filter(|k| valid_project_key(k)) {
        let statuses = match fetch(JiraRequest::get(format!(
            "/rest/api/3/project/{key}/statuses"
        )))
        .await
        .and_then(|v| parse_project_statuses(&v))
        {
            Ok(s) => s,
            Err(e) if fatal(&e) => return Err(e),
            Err(_) => continue,
        };
        let chosen = jdb::chosen_board(pool, key).await.ok().flatten();
        let board = async {
            // The owner's pick, else the first board of the space.
            let id = match chosen {
                Some(id) => id,
                None => {
                    let list = fetch(JiraRequest::get(format!(
                        "/rest/agile/1.0/board?projectKeyOrId={key}&maxResults=1"
                    )))
                    .await?;
                    parse_first_board_id(&list).ok_or(JiraError::Api)?
                }
            };
            let config = fetch(JiraRequest::get(format!(
                "/rest/agile/1.0/board/{id}/configuration"
            )))
            .await?;
            parse_board_columns(&config)
        }
        .await;
        let columns = match board {
            Ok(c) => Some(c),
            Err(e) if fatal(&e) => return Err(e),
            Err(_) => None,
        };
        projects.push((
            key.clone(),
            build_status_rows(&statuses, columns.as_deref()),
        ));
    }
    if generation.load(Ordering::SeqCst) != gen0 {
        return Ok(());
    }
    // A failed save is not worth failing the sync for: the next poll retries.
    if jdb::replace_statuses(pool, &projects).await.is_ok() && projects.len() == keys.len() {
        let _ =
            crate::db::save_setting(pool, jdb::COLUMNS_SYNCED_KEY, &now_epoch().to_string()).await;
    }
    Ok(())
}

/// Sync the picked projects. Oldest-updated first, so the cursor (the newest
/// `updated` saved so far) is a valid resume point after every page, including
/// a run cut short by the page cap or an error.
#[allow(clippy::too_many_arguments)]
pub async fn sync_jira_logic<F, Fut>(
    pool: &SqlitePool,
    site: &str,
    generation: &AtomicU64,
    rate_limited_until: &AtomicU64,
    full: bool,
    fetch: F,
) -> Result<SyncResult, CmdError>
where
    F: Fn(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
{
    if now_epoch() < rate_limited_until.load(Ordering::SeqCst) {
        // A background poll stays quiet; an explicit resync reports the limit.
        return if full {
            Err(CmdError::RateLimited)
        } else {
            Ok(SyncResult {
                mode: SyncMode::Incremental,
                synced: 0,
            })
        };
    }
    let keys = jdb::load_project_keys(pool).await.map_err(db_err)?;
    if keys.is_empty() {
        return Ok(SyncResult {
            mode: SyncMode::Incremental,
            synced: 0,
        });
    }
    let gen0 = generation.load(Ordering::SeqCst);
    let arm = |e| arm(e, rate_limited_until);

    let me = fetch(JiraRequest::get("/rest/api/3/myself"))
        .await
        .map_err(arm)?;
    let (viewer_id, viewer_name) = parse_myself(&me)?;
    changed(generation, gen0)?;
    jdb::save_viewer(pool, &viewer_id, &viewer_name)
        .await
        .map_err(db_err)?;

    // Sprints are optional: a site without Jira Software has no such field.
    let sprint_field = match fetch(JiraRequest::get("/rest/api/3/field")).await {
        Ok(fields) => find_sprint_field(&fields),
        Err(e @ (JiraError::RateLimited(_) | JiraError::Auth)) => return Err(arm(e)),
        Err(_) => None,
    };
    match &sprint_field {
        Some(f) => crate::db::save_setting(pool, SPRINT_FIELD_KEY, f).await,
        None => sqlx::query("DELETE FROM settings WHERE key = ?1")
            .bind(SPRINT_FIELD_KEY)
            .execute(pool)
            .await
            .map(|_| ()),
    }
    .map_err(db_err)?;

    let layout_age = crate::db::load_setting(pool, jdb::COLUMNS_SYNCED_KEY)
        .await
        .map_err(db_err)?
        .and_then(|s| s.parse::<u64>().ok())
        .map(|at| now_epoch().saturating_sub(at));
    if full || layout_age.is_none_or(|age| age >= COLUMNS_MAX_AGE) {
        sync_board_layout(pool, generation, gen0, &keys, &fetch)
            .await
            .map_err(arm)?;
    }

    let cursor = if full {
        None
    } else {
        crate::db::load_setting(pool, jdb::CURSOR_KEY)
            .await
            .map_err(db_err)?
    };
    let since = cursor.as_deref().and_then(since_bound);
    let mode = if since.is_some() {
        SyncMode::Incremental
    } else {
        SyncMode::Full
    };
    let jql = build_jql(&keys, since.as_deref());
    let fields = field_list(sprint_field.as_deref());

    let mut synced = 0;
    let mut token: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let page = fetch(JiraRequest::post(
            "/rest/api/3/search/jql",
            search_body(&jql, &fields, token.as_deref()),
        ))
        .await
        .map_err(arm)?;
        let (issues, next) = parse_search_page(&page, sprint_field.as_deref())?;
        changed(generation, gen0)?;
        jdb::save_issues(pool, site, &issues)
            .await
            .map_err(db_err)?;
        synced += issues.len();
        if let Some(newest) = issues.iter().map(|i| i.updated_at.as_str()).max() {
            let keep = cursor.as_deref().unwrap_or("");
            if newest > keep {
                crate::db::save_setting(pool, jdb::CURSOR_KEY, newest)
                    .await
                    .map_err(db_err)?;
            }
        }
        match next {
            Some(t) => token = Some(t),
            None => break,
        }
    }
    Ok(SyncResult { mode, synced })
}

/// `jr_<digits>` to the raw Jira issue id; anything else never reaches a URL.
fn raw_issue_id(id: &str) -> Result<&str, CmdError> {
    id.strip_prefix(crate::jira::ID_PREFIX)
        .filter(|r| !r.is_empty() && r.len() <= 20 && r.bytes().all(|b| b.is_ascii_digit()))
        .ok_or(CmdError::InvalidInput)
}

#[derive(Serialize, Debug)]
#[serde(tag = "source", rename_all = "lowercase")]
pub enum JiraDetailResult {
    Live { detail: Box<JiraDetail> },
    Cache { detail: Box<JiraDetail> },
}

/// Fetch one issue with its comments and cache them; offline, the cached copy answers.
pub async fn get_jira_issue_detail_logic<F, Fut>(
    pool: &SqlitePool,
    site: &str,
    generation: &AtomicU64,
    rate_limited_until: &AtomicU64,
    id: &str,
    fetch: F,
) -> Result<JiraDetailResult, CmdError>
where
    F: Fn(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
{
    let raw = raw_issue_id(id)?;
    let gen0 = generation.load(Ordering::SeqCst);
    let sprint_field = crate::db::load_setting(pool, SPRINT_FIELD_KEY)
        .await
        .map_err(db_err)?;
    let mut fields = field_list(sprint_field.as_deref());
    fields.push("description".into());

    let live = async {
        let issue = fetch(JiraRequest::get(format!(
            "/rest/api/3/issue/{raw}?fields={}",
            fields.join(",")
        )))
        .await?;
        let comments = fetch(JiraRequest::get(format!(
            "/rest/api/3/issue/{raw}/comment?maxResults={COMMENT_LIMIT}&orderBy=created"
        )))
        .await?;
        let issue = parse_issue(&issue, sprint_field.as_deref()).ok_or(JiraError::Malformed)?;
        Ok::<_, JiraError>((issue, parse_comments(&comments)?))
    }
    .await;

    match live {
        Ok((issue, comments)) => {
            changed(generation, gen0)?;
            jdb::save_detail(pool, site, &issue, &comments)
                .await
                .map_err(db_err)?;
            let detail = jdb::get_detail(pool, &issue.id)
                .await
                .map_err(db_err)?
                .ok_or(CmdError::Internal)?;
            Ok(JiraDetailResult::Live {
                detail: Box::new(detail),
            })
        }
        Err(e) => match jdb::get_detail(pool, id).await.map_err(db_err)? {
            Some(detail) => {
                // Still arm the backoff so a rate-limited site is not hammered.
                if let JiraError::RateLimited(_) = e {
                    let _ = arm(e, rate_limited_until);
                }
                Ok(JiraDetailResult::Cache {
                    detail: Box::new(detail),
                })
            }
            None => Err(arm(e, rate_limited_until)),
        },
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarArgs {
    pub start: String,
    pub end: String,
    #[serde(flatten)]
    pub filters: Filters,
}

/// A request runner bound to one site and credential.
fn runner(
    client: crate::jira::JiraClient,
    conn: JiraConn,
) -> impl Fn(JiraRequest) -> std::pin::Pin<Box<dyn Future<Output = Result<Value, JiraError>> + Send>>
{
    move |req| {
        let (client, conn) = (client.clone(), conn.clone());
        Box::pin(async move { client.call(&conn, req).await })
    }
}

/// One connected request, with the rate limit armed on a 429.
pub(crate) async fn jira_call(
    state: &AppState,
    req: JiraRequest,
) -> Result<serde_json::Value, JiraError> {
    let conn = load_conn(state.jira.credentials.clone(), &state.pool)
        .await
        .map_err(|_| JiraError::Auth)?;
    if now_epoch() < state.jira.rate_limited_until.load(Ordering::SeqCst) {
        return Err(JiraError::RateLimited(None));
    }
    let result = state.jira.client.call(&conn, req).await;
    if let Err(JiraError::RateLimited(secs)) = &result {
        arm_rate_limit(*secs, &state.jira.rate_limited_until);
    }
    result
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceBoards {
    pub project_key: String,
    pub boards: Vec<crate::jira::create::Named>,
    pub chosen: Option<String>,
}

/// The boards of each picked space. A space whose boards can't be read has none.
#[tauri::command]
pub async fn get_jira_boards(state: State<'_, AppState>) -> Result<Vec<SpaceBoards>, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    let keys = jdb::load_project_keys(&state.pool).await.map_err(db_err)?;
    let mut out = Vec::new();
    for key in keys.into_iter().filter(|k| valid_project_key(k)) {
        let path = format!("/rest/agile/1.0/board?projectKeyOrId={key}&maxResults=50");
        let boards = jira_call(&state, JiraRequest::get(path))
            .await
            .and_then(|v| crate::jira::create::parse_boards(&v))
            .unwrap_or_default();
        let chosen = jdb::chosen_board(&state.pool, &key)
            .await
            .map_err(db_err)?
            .map(|id| id.to_string());
        out.push(SpaceBoards {
            project_key: key,
            boards,
            chosen,
        });
    }
    Ok(out)
}

#[tauri::command]
pub async fn set_jira_board(
    state: State<'_, AppState>,
    project_key: String,
    board_id: Option<String>,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    if !valid_project_key(&project_key) {
        return Err(CmdError::InvalidInput);
    }
    let board = board_id
        .map(|id| id.parse::<i64>().map_err(|_| CmdError::InvalidInput))
        .transpose()?;
    jdb::choose_board(&state.pool, &project_key, board)
        .await
        .map_err(db_err)?;
    // The next sync lays the columns out again from the picked board.
    crate::db::save_setting(&state.pool, jdb::COLUMNS_SYNCED_KEY, "0")
        .await
        .map_err(db_err)
}

#[tauri::command]
pub async fn get_jira_status(state: State<'_, AppState>) -> Result<JiraStatus, CmdError> {
    get_jira_status_logic(state.jira.credentials.clone(), &state.pool).await
}

#[tauri::command]
pub async fn set_jira_credentials(
    state: State<'_, AppState>,
    site: String,
    email: String,
    token: String,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    let _g = state.jira.lock.lock().await;
    set_jira_credentials_logic(
        state.secret_store.clone(),
        &state.pool,
        &state.jira.generation,
        site,
        email,
        token,
    )
    .await
}

#[tauri::command]
pub async fn clear_jira_credentials(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    let _g = state.jira.lock.lock().await;
    clear_jira_credentials_logic(
        state.secret_store.clone(),
        &state.pool,
        &state.jira.generation,
    )
    .await
}

#[tauri::command]
pub async fn test_jira_connection(state: State<'_, AppState>) -> Result<JiraStatus, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    let jira = &state.jira;
    let _g = jira.lock.lock().await;
    let conn = load_conn(jira.credentials.clone(), &state.pool).await?;
    let run = runner(jira.client.clone(), conn);
    test_jira_connection_logic(
        &state.pool,
        || get_jira_status_logic(jira.credentials.clone(), &state.pool),
        run,
    )
    .await
}

#[tauri::command]
pub async fn list_jira_projects(state: State<'_, AppState>) -> Result<Vec<JiraProject>, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    let jira = &state.jira;
    let conn = load_conn(jira.credentials.clone(), &state.pool).await?;
    list_jira_projects_logic(runner(jira.client.clone(), conn)).await
}

#[tauri::command]
pub async fn set_jira_projects(
    state: State<'_, AppState>,
    keys: Vec<String>,
) -> Result<Vec<String>, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    // Waits for a running sync, which would otherwise repopulate the wiped cache.
    let _g = state.jira.lock.lock().await;
    set_jira_projects_logic(&state.pool, &state.jira.generation, keys).await
}

#[tauri::command]
pub async fn sync_jira(state: State<'_, AppState>, full: bool) -> Result<SyncResult, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    let jira = &state.jira;
    let _g = jira.lock.lock().await;
    let conn = load_conn(jira.credentials.clone(), &state.pool).await?;
    let site = conn.site.clone();
    sync_jira_logic(
        &state.pool,
        &site,
        &jira.generation,
        &jira.rate_limited_until,
        full,
        runner(jira.client.clone(), conn),
    )
    .await
}

#[tauri::command]
pub async fn list_jira_tasks(
    state: State<'_, AppState>,
    args: Filters,
) -> Result<Vec<IssueListItem>, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    jdb::list_tasks(&state.pool, &args).await.map_err(db_err)
}

#[tauri::command]
pub async fn list_jira_calendar(
    state: State<'_, AppState>,
    args: CalendarArgs,
) -> Result<Vec<CalendarIssue>, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    jdb::list_calendar(&state.pool, &args.start, &args.end, &args.filters)
        .await
        .map_err(db_err)
}

#[tauri::command]
pub async fn list_jira_unscheduled(
    state: State<'_, AppState>,
    args: Filters,
) -> Result<Vec<CalendarIssue>, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    jdb::list_unscheduled(&state.pool, &args)
        .await
        .map_err(db_err)
}

#[tauri::command]
pub async fn list_jira_filter_options(
    state: State<'_, AppState>,
) -> Result<FilterOptions, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    jdb::filter_options(&state.pool).await.map_err(db_err)
}

#[tauri::command]
pub async fn list_jira_statuses(state: State<'_, AppState>) -> Result<Vec<StatusOption>, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    jdb::statuses(&state.pool).await.map_err(db_err)
}

#[tauri::command]
pub async fn list_jira_users(state: State<'_, AppState>) -> Result<Vec<UserOption>, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    jdb::users(&state.pool).await.map_err(db_err)
}

#[tauri::command]
pub async fn get_jira_me(state: State<'_, AppState>) -> Result<Option<Me>, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    Ok(jdb::load_viewer(&state.pool)
        .await
        .map_err(db_err)?
        .map(|(viewer_id, viewer_name)| Me {
            viewer_id,
            viewer_name,
        }))
}

#[tauri::command]
pub async fn get_jira_issue_detail(
    state: State<'_, AppState>,
    id: String,
) -> Result<JiraDetailResult, CmdError> {
    state.require(crate::modules::ModuleId::Jira)?;
    let jira = &state.jira;
    let conn = load_conn(jira.credentials.clone(), &state.pool).await;
    match conn {
        Ok(conn) => {
            let site = conn.site.clone();
            get_jira_issue_detail_logic(
                &state.pool,
                &site,
                &jira.generation,
                &jira.rate_limited_until,
                &id,
                runner(jira.client.clone(), conn),
            )
            .await
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::fake::FakeSecretStore;
    use serde_json::json;
    use std::sync::Mutex;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    struct Creds(Option<String>);
    impl JiraCredentialProvider for Creds {
        fn token(&self) -> Result<Option<String>, crate::secrets::SecretError> {
            Ok(self.0.clone())
        }
    }

    const SITE: &str = "https://acme.atlassian.net";

    fn issue(id: u32, updated: &str) -> Value {
        json!({"id": id.to_string(), "key": format!("PROJ-{id}"), "fields": {
            "summary": format!("Task {id}"),
            "status": {"id": "3", "name": "Doing", "statusCategory": {"key": "indeterminate"}},
            "created": "2026-11-01T09:00:00.000+0000", "updated": updated,
            "project": {"id": "10", "key": "PROJ", "name": "Project"},
        }})
    }

    /// A fake Jira: records every request and serves `pages` of search results in order.
    fn fake(
        pages: Vec<Value>,
        log: Arc<Mutex<Vec<JiraRequest>>>,
    ) -> impl Fn(JiraRequest) -> std::future::Ready<Result<Value, JiraError>> {
        let next = Arc::new(Mutex::new(0usize));
        move |req| {
            log.lock().unwrap().push(req.clone());
            std::future::ready(match req.path.as_str() {
                "/rest/api/3/myself" => {
                    Ok(json!({"accountId": "abc", "displayName": "Ada", "emailAddress": "a@b.c"}))
                }
                "/rest/api/3/project/PROJ/statuses" => Ok(json!([{"id": "1", "statuses": [
                    {"id": "1", "name": "Open", "statusCategory": {"key": "new"}},
                    {"id": "3", "name": "Doing", "statusCategory": {"key": "indeterminate"}},
                    {"id": "5", "name": "Closed", "statusCategory": {"key": "done"}}]}])),
                p if p.starts_with("/rest/agile/1.0/board?") => Ok(json!({"values": [{"id": 7}]})),
                "/rest/agile/1.0/board/7/configuration" => Ok(json!({"columnConfig": {"columns": [
                    {"name": "Ready", "statuses": [{"id": "1"}]},
                    {"name": "QA", "statuses": []},
                    {"name": "Shipped", "statuses": [{"id": "5"}]}]}})),
                "/rest/api/3/field" => Ok(json!([
                    {"id": "customfield_10020", "schema": {"custom": "com.pyxis.greenhopper.jira:gh-sprint"}}
                ])),
                "/rest/api/3/search/jql" => {
                    let mut n = next.lock().unwrap();
                    let page = pages.get(*n).cloned().ok_or(JiraError::Api);
                    *n += 1;
                    page
                }
                _ => Err(JiraError::Api),
            })
        }
    }

    async fn pick(pool: &SqlitePool) {
        let gen = AtomicU64::new(0);
        set_jira_projects_logic(pool, &gen, vec!["proj".into()])
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn full_sync_pages_by_token_then_resumes_incrementally() {
        let (_d, pool) = pool().await;
        pick(&pool).await;
        let (gen, limit) = (AtomicU64::new(0), AtomicU64::new(0));
        let log = Arc::new(Mutex::new(Vec::new()));
        let pages = vec![
            json!({"issues": [issue(1, "2026-12-01T10:00:00.000+0000")], "nextPageToken": "t2"}),
            json!({"issues": [issue(2, "2026-12-03T10:00:00.000+0000")]}),
        ];
        let r = sync_jira_logic(&pool, SITE, &gen, &limit, false, fake(pages, log.clone()))
            .await
            .unwrap();
        assert_eq!((r.mode, r.synced), (SyncMode::Full, 2));
        {
            let log = log.lock().unwrap();
            let searches: Vec<_> = log
                .iter()
                .filter(|r| r.path == "/rest/api/3/search/jql")
                .collect();
            assert_eq!(searches.len(), 2);
            let first = searches[0].body.as_ref().unwrap();
            assert_eq!(first["jql"], "project in (\"PROJ\") ORDER BY updated ASC");
            assert!(first.get("nextPageToken").is_none());
            assert!(first["fields"]
                .as_array()
                .unwrap()
                .contains(&json!("customfield_10020")));
            assert_eq!(searches[1].body.as_ref().unwrap()["nextPageToken"], "t2");
        }
        assert_eq!(
            crate::db::load_setting(&pool, jdb::CURSOR_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("2026-12-03T10:00:00.000Z")
        );
        assert_eq!(
            crate::db::load_setting(&pool, jdb::ACCOUNT_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("jr_abc")
        );

        // Second run is incremental and bounded by the cursor (minus the margin).
        let log2 = Arc::new(Mutex::new(Vec::new()));
        let pages = vec![json!({"issues": [issue(2, "2026-12-05T10:00:00.000+0000")]})];
        let r = sync_jira_logic(&pool, SITE, &gen, &limit, false, fake(pages, log2.clone()))
            .await
            .unwrap();
        assert_eq!((r.mode, r.synced), (SyncMode::Incremental, 1));
        let log2 = log2.lock().unwrap();
        let search = log2
            .iter()
            .find(|r| r.path == "/rest/api/3/search/jql")
            .unwrap();
        assert_eq!(
            search.body.as_ref().unwrap()["jql"],
            "project in (\"PROJ\") AND updated >= \"2026-12-02 10:00\" ORDER BY updated ASC"
        );
        assert_eq!(
            jdb::list_tasks(&pool, &Filters::default())
                .await
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn sync_stores_the_board_layout_and_a_board_failure_never_fails_it() {
        let (_d, pool) = pool().await;
        pick(&pool).await;
        let (gen, limit) = (AtomicU64::new(0), AtomicU64::new(0));
        let log = Arc::new(Mutex::new(Vec::new()));
        let pages = vec![json!({"issues": [issue(1, "2026-12-01T10:00:00.000+0000")]})];
        sync_jira_logic(&pool, SITE, &gen, &limit, false, fake(pages, log.clone()))
            .await
            .unwrap();
        let layout: Vec<_> = jdb::statuses(&pool)
            .await
            .unwrap()
            .into_iter()
            .map(|s| (s.name, s.column, s.rank))
            .collect();
        assert_eq!(
            layout,
            [
                ("Open".into(), "Ready".into(), 0),
                ("Closed".into(), "Shipped".into(), 1),
                // On no board column: after the board's, and "Doing" has issues too.
                ("Doing".into(), "Doing".into(), 2),
            ]
        );
        // Fresh layout: an ordinary poll does not ask again.
        let n = log.lock().unwrap().len();
        let pages = vec![json!({"issues": []})];
        sync_jira_logic(&pool, SITE, &gen, &limit, false, fake(pages, log.clone()))
            .await
            .unwrap();
        assert!(log.lock().unwrap()[n..]
            .iter()
            .all(|r| !r.path.contains("statuses") && !r.path.contains("agile")));

        // A forbidden board falls back to one column per status; the sync still succeeds.
        let inner = fake(vec![json!({"issues": []})], Default::default());
        sync_jira_logic(&pool, SITE, &gen, &limit, true, |req| {
            if req.path.starts_with("/rest/agile/") {
                return std::future::ready(Err(JiraError::Forbidden));
            }
            inner(req)
        })
        .await
        .unwrap();
        let layout: Vec<_> = jdb::statuses(&pool)
            .await
            .unwrap()
            .into_iter()
            .map(|s| (s.column, s.rank))
            .collect();
        assert_eq!(
            layout,
            [
                ("Open".into(), 0),
                ("Doing".into(), 1),
                ("Closed".into(), 2)
            ]
        );
    }

    #[tokio::test]
    async fn sync_stops_at_the_page_cap_and_keeps_what_it_saved() {
        let (_d, pool) = pool().await;
        pick(&pool).await;
        let (gen, limit) = (AtomicU64::new(0), AtomicU64::new(0));
        let pages: Vec<Value> = (0..MAX_PAGES as u32 + 5)
            .map(|n| json!({"issues": [issue(n + 1, "2026-12-01T10:00:00.000+0000")], "nextPageToken": "more"}))
            .collect();
        let r = sync_jira_logic(
            &pool,
            SITE,
            &gen,
            &limit,
            false,
            fake(pages, Default::default()),
        )
        .await
        .unwrap();
        assert_eq!(r.synced, MAX_PAGES);
    }

    #[tokio::test]
    async fn sync_aborts_without_writing_when_the_generation_changes() {
        let (_d, pool) = pool().await;
        pick(&pool).await;
        let (gen, limit) = (AtomicU64::new(0), AtomicU64::new(0));
        let pages = vec![json!({"issues": [issue(1, "2026-12-01T10:00:00.000+0000")]})];
        let inner = fake(pages, Default::default());
        let r = sync_jira_logic(&pool, SITE, &gen, &limit, false, |req| {
            if req.path == "/rest/api/3/search/jql" {
                gen.fetch_add(1, Ordering::SeqCst);
            }
            inner(req)
        })
        .await;
        assert!(matches!(r, Err(CmdError::WorkspaceChanged)));
        assert!(jdb::list_tasks(&pool, &Filters::default())
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn a_429_arms_the_backoff_and_suppresses_the_next_sync() {
        let (_d, pool) = pool().await;
        pick(&pool).await;
        let (gen, limit) = (AtomicU64::new(0), AtomicU64::new(0));
        let r = sync_jira_logic(&pool, SITE, &gen, &limit, false, |_req| async {
            Err::<Value, _>(JiraError::RateLimited(Some(120)))
        })
        .await;
        assert!(matches!(r, Err(CmdError::RateLimited)));
        assert!(limit.load(Ordering::SeqCst) >= now_epoch() + 100);
        // A quiet poll no-ops; an explicit resync reports the limit; nothing hits the network.
        let calls = Arc::new(Mutex::new(Vec::new()));
        let ok = sync_jira_logic(
            &pool,
            SITE,
            &gen,
            &limit,
            false,
            fake(vec![], calls.clone()),
        )
        .await
        .unwrap();
        assert_eq!(ok.synced, 0);
        let err =
            sync_jira_logic(&pool, SITE, &gen, &limit, true, fake(vec![], calls.clone())).await;
        assert!(matches!(err, Err(CmdError::RateLimited)));
        assert!(calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn credentials_validate_save_and_clear_everything() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        let gen = AtomicU64::new(0);
        let bad = set_jira_credentials_logic(
            store.clone(),
            &pool,
            &gen,
            "https://evil.example".into(),
            "a@b.c".into(),
            "t".into(),
        )
        .await;
        assert!(matches!(bad, Err(CmdError::InvalidUrl)));
        let bad = set_jira_credentials_logic(
            store.clone(),
            &pool,
            &gen,
            SITE.into(),
            "a:b".into(),
            "t".into(),
        )
        .await;
        assert!(matches!(bad, Err(CmdError::InvalidInput)));
        assert_eq!(store.get(JIRA_TOKEN_ACCOUNT).unwrap(), None);

        set_jira_credentials_logic(
            store.clone(),
            &pool,
            &gen,
            " Acme.atlassian.net/ ".into(),
            " a@b.c ".into(),
            " tok ".into(),
        )
        .await
        .unwrap();
        assert_eq!(
            store.get(JIRA_TOKEN_ACCOUNT).unwrap().as_deref(),
            Some("tok")
        );
        let creds: Arc<dyn JiraCredentialProvider> = Arc::new(Creds(Some("tok".into())));
        let status = get_jira_status_logic(creds.clone(), &pool).await.unwrap();
        assert_eq!(status.state, ConnectionState::Unverified);
        assert_eq!(status.site.as_deref(), Some(SITE));
        assert_eq!(status.email.as_deref(), Some("a@b.c"));
        let conn = load_conn(creds.clone(), &pool).await.unwrap();
        assert_eq!(conn.authorization, basic_authorization("a@b.c", "tok"));

        let t = test_jira_connection_logic(
            &pool,
            || get_jira_status_logic(creds.clone(), &pool),
            fake(vec![], Default::default()),
        )
        .await
        .unwrap();
        assert_eq!(
            (t.state, t.name.as_deref()),
            (ConnectionState::Connected, Some("Ada"))
        );

        clear_jira_credentials_logic(store.clone(), &pool, &gen)
            .await
            .unwrap();
        assert_eq!(store.get(JIRA_TOKEN_ACCOUNT).unwrap(), None);
        let none: Arc<dyn JiraCredentialProvider> = Arc::new(Creds(None));
        assert_eq!(
            get_jira_status_logic(none.clone(), &pool)
                .await
                .unwrap()
                .state,
            ConnectionState::NotConfigured
        );
        assert!(matches!(
            load_conn(none, &pool).await,
            Err(CmdError::JiraNotConfigured)
        ));
        assert!(gen.load(Ordering::SeqCst) >= 2);
    }

    #[tokio::test]
    async fn project_picker_pages_and_picked_keys_are_validated() {
        let r = list_jira_projects_logic(|req| async move {
            let start = req.path.split("startAt=").nth(1).unwrap().split('&').next().unwrap().to_string();
            Ok(if start == "0" {
                json!({"values": [{"id": "1", "key": "A", "name": "Alpha"}], "isLast": false})
            } else {
                json!({"values": [{"id": "1", "key": "A", "name": "Alpha"}, {"id": "2", "key": "B", "name": "Beta"}], "isLast": true})
            })
        })
        .await
        .unwrap();
        assert_eq!(
            r.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(),
            ["A", "B"]
        );

        let (_d, pool) = pool().await;
        let gen = AtomicU64::new(0);
        assert!(matches!(
            set_jira_projects_logic(&pool, &gen, vec!["A\") OR (1=1".into()]).await,
            Err(CmdError::InvalidInput)
        ));
        assert_eq!(
            set_jira_projects_logic(&pool, &gen, vec![" ab ".into(), "AB".into(), "c_1".into()])
                .await
                .unwrap(),
            ["AB", "C_1"]
        );
    }

    #[tokio::test]
    async fn detail_fetches_live_then_falls_back_to_the_cache() {
        let (_d, pool) = pool().await;
        let (gen, limit) = (AtomicU64::new(0), AtomicU64::new(0));
        assert!(matches!(
            get_jira_issue_detail_logic(&pool, SITE, &gen, &limit, "jr_1/../x", |_r| async {
                Ok(json!({}))
            })
            .await,
            Err(CmdError::InvalidInput)
        ));
        let live = |req: JiraRequest| async move {
            if req.path.contains("/comment") {
                Ok(
                    json!({"comments": [{"id": "9", "author": {"displayName": "Bob"},
                    "body": {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "hi"}]}]},
                    "created": "2026-12-05T10:00:00.000+0000"}]}),
                )
            } else {
                assert!(req.path.starts_with("/rest/api/3/issue/1?fields=summary,"));
                let mut i = issue(1, "2026-12-05T10:00:00.000+0000");
                i["fields"]["description"] = json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Body"}]}]});
                Ok(i)
            }
        };
        let d = get_jira_issue_detail_logic(&pool, SITE, &gen, &limit, "jr_1", live)
            .await
            .unwrap();
        let JiraDetailResult::Live { detail } = d else {
            panic!("expected live")
        };
        assert_eq!(detail.issue.description.as_deref(), Some("Body"));
        assert_eq!(detail.comments[0].body, "hi");

        let offline = |_r: JiraRequest| async { Err::<Value, _>(JiraError::Network) };
        let d = get_jira_issue_detail_logic(&pool, SITE, &gen, &limit, "jr_1", offline)
            .await
            .unwrap();
        assert!(matches!(d, JiraDetailResult::Cache { .. }));
        let missing = get_jira_issue_detail_logic(&pool, SITE, &gen, &limit, "jr_2", offline).await;
        assert!(matches!(missing, Err(CmdError::Network)));
    }
}
