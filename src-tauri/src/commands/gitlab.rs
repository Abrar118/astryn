//! GitLab merge-request commands, talking directly to the GitLab REST v4 API.
//! Payload shapes are the provider-neutral ones the GitHub PR workspace already
//! uses, so the same UI renders them. The personal access token lives in the OS
//! keychain (`gitlab_token`) and is never returned to the webview.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use futures_util::stream::{self, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tauri::State;

use super::github::{link_jira_if_on, BucketSyncResult, PrDashboard};
use super::{AppState, CmdError};
use crate::code_host::{
    parse_project_path, ParsedPr, PrDetail, PrDiff, RepositoryCatalog, RepositoryName,
};
use crate::db::code_host::{self as ch, GITLAB};
use crate::db::gitlab as gdb;
use crate::gitlab::client::{normalize_host, valid_token};
use crate::gitlab::mr_detail::{
    detail_paths, head_pipeline_id, jobs_path, parse_mr_detail, DetailPages, DetailPaths,
};
use crate::gitlab::mr_diff::{build_diff, diffs_path, parse_diff_page, DIFF_MAX_PAGES};
use crate::gitlab::mrs::{
    ci_status, mine_path, parse_mr_page, parse_viewer, repo_mrs_path, review_requests_path, Viewer,
    MERGED_PATH, MR_MAX_PAGES, PER_SCOPE_CAP, VIEWER_PATH,
};
use crate::gitlab::repositories::{catalog_path, parse_catalog_page, CATALOG_MAX_PAGES};
use crate::gitlab::{
    page_items, project_api_path, str_at, GitlabClient, GitlabError, DEFAULT_HOST, PAGE_LEN,
};
use crate::issue_ref::issue_keys;
use crate::secrets::SecretStore;

pub const GITLAB_TOKEN_ACCOUNT: &str = "gitlab_token";

impl From<GitlabError> for CmdError {
    fn from(e: GitlabError) -> Self {
        match e {
            GitlabError::NotLoggedIn => CmdError::GitlabRejected,
            GitlabError::Network | GitlabError::Server => CmdError::Network,
            GitlabError::RateLimited => CmdError::RateLimited,
            GitlabError::Api | GitlabError::Malformed => CmdError::GitlabApi,
        }
    }
}

/// Sanitized, user-facing reason a scope failed.
fn scope_failure_reason(err: &GitlabError) -> &'static str {
    match err {
        GitlabError::NotLoggedIn => "token rejected",
        GitlabError::Network => "couldn't reach GitLab",
        GitlabError::RateLimited => "rate limited",
        GitlabError::Malformed => "unexpected response from GitLab",
        GitlabError::Server => "GitLab server error",
        GitlabError::Api => "GitLab rejected the request",
    }
}

/// Connection status returned to Settings and the dashboard. Always carries the
/// real host name (`gitlab.com` when no custom host is saved).
#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GitlabStatus {
    NotConfigured {
        host: String,
    },
    /// Token is saved, but GitLab couldn't be reached to confirm it.
    Unverified {
        host: String,
    },
    /// Token is saved, but GitLab rejected it (401).
    Rejected {
        host: String,
    },
    Connected {
        login: String,
        host: String,
    },
}

pub fn compute_gitlab_status(
    host: String,
    user: Option<Result<Value, GitlabError>>,
) -> GitlabStatus {
    match user {
        None => GitlabStatus::NotConfigured { host },
        Some(Ok(v)) => match parse_viewer(&v) {
            Ok(viewer) => GitlabStatus::Connected {
                login: viewer.username,
                host,
            },
            Err(_) => GitlabStatus::Unverified { host },
        },
        Some(Err(GitlabError::NotLoggedIn)) => GitlabStatus::Rejected { host },
        Some(Err(_)) => GitlabStatus::Unverified { host },
    }
}

type ApiFuture = Pin<Box<dyn Future<Output = Result<Value, GitlabError>> + Send>>;

/// A fetcher bound to one `(host, token)` snapshot.
fn api_fetcher(client: &GitlabClient, host: String, token: String) -> impl Fn(String) -> ApiFuture {
    let client = client.clone();
    move |path| {
        let (client, host, token) = (client.clone(), host.clone(), token.clone());
        Box::pin(async move { client.get_json(&host, &token, &path).await })
    }
}

fn changed(generation: &AtomicU64, gen0: u64) -> Result<(), CmdError> {
    if generation.load(Ordering::SeqCst) == gen0 {
        Ok(())
    } else {
        Err(CmdError::WorkspaceChanged)
    }
}

/// Follow a paged MR listing to the cap, deduping by id. `truncated` means more
/// may exist than were kept.
async fn fetch_mrs<F, Fut>(
    path_for: impl Fn(usize) -> String,
    fetch: &F,
    cap: usize,
) -> Result<(Vec<ParsedPr>, bool), GitlabError>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, GitlabError>>,
{
    let mut acc = Vec::new();
    let mut seen = HashSet::new();
    for page_no in 1..=MR_MAX_PAGES {
        let page = fetch(path_for(page_no)).await?;
        let len = page_items(&page)?.len();
        for mr in parse_mr_page(&page)? {
            if seen.insert(mr.id.clone()) {
                acc.push(mr);
            }
        }
        if acc.len() >= cap {
            let truncated = acc.len() > cap || len == PAGE_LEN;
            acc.truncate(cap);
            return Ok((acc, truncated));
        }
        if len < PAGE_LEN {
            return Ok((acc, false));
        }
    }
    Ok((acc, true))
}

fn outcome(bucket: &str, result: Result<bool, &GitlabError>) -> BucketSyncResult {
    BucketSyncResult {
        bucket: bucket.to_string(),
        ok: result.is_ok(),
        truncated: *result.as_ref().unwrap_or(&false),
        reason: result.err().map(|e| scope_failure_reason(e).to_string()),
    }
}

/// How many MRs per scope get their pipeline status read each sync. The favorite
/// projects share one such budget.
const PIPELINE_CHECKS: usize = 20;
const PARALLEL_PIPELINE_CHECKS: usize = 4;

/// Pipeline statuses by MR id.
type Pipelines = HashMap<String, String>;

/// GitLab's MR list has no `head_pipeline`; only the single-MR endpoint does, so
/// the first `limit` MRs that `wanted` accepts are read one by one. `known` holds
/// what this sync already read (an MR can be in several scopes). A failed read
/// falls back to `cached`, so a hiccup doesn't look like a pipeline that vanished.
/// Returns how many were read.
async fn add_pipelines<F, Fut>(
    mrs: &mut [ParsedPr],
    known: &mut Pipelines,
    cached: &Pipelines,
    limit: usize,
    wanted: impl Fn(&ParsedPr) -> bool,
    fetch: &F,
) -> usize
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, GitlabError>>,
{
    let requests: Vec<(usize, String)> = mrs
        .iter()
        .enumerate()
        .filter(|(_, mr)| !known.contains_key(&mr.id) && wanted(mr))
        .filter_map(|(i, mr)| {
            let repo = parse_project_path(&mr.repo)?;
            Some((
                i,
                format!("{}/merge_requests/{}", project_api_path(&repo), mr.number),
            ))
        })
        .take(limit)
        .collect();
    let read = requests.len();
    let details: Vec<(usize, Result<Value, GitlabError>)> =
        stream::iter(requests.into_iter().map(|(i, path)| {
            let request = fetch(path);
            async move { (i, request.await) }
        }))
        .buffer_unordered(PARALLEL_PIPELINE_CHECKS)
        .collect()
        .await;
    for (i, detail) in details {
        let id = mrs[i].id.clone();
        let status = match detail {
            Ok(v) => ci_status(v.pointer("/head_pipeline/status").and_then(Value::as_str)).into(),
            Err(_) => match cached.get(&id) {
                Some(status) => status.clone(),
                None => continue,
            },
        };
        known.insert(id, status);
    }
    for mr in mrs {
        if let Some(status) = known.get(&mr.id) {
            mr.ci_status = Some(status.clone());
        }
    }
    read
}

const PARALLEL_SCOPES: usize = 4;

/// One cached MR listing.
enum Scope {
    Mine,
    /// GitLab lists review requests across every project, so this needs no
    /// favorites (unlike Bitbucket).
    NeedsReview,
    /// What I merged lately, so a ticket still shows its MR while it is tested.
    Merged,
    Favorite(RepositoryName),
}

impl Scope {
    fn bucket(&self) -> &str {
        match self {
            Scope::Mine => "mine",
            Scope::NeedsReview => "needs_review",
            Scope::Merged => "merged",
            Scope::Favorite(repo) => &repo.scope,
        }
    }

    async fn list<F, Fut>(
        &self,
        viewer: &Viewer,
        fetch: &F,
    ) -> Result<(Vec<ParsedPr>, bool), GitlabError>
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<Value, GitlabError>>,
    {
        match self {
            Scope::Mine => fetch_mrs(mine_path, fetch, PER_SCOPE_CAP).await,
            Scope::NeedsReview => {
                let (mut mrs, truncated) =
                    fetch_mrs(|p| review_requests_path(viewer, p), fetch, PER_SCOPE_CAP).await?;
                mrs.retain(|m| {
                    !m.author_login
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(&viewer.username))
                });
                Ok((mrs, truncated))
            }
            Scope::Merged => Ok((parse_mr_page(&fetch(MERGED_PATH.into()).await?)?, false)),
            Scope::Favorite(repo) => {
                fetch_mrs(|p| repo_mrs_path(repo, p), fetch, PER_SCOPE_CAP).await
            }
        }
    }
}

pub async fn sync_gitlab_mrs_logic<F, Fut>(
    pool: &SqlitePool,
    generation: &AtomicU64,
    now: String,
    fetch: F,
) -> Result<Vec<BucketSyncResult>, CmdError>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, GitlabError>>,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let viewer = parse_viewer(&fetch(VIEWER_PATH.into()).await?)?;
    changed(generation, gen0)?;
    let db = |_| CmdError::Internal;

    let cached = gdb::pipelines(pool).await.map_err(db)?;
    let tickets = crate::db::jira::identifiers(pool).await.map_err(db)?;
    let mut scopes = vec![Scope::Mine, Scope::NeedsReview, Scope::Merged];
    let favorites = ch::load_favorites(pool, GITLAB).await.map_err(db)?;
    scopes.extend(
        favorites
            .iter()
            .filter_map(|f| parse_project_path(f))
            .map(Scope::Favorite),
    );

    // Every scope is its own listing, so several are read at once.
    let listed: Vec<(Scope, Result<(Vec<ParsedPr>, bool), GitlabError>)> =
        stream::iter(scopes.into_iter().map(|scope| {
            let (viewer, fetch) = (&viewer, &fetch);
            async move {
                let mrs = scope.list(viewer, fetch).await;
                (scope, mrs)
            }
        }))
        .buffered(PARALLEL_SCOPES)
        .collect()
        .await;

    let mut results = Vec::new();
    let mut known = Pipelines::new();
    let mut favorite_checks = PIPELINE_CHECKS;
    let names_ticket = |mr: &ParsedPr| {
        let (branch, title) = (mr.branch.as_deref(), mr.title.as_deref());
        issue_keys(branch.unwrap_or(""), title.unwrap_or(""))
            .iter()
            .any(|key| tickets.contains(key))
    };
    for (scope, listing) in listed {
        let bucket = scope.bucket();
        let (mut mrs, truncated) = match listing {
            Ok(listing) => listing,
            Err(e) => {
                results.push(outcome(bucket, Err(&e)));
                continue;
            }
        };
        match scope {
            Scope::Mine | Scope::NeedsReview => {
                add_pipelines(
                    &mut mrs,
                    &mut known,
                    &cached,
                    PIPELINE_CHECKS,
                    |_| true,
                    &fetch,
                )
                .await;
            }
            // A whole project's MRs are too many to read, but the ones behind a
            // ticket show their pipeline there.
            Scope::Favorite(_) => {
                favorite_checks -= add_pipelines(
                    &mut mrs,
                    &mut known,
                    &cached,
                    favorite_checks,
                    names_ticket,
                    &fetch,
                )
                .await;
            }
            Scope::Merged => {}
        }
        changed(generation, gen0)?;
        ch::replace_scope(pool, GITLAB, bucket, &mrs, &now, truncated)
            .await
            .map_err(db)?;
        results.push(outcome(bucket, Ok(truncated)));
    }
    Ok(results)
}

pub async fn list_gitlab_mrs_logic(
    pool: &SqlitePool,
    include_tracker: bool,
) -> Result<PrDashboard, CmdError> {
    let db = |_| CmdError::Internal;
    Ok(PrDashboard {
        prs: ch::list_rows(pool, GITLAB, include_tracker)
            .await
            .map_err(db)?,
        meta: ch::load_meta(pool, GITLAB).await.map_err(db)?,
        favorite_repos: ch::load_favorites(pool, GITLAB).await.map_err(db)?,
    })
}

pub async fn set_gitlab_repo_favorite_logic(
    pool: &SqlitePool,
    repo: String,
    favorite: bool,
) -> Result<Vec<String>, CmdError> {
    let repo = parse_project_path(&repo).ok_or(CmdError::InvalidInput)?;
    ch::set_favorite(pool, GITLAB, &repo, favorite)
        .await
        .map_err(|_| CmdError::Internal)
}

pub async fn list_gitlab_repositories_logic<F, Fut>(
    generation: &AtomicU64,
    fetch: F,
) -> Result<RepositoryCatalog, CmdError>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, GitlabError>>,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let mut repositories = Vec::new();
    let mut seen = HashSet::new();
    let mut truncated = false;
    for page_no in 1..=CATALOG_MAX_PAGES {
        let page = fetch(catalog_path(page_no)).await?;
        changed(generation, gen0)?;
        let len = page_items(&page)?.len();
        for name in parse_catalog_page(&page)? {
            if seen.insert(name.to_ascii_lowercase()) {
                repositories.push(name);
            }
        }
        if len < PAGE_LEN {
            break;
        }
        truncated = page_no == CATALOG_MAX_PAGES;
    }
    repositories.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    Ok(RepositoryCatalog {
        repositories,
        truncated,
    })
}

pub async fn get_gitlab_mr_detail_logic<F, Fut>(
    generation: &AtomicU64,
    repo: String,
    number: i64,
    fetch: F,
) -> Result<PrDetail, CmdError>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, GitlabError>>,
{
    let repo = parse_project_path(&repo).ok_or(CmdError::InvalidInput)?;
    let DetailPaths {
        mr: mr_path,
        notes,
        commits,
        diffs,
        approvals: approvals_path,
    } = detail_paths(&repo, number).map_err(|_| CmdError::InvalidInput)?;
    let gen0 = generation.load(Ordering::SeqCst);
    let mr = fetch(mr_path).await?;
    let jobs = async {
        match head_pipeline_id(&mr) {
            Some(id) => fetch(jobs_path(&repo, id)).await,
            None => Ok(json!([])),
        }
    };
    // Approvals may be unavailable on a given instance or plan; that must not
    // hide the rest of the detail.
    let approvals = async {
        match fetch(approvals_path).await {
            Err(GitlabError::Api) => Ok(json!({})),
            other => other,
        }
    };
    let (notes, commits, diffs, approvals, jobs) =
        tokio::try_join!(fetch(notes), fetch(commits), fetch(diffs), approvals, jobs)?;
    changed(generation, gen0)?;
    Ok(parse_mr_detail(&DetailPages {
        mr,
        notes,
        commits,
        diffs,
        approvals,
        jobs,
    })?)
}

pub async fn get_gitlab_mr_diff_logic<F, Fut>(
    generation: &AtomicU64,
    repo: String,
    number: i64,
    fetch: F,
) -> Result<PrDiff, CmdError>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, GitlabError>>,
{
    let repo = parse_project_path(&repo).ok_or(CmdError::InvalidInput)?;
    let first_path = diffs_path(&repo, number, 1).map_err(|_| CmdError::InvalidInput)?;
    let mr_path = detail_paths(&repo, number)
        .map_err(|_| CmdError::InvalidInput)?
        .mr;
    let gen0 = generation.load(Ordering::SeqCst);
    // The MR supplies the page URL each file links to.
    let (mr, mut page) = tokio::try_join!(fetch(mr_path), fetch(first_path))?;
    let web_url = str_at(&mr, "web_url").ok_or(GitlabError::Malformed)?;
    let mut files = Vec::new();
    let mut truncated = false;
    for page_no in 1..=DIFF_MAX_PAGES {
        let len = page_items(&page)?.len();
        files.extend(parse_diff_page(&page, &web_url)?);
        if len < PAGE_LEN {
            break;
        }
        if page_no == DIFF_MAX_PAGES {
            truncated = true;
            break;
        }
        page = fetch(diffs_path(&repo, number, page_no + 1)?).await?;
    }
    changed(generation, gen0)?;
    Ok(build_diff(&repo, number, files, truncated))
}

/// Read the saved GitLab token off the async executor; invalid/blank entries
/// count as absent.
pub async fn load_token(store: Arc<dyn SecretStore>) -> Result<Option<String>, CmdError> {
    tokio::task::spawn_blocking(move || store.get(GITLAB_TOKEN_ACCOUNT))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)
        .map(|t| t.filter(|s| valid_token(s)))
}

/// Read the saved GitLab host, defaulting to `gitlab.com`.
pub async fn chosen_host_or_default(pool: &SqlitePool) -> Result<String, CmdError> {
    Ok(gdb::load_host(pool)
        .await
        .map_err(|_| CmdError::Internal)?
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| DEFAULT_HOST.to_string()))
}

/// Read host and token once per command. Callers that already hold `gl.lock`
/// call this under it; others lock briefly around it so host and token always
/// come from the same committed pair.
pub async fn load_connection(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
) -> Result<(String, String), CmdError> {
    let host = chosen_host_or_default(pool).await?;
    let token = load_token(store)
        .await?
        .ok_or(CmdError::GitlabNotConfigured)?;
    Ok((host, token))
}

/// Validate host + token and verify them against `GET user` on THAT host first;
/// if verification fails, save nothing and return the error. Then under `lock`:
/// delete the old token, wipe cache + save host (`switch_host`), bump the
/// generation, and store the new token. A crash or keychain failure in between
/// leaves GitLab signed out, never pairing an old token with a new host.
pub async fn set_gitlab_connection_logic<F, Fut>(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
    lock: &tokio::sync::Mutex<()>,
    generation: &AtomicU64,
    host: Option<String>,
    token: String,
    verify: F,
) -> Result<GitlabStatus, CmdError>
where
    F: FnOnce(String, String) -> Fut,
    Fut: Future<Output = Result<Value, GitlabError>>,
{
    let host = normalize_host(host.as_deref()).map_err(|_| CmdError::InvalidInput)?;
    let token = token.trim().to_string();
    if !valid_token(&token) {
        return Err(CmdError::InvalidInput);
    }
    let viewer = parse_viewer(&verify(host.clone(), token.clone()).await?)?;

    let _g = lock.lock().await;
    let del_store = store.clone();
    tokio::task::spawn_blocking(move || del_store.delete(GITLAB_TOKEN_ACCOUNT))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?;
    let saved_host = (host != DEFAULT_HOST).then_some(host.as_str());
    gdb::switch_host(pool, saved_host)
        .await
        .map_err(|_| CmdError::Internal)?;
    generation.fetch_add(1, Ordering::SeqCst);
    let set_store = store;
    tokio::task::spawn_blocking(move || set_store.set(GITLAB_TOKEN_ACCOUNT, &token))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?;
    Ok(GitlabStatus::Connected {
        login: viewer.username,
        host,
    })
}

/// Delete the saved token, wipe the GitLab cache, and bump the generation.
pub async fn clear_gitlab_connection_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
    generation: &AtomicU64,
) -> Result<(), CmdError> {
    tokio::task::spawn_blocking(move || store.delete(GITLAB_TOKEN_ACCOUNT))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?;
    gdb::wipe_gitlab_cache(pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    generation.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

fn now_iso() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

#[tauri::command]
pub async fn get_gitlab_status(state: State<'_, AppState>) -> Result<GitlabStatus, CmdError> {
    state.require(crate::modules::ModuleId::Gitlab)?;
    let gl = &state.gitlab;
    let (host, token) = {
        let _g = gl.lock.lock().await;
        (
            chosen_host_or_default(&state.pool).await?,
            load_token(state.secret_store.clone()).await?,
        )
    };
    let Some(token) = token else {
        return Ok(compute_gitlab_status(host, None));
    };
    let user = gl.client.get_json(&host, &token, VIEWER_PATH).await;
    Ok(compute_gitlab_status(host, Some(user)))
}

#[tauri::command]
pub async fn set_gitlab_connection(
    state: State<'_, AppState>,
    host: Option<String>,
    token: String,
) -> Result<GitlabStatus, CmdError> {
    state.require(crate::modules::ModuleId::Gitlab)?;
    let gl = &state.gitlab;
    let client = gl.client.clone();
    set_gitlab_connection_logic(
        state.secret_store.clone(),
        &state.pool,
        &gl.lock,
        &gl.generation,
        host,
        token,
        move |h, t| async move { client.get_json(&h, &t, VIEWER_PATH).await },
    )
    .await
}

#[tauri::command]
pub async fn clear_gitlab_connection(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Gitlab)?;
    let gl = &state.gitlab;
    let _g = gl.lock.lock().await;
    clear_gitlab_connection_logic(state.secret_store.clone(), &state.pool, &gl.generation).await
}

#[tauri::command]
pub async fn sync_gitlab_mrs(
    state: State<'_, AppState>,
) -> Result<Vec<BucketSyncResult>, CmdError> {
    state.require(crate::modules::ModuleId::Gitlab)?;
    let gl = &state.gitlab;
    let _g = gl.lock.lock().await;
    let (host, token) = load_connection(state.secret_store.clone(), &state.pool).await?;
    sync_gitlab_mrs_logic(
        &state.pool,
        &gl.generation,
        now_iso(),
        api_fetcher(&gl.client, host, token),
    )
    .await
}

#[tauri::command]
pub async fn list_gitlab_mrs(state: State<'_, AppState>) -> Result<PrDashboard, CmdError> {
    state.require(crate::modules::ModuleId::Gitlab)?;
    let include_tracker = state.capability(crate::modules::Capability::Tracker);
    let mut dashboard = list_gitlab_mrs_logic(&state.pool, include_tracker).await?;
    link_jira_if_on(&state, &mut dashboard.prs).await?;
    Ok(dashboard)
}

#[tauri::command]
pub async fn set_gitlab_repo_favorite(
    state: State<'_, AppState>,
    repo: String,
    favorite: bool,
) -> Result<Vec<String>, CmdError> {
    state.require(crate::modules::ModuleId::Gitlab)?;
    let _g = state.gitlab.lock.lock().await;
    set_gitlab_repo_favorite_logic(&state.pool, repo, favorite).await
}

#[tauri::command]
pub async fn list_gitlab_repositories(
    state: State<'_, AppState>,
) -> Result<RepositoryCatalog, CmdError> {
    state.require(crate::modules::ModuleId::Gitlab)?;
    let gl = &state.gitlab;
    let (host, token) = {
        let _g = gl.lock.lock().await;
        load_connection(state.secret_store.clone(), &state.pool).await?
    };
    list_gitlab_repositories_logic(&gl.generation, api_fetcher(&gl.client, host, token)).await
}

#[tauri::command]
pub async fn get_gitlab_mr_detail(
    state: State<'_, AppState>,
    repo: String,
    number: i64,
) -> Result<PrDetail, CmdError> {
    state.require(crate::modules::ModuleId::Gitlab)?;
    let gl = &state.gitlab;
    let (host, token) = {
        let _g = gl.lock.lock().await;
        load_connection(state.secret_store.clone(), &state.pool).await?
    };
    get_gitlab_mr_detail_logic(
        &gl.generation,
        repo,
        number,
        api_fetcher(&gl.client, host, token),
    )
    .await
}

#[tauri::command]
pub async fn get_gitlab_mr_diff(
    state: State<'_, AppState>,
    repo: String,
    number: i64,
) -> Result<PrDiff, CmdError> {
    state.require(crate::modules::ModuleId::Gitlab)?;
    let gl = &state.gitlab;
    let (host, token) = {
        let _g = gl.lock.lock().await;
        load_connection(state.secret_store.clone(), &state.pool).await?
    };
    get_gitlab_mr_diff_logic(
        &gl.generation,
        repo,
        number,
        api_fetcher(&gl.client, host, token),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitlab::mrs::tests::{mr_json, user};

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn reviewer_me(mut mr: Value) -> Value {
        mr["reviewers"] = json!([user("me")]);
        mr
    }

    /// A fake GitLab: the viewer, one authored MR, a review request (plus one the
    /// viewer authored), and one favorite project with an MR.
    fn fake_api(path: &str) -> Result<Value, GitlabError> {
        if path == "user" {
            return Ok(user("me"));
        }
        if path == MERGED_PATH {
            let mut merged = mr_json(9, "acme/web");
            merged["merged_at"] = json!("2026-10-26T10:00:00.000Z");
            return Ok(json!([merged]));
        }
        if path.starts_with("merge_requests?scope=created_by_me") {
            return Ok(json!([mr_json(1, "acme/web")]));
        }
        if path.starts_with("merge_requests?scope=all&reviewer_username=me&") {
            let mut own = reviewer_me(mr_json(3, "acme/web"));
            own["author"] = user("me");
            return Ok(json!([reviewer_me(mr_json(2, "acme/platform/api")), own]));
        }
        if path.starts_with("projects/acme%2Fplatform%2Fapi/merge_requests?") {
            return Ok(json!([
                reviewer_me(mr_json(2, "acme/platform/api")),
                mr_json(4, "acme/platform/api")
            ]));
        }
        Err(GitlabError::Api)
    }

    async fn run_sync(
        pool: &SqlitePool,
        api: impl Fn(&str) -> Result<Value, GitlabError>,
    ) -> Vec<BucketSyncResult> {
        let generation = AtomicU64::new(0);
        sync_gitlab_mrs_logic(pool, &generation, "now".into(), |p: String| {
            let r = api(&p);
            async move { r }
        })
        .await
        .unwrap()
    }

    fn ids_in(rows: &[ch::PrRow], bucket: &str) -> Vec<String> {
        rows.iter()
            .filter(|r| r.bucket == bucket)
            .map(|r| r.id.clone())
            .collect()
    }

    #[tokio::test]
    async fn sync_fills_mine_review_requests_and_favorites() {
        let (_d, pool) = pool().await;
        set_gitlab_repo_favorite_logic(&pool, "acme/platform/api".into(), true)
            .await
            .unwrap();
        let results = run_sync(&pool, fake_api).await;
        assert!(results.iter().all(|r| r.ok), "{results:?}");
        let buckets: Vec<_> = results.iter().map(|r| r.bucket.as_str()).collect();
        assert_eq!(
            buckets,
            ["mine", "needs_review", "merged", "repo:acme/platform/api"]
        );

        let dash = list_gitlab_mrs_logic(&pool, false).await.unwrap();
        assert_eq!(ids_in(&dash.prs, "mine"), ["acme/web#1"]);
        assert_eq!(ids_in(&dash.prs, "merged"), ["acme/web#9"]);
        // The viewer's own MR is not a review request.
        assert_eq!(ids_in(&dash.prs, "needs_review"), ["acme/platform/api#2"]);
        assert_eq!(
            dash.prs
                .iter()
                .filter(|r| r.bucket.starts_with("repo:"))
                .count(),
            2
        );
        assert_eq!(dash.favorite_repos, ["acme/platform/api"]);
        assert_eq!(dash.meta.len(), 4);
    }

    #[tokio::test]
    async fn one_failing_scope_keeps_its_cache_and_names_the_reason() {
        let (_d, pool) = pool().await;
        run_sync(&pool, fake_api).await;
        let results = run_sync(&pool, |p| {
            if p.starts_with("merge_requests?scope=all") {
                Err(GitlabError::NotLoggedIn)
            } else {
                fake_api(p)
            }
        })
        .await;
        let review = results.iter().find(|r| r.bucket == "needs_review").unwrap();
        assert!(!review.ok);
        assert_eq!(review.reason.as_deref(), Some("token rejected"));
        assert!(results.iter().find(|r| r.bucket == "mine").unwrap().ok);
        // The previous needs_review rows survive the failed refresh.
        let dash = list_gitlab_mrs_logic(&pool, false).await.unwrap();
        assert_eq!(ids_in(&dash.prs, "needs_review"), ["acme/platform/api#2"]);
    }

    #[tokio::test]
    async fn a_failing_viewer_call_fails_the_sync_with_a_sanitized_error() {
        let (_d, pool) = pool().await;
        let generation = AtomicU64::new(0);
        let err = sync_gitlab_mrs_logic(&pool, &generation, "now".into(), |_p: String| async {
            Err(GitlabError::NotLoggedIn)
        })
        .await
        .unwrap_err();
        assert!(matches!(err, CmdError::GitlabRejected));
        assert_eq!(
            CmdError::GitlabNotConfigured.to_string(),
            "Connect GitLab in Settings first."
        );
        assert_eq!(
            CmdError::from(GitlabError::NotLoggedIn).to_string(),
            "GitLab rejected the token. Save a new one in Settings."
        );
    }

    #[tokio::test]
    async fn listing_is_capped_and_bounded() {
        // A server that never runs dry: every page is full of new MRs.
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let fetch = |_p: String| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let page: Vec<Value> = (0..PAGE_LEN as i64)
                .map(|i| mr_json(n as i64 * 1000 + i + 1, "a/b"))
                .collect();
            async move { Ok(Value::Array(page)) }
        };
        let (mrs, truncated) = fetch_mrs(mine_path, &fetch, PER_SCOPE_CAP).await.unwrap();
        assert_eq!(mrs.len(), PER_SCOPE_CAP);
        assert!(truncated);
        assert_eq!(calls.load(Ordering::SeqCst), PER_SCOPE_CAP / PAGE_LEN);

        // A short first page ends the listing without truncation.
        let short = |_p: String| async { Ok(json!([mr_json(1, "a/b")])) };
        let (mrs, truncated) = fetch_mrs(mine_path, &short, PER_SCOPE_CAP).await.unwrap();
        assert_eq!((mrs.len(), truncated), (1, false));
    }

    #[tokio::test]
    async fn favorites_validate_nested_project_paths() {
        let (_d, pool) = pool().await;
        assert!(set_gitlab_repo_favorite_logic(&pool, "a/../b".into(), true)
            .await
            .is_err());
        assert!(set_gitlab_repo_favorite_logic(&pool, "solo".into(), true)
            .await
            .is_err());
        assert_eq!(
            set_gitlab_repo_favorite_logic(&pool, "g/s/p".into(), true)
                .await
                .unwrap(),
            ["g/s/p"]
        );
    }

    #[tokio::test]
    async fn repository_catalog_dedupes_sorts_and_flags_the_page_budget() {
        let generation = AtomicU64::new(0);
        let page = |_p: String| async {
            Ok(json!([
                { "path_with_namespace": "zed/api" },
                { "path_with_namespace": "Acme/platform/web" },
                { "path_with_namespace": "acme/platform/web" }
            ]))
        };
        let cat = list_gitlab_repositories_logic(&generation, page)
            .await
            .unwrap();
        assert_eq!(cat.repositories, ["Acme/platform/web", "zed/api"]);
        assert!(!cat.truncated);

        let full = |_p: String| async {
            let items: Vec<Value> = (0..PAGE_LEN)
                .map(|i| json!({ "path_with_namespace": format!("g/p{i}") }))
                .collect();
            Ok(Value::Array(items))
        };
        let cat = list_gitlab_repositories_logic(&generation, full)
            .await
            .unwrap();
        assert!(cat.truncated);
    }

    fn detail_api(path: &str) -> Result<Value, GitlabError> {
        let base = "projects/acme%2Fplatform%2Fapi/merge_requests/7";
        let mut mr = mr_json(7, "acme/platform/api");
        mr["head_pipeline"] = json!({ "id": 55, "status": "success" });
        match path {
            p if p == base => Ok(mr),
            p if p.starts_with(&format!("{base}/notes")) => Ok(json!([])),
            p if p.starts_with(&format!("{base}/commits")) => Ok(json!([])),
            p if p.starts_with(&format!("{base}/diffs")) => Ok(json!([
                { "old_path": "a", "new_path": "a", "diff": "@@ -1 +1 @@\n-x\n+y\n" }
            ])),
            p if p == format!("{base}/approvals") => Err(GitlabError::Api),
            p if p.starts_with("projects/acme%2Fplatform%2Fapi/pipelines/55/jobs") => {
                Ok(json!([{ "name": "test", "status": "success" }]))
            }
            _ => Err(GitlabError::Malformed),
        }
    }

    #[tokio::test]
    async fn detail_and_diff_read_through_encoded_project_paths() {
        let generation = AtomicU64::new(0);
        let fetch = |p: String| {
            let r = detail_api(&p);
            async move { r }
        };
        let detail = get_gitlab_mr_detail_logic(&generation, "acme/platform/api".into(), 7, fetch)
            .await
            .unwrap();
        // Approvals failing with an API error degrades, it doesn't fail the view.
        assert!(detail.reviews.is_empty());
        assert_eq!(detail.checks.len(), 1);
        assert_eq!(detail.files.len(), 1);

        let diff = get_gitlab_mr_diff_logic(&generation, "acme/platform/api".into(), 7, fetch)
            .await
            .unwrap();
        assert_eq!((diff.total_files, diff.truncated), (1, false));
        assert_eq!(
            diff.files[0].blob_url.as_deref(),
            Some("https://gitlab.com/acme/platform/api/-/merge_requests/7/diffs")
        );

        for bad in ["../x", "solo", "a/b c"] {
            assert!(matches!(
                get_gitlab_mr_detail_logic(&generation, bad.into(), 7, fetch).await,
                Err(CmdError::InvalidInput)
            ));
        }
        assert!(matches!(
            get_gitlab_mr_diff_logic(&generation, "a/b".into(), 0, fetch).await,
            Err(CmdError::InvalidInput)
        ));
    }

    #[tokio::test]
    async fn a_late_result_after_a_wipe_is_dropped() {
        let generation = AtomicU64::new(0);
        let fetch = |p: String| {
            generation.fetch_add(1, Ordering::SeqCst); // the module is wiped mid-flight
            let r = detail_api(&p);
            async move { r }
        };
        assert!(matches!(
            get_gitlab_mr_detail_logic(&generation, "acme/platform/api".into(), 7, fetch).await,
            Err(CmdError::WorkspaceChanged)
        ));
    }

    #[test]
    fn status_distinguishes_missing_token_rejected_offline_and_connected() {
        let host = "git.example.com".to_string();
        assert_eq!(
            compute_gitlab_status(host.clone(), None),
            GitlabStatus::NotConfigured { host: host.clone() }
        );
        assert_eq!(
            compute_gitlab_status(host.clone(), Some(Ok(user("me")))),
            GitlabStatus::Connected {
                login: "me".into(),
                host: host.clone()
            }
        );
        assert_eq!(
            compute_gitlab_status(host.clone(), Some(Err(GitlabError::NotLoggedIn))),
            GitlabStatus::Rejected { host: host.clone() }
        );
        assert_eq!(
            compute_gitlab_status(host.clone(), Some(Err(GitlabError::Network))),
            GitlabStatus::Unverified { host: host.clone() }
        );
        assert_eq!(
            compute_gitlab_status(host.clone(), Some(Ok(json!({})))),
            GitlabStatus::Unverified { host: host.clone() }
        );

        let wire = serde_json::to_value(compute_gitlab_status(DEFAULT_HOST.into(), None)).unwrap();
        assert_eq!(
            wire,
            json!({ "state": "not_configured", "host": "gitlab.com" })
        );
    }

    #[tokio::test]
    async fn no_token_is_not_configured_without_a_request() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> =
            Arc::new(crate::secrets::fake::FakeSecretStore::default());
        assert!(matches!(
            load_connection(store.clone(), &pool).await,
            Err(CmdError::GitlabNotConfigured)
        ));
        // Upgrade with only the old host saved simply reports NotConfigured with that host.
        crate::db::save_setting(&pool, gdb::GITLAB_HOST_KEY, "git.example.com")
            .await
            .unwrap();
        assert_eq!(
            chosen_host_or_default(&pool).await.unwrap(),
            "git.example.com"
        );
        assert_eq!(
            compute_gitlab_status(chosen_host_or_default(&pool).await.unwrap(), None),
            GitlabStatus::NotConfigured {
                host: "git.example.com".into()
            }
        );
    }

    #[tokio::test]
    async fn failed_connection_check_saves_nothing() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> =
            Arc::new(crate::secrets::fake::FakeSecretStore::default());
        let lock = tokio::sync::Mutex::new(());
        let generation = AtomicU64::new(0);
        store.set(GITLAB_TOKEN_ACCOUNT, "old-tok").unwrap();
        gdb::switch_host(&pool, Some("old.example.com"))
            .await
            .unwrap();
        run_sync(&pool, fake_api).await;

        let err = set_gitlab_connection_logic(
            store.clone(),
            &pool,
            &lock,
            &generation,
            Some("https://new.example.com/".into()),
            "bad-tok".into(),
            |h, t| async move {
                assert_eq!(h, "new.example.com");
                assert_eq!(t, "bad-tok");
                Err(GitlabError::NotLoggedIn)
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, CmdError::GitlabRejected));
        assert_eq!(
            store.get(GITLAB_TOKEN_ACCOUNT).unwrap().as_deref(),
            Some("old-tok")
        );
        assert_eq!(
            gdb::load_host(&pool).await.unwrap().as_deref(),
            Some("old.example.com")
        );
        assert_eq!(generation.load(Ordering::SeqCst), 0);
        assert!(!list_gitlab_mrs_logic(&pool, false)
            .await
            .unwrap()
            .prs
            .is_empty());

        // Invalid host or token never calls verify.
        for (bad_host, bad_tok) in [
            (Some("http://gitlab.com"), "ok-tok"),
            (Some("a b"), "ok-tok"),
            (None, "   "),
            (None, "has space"),
        ] {
            let err = set_gitlab_connection_logic(
                store.clone(),
                &pool,
                &lock,
                &generation,
                bad_host.map(str::to_string),
                bad_tok.into(),
                |_, _| async { panic!("invalid input must not call GitLab") },
            )
            .await
            .unwrap_err();
            assert!(matches!(err, CmdError::InvalidInput));
        }
    }

    #[tokio::test]
    async fn switching_host_verifies_new_token_resets_cache_and_never_sends_old_token() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> =
            Arc::new(crate::secrets::fake::FakeSecretStore::default());
        let lock = tokio::sync::Mutex::new(());
        let generation = AtomicU64::new(0);
        store.set(GITLAB_TOKEN_ACCOUNT, "old-secret").unwrap();
        gdb::switch_host(&pool, Some("old.example.com"))
            .await
            .unwrap();
        run_sync(&pool, fake_api).await;

        let status = set_gitlab_connection_logic(
            store.clone(),
            &pool,
            &lock,
            &generation,
            Some("  HTTPS://Git.Example.com/ ".into()),
            "  new-secret  ".into(),
            |h, t| async move {
                assert_eq!(h, "git.example.com");
                assert_eq!(t, "new-secret");
                assert_ne!(t, "old-secret");
                Ok(user("alice"))
            },
        )
        .await
        .unwrap();
        assert_eq!(
            status,
            GitlabStatus::Connected {
                login: "alice".into(),
                host: "git.example.com".into()
            }
        );
        assert_eq!(generation.load(Ordering::SeqCst), 1);
        assert!(list_gitlab_mrs_logic(&pool, false)
            .await
            .unwrap()
            .prs
            .is_empty());
        assert_eq!(
            gdb::load_host(&pool).await.unwrap().as_deref(),
            Some("git.example.com")
        );
        assert_eq!(
            store.get(GITLAB_TOKEN_ACCOUNT).unwrap().as_deref(),
            Some("new-secret")
        );

        // Switching back to gitlab.com leaves the setting absent.
        set_gitlab_connection_logic(
            store.clone(),
            &pool,
            &lock,
            &generation,
            Some("  ".into()),
            "cloud-secret".into(),
            |h, _| async move {
                assert_eq!(h, DEFAULT_HOST);
                Ok(user("alice"))
            },
        )
        .await
        .unwrap();
        assert_eq!(gdb::load_host(&pool).await.unwrap(), None);
        assert_eq!(chosen_host_or_default(&pool).await.unwrap(), DEFAULT_HOST);
    }

    struct FailingStore {
        inner: crate::secrets::fake::FakeSecretStore,
        ops: std::sync::Mutex<Vec<&'static str>>,
        fail_delete: bool,
        fail_set: bool,
    }

    impl SecretStore for FailingStore {
        fn get(&self, account: &str) -> Result<Option<String>, crate::secrets::SecretError> {
            self.inner.get(account)
        }
        fn set(&self, account: &str, secret: &str) -> Result<(), crate::secrets::SecretError> {
            self.ops.lock().unwrap().push("set");
            if self.fail_set {
                return Err(crate::secrets::SecretError::Backend);
            }
            self.inner.set(account, secret)
        }
        fn delete(&self, account: &str) -> Result<(), crate::secrets::SecretError> {
            self.ops.lock().unwrap().push("delete");
            if self.fail_delete {
                return Err(crate::secrets::SecretError::Backend);
            }
            self.inner.delete(account)
        }
    }

    #[tokio::test]
    async fn keychain_failure_order_never_pairs_old_token_with_new_host() {
        let (_d, pool) = pool().await;
        let lock = tokio::sync::Mutex::new(());
        let generation = AtomicU64::new(0);

        // 1. Delete fails: host and cache remain untouched, set is never called.
        let del_fail = Arc::new(FailingStore {
            inner: Default::default(),
            ops: Default::default(),
            fail_delete: true,
            fail_set: false,
        });
        del_fail.inner.set(GITLAB_TOKEN_ACCOUNT, "old-tok").unwrap();
        gdb::switch_host(&pool, Some("old.example.com"))
            .await
            .unwrap();
        let err = set_gitlab_connection_logic(
            del_fail.clone(),
            &pool,
            &lock,
            &generation,
            Some("new.example.com".into()),
            "new-tok".into(),
            |_, _| async { Ok(user("me")) },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, CmdError::SecretStore));
        assert_eq!(*del_fail.ops.lock().unwrap(), vec!["delete"]);
        assert_eq!(
            gdb::load_host(&pool).await.unwrap().as_deref(),
            Some("old.example.com")
        );
        assert_eq!(generation.load(Ordering::SeqCst), 0);

        // 2. Delete succeeds, set fails: old token is gone, host switched, signed out.
        let set_fail = Arc::new(FailingStore {
            inner: Default::default(),
            ops: Default::default(),
            fail_delete: false,
            fail_set: true,
        });
        set_fail.inner.set(GITLAB_TOKEN_ACCOUNT, "old-tok").unwrap();
        run_sync(&pool, fake_api).await;
        let err = set_gitlab_connection_logic(
            set_fail.clone(),
            &pool,
            &lock,
            &generation,
            Some("new.example.com".into()),
            "new-tok".into(),
            |_, _| async { Ok(user("me")) },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, CmdError::SecretStore));
        assert_eq!(*set_fail.ops.lock().unwrap(), vec!["delete", "set"]);
        assert_eq!(set_fail.get(GITLAB_TOKEN_ACCOUNT).unwrap(), None);
        assert_eq!(
            gdb::load_host(&pool).await.unwrap().as_deref(),
            Some("new.example.com")
        );
        assert_eq!(generation.load(Ordering::SeqCst), 1);
        assert!(list_gitlab_mrs_logic(&pool, false)
            .await
            .unwrap()
            .prs
            .is_empty());
    }

    #[tokio::test]
    async fn clearing_connection_deletes_token_wipes_cache_and_bumps_generation() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> =
            Arc::new(crate::secrets::fake::FakeSecretStore::default());
        let generation = AtomicU64::new(0);
        store.set(GITLAB_TOKEN_ACCOUNT, "tok").unwrap();
        gdb::switch_host(&pool, Some("git.example.com"))
            .await
            .unwrap();
        run_sync(&pool, fake_api).await;

        clear_gitlab_connection_logic(store.clone(), &pool, &generation)
            .await
            .unwrap();
        assert_eq!(store.get(GITLAB_TOKEN_ACCOUNT).unwrap(), None);
        assert_eq!(gdb::load_host(&pool).await.unwrap(), None);
        assert_eq!(generation.load(Ordering::SeqCst), 1);
        assert!(list_gitlab_mrs_logic(&pool, false)
            .await
            .unwrap()
            .prs
            .is_empty());
    }

    #[tokio::test]
    async fn a_failed_pipeline_read_keeps_the_last_known_status() {
        let mut mrs = vec![pipeline_mr(1), pipeline_mr(2), pipeline_mr(3)];
        let cached = Pipelines::from([("group/app#2".into(), "failure".into())]);
        let mut known = Pipelines::new();
        let read = add_pipelines(
            &mut mrs,
            &mut known,
            &cached,
            PIPELINE_CHECKS,
            |_| true,
            &|path: String| async move {
                if path.ends_with("/merge_requests/1") {
                    Ok(json!({"head_pipeline": {"status": "success"}}))
                } else {
                    Err(GitlabError::Server)
                }
            },
        )
        .await;
        assert_eq!(read, 3);
        let status = |i: usize| mrs[i].ci_status.as_deref();
        assert_eq!(status(0), Some("success"));
        assert_eq!(status(1), Some("failure"));
        assert_eq!(status(2), Some("none"));
    }

    #[tokio::test]
    async fn favorite_projects_read_pipelines_only_for_ticket_mrs_and_never_twice() {
        let (_d, pool) = pool().await;
        sqlx::query("INSERT INTO jira_issues (id, identifier, title, url, created_at, updated_at) VALUES ('jr_1','PROJ-5','x','u','t','t')")
            .execute(&pool).await.unwrap();
        set_gitlab_repo_favorite_logic(&pool, "acme/platform/api".into(), true)
            .await
            .unwrap();
        let reads = std::sync::Mutex::new(Vec::new());
        run_sync(&pool, |path| {
            let single = path.starts_with("projects/") && !path.contains('?');
            if single {
                reads.lock().unwrap().push(path.to_string());
                return Ok(json!({"head_pipeline": {"status": "failed"}}));
            }
            if path.starts_with("projects/") {
                let mut ticket = mr_json(5, "acme/platform/api");
                ticket["source_branch"] = json!("PROJ-5_login");
                let mut plain = mr_json(6, "acme/platform/api");
                plain["source_branch"] = json!("chore");
                return Ok(json!([mr_json(2, "acme/platform/api"), ticket, plain]));
            }
            fake_api(path)
        })
        .await;
        let mut numbers: Vec<String> = reads
            .into_inner()
            .unwrap()
            .iter()
            .map(|p| p.rsplit('/').next().unwrap().to_string())
            .collect();
        numbers.sort();
        // 1: mine, 2: my review (also in the project), 5: the ticket's MR.
        assert_eq!(numbers, ["1", "2", "5"]);

        let dash = list_gitlab_mrs_logic(&pool, false).await.unwrap();
        let in_project: Vec<_> = dash
            .prs
            .iter()
            .filter(|r| r.bucket.starts_with("repo:"))
            .map(|r| (r.number, r.ci_status.as_deref().unwrap()))
            .collect();
        assert!(in_project.contains(&(2, "failure")));
        assert!(in_project.contains(&(5, "failure")));
        assert!(in_project.contains(&(6, "none")));
    }

    #[tokio::test]
    async fn listings_overlap_instead_of_waiting_for_each_other() {
        let (_d, pool) = pool().await;
        let (now, most) = (AtomicU64::new(0), AtomicU64::new(0));
        let generation = AtomicU64::new(0);
        sync_gitlab_mrs_logic(&pool, &generation, "now".into(), |p: String| {
            let r = fake_api(&p);
            let (now, most) = (&now, &most);
            async move {
                most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                now.fetch_sub(1, Ordering::SeqCst);
                r
            }
        })
        .await
        .unwrap();
        // Mine, review requests and merged.
        assert_eq!(most.load(Ordering::SeqCst), 3);
    }

    fn pipeline_mr(number: i64) -> ParsedPr {
        ParsedPr {
            id: format!("group/app#{number}"),
            repo: "group/app".into(),
            number,
            title: None,
            draft: false,
            mergeable: None,
            ci_status: Some("none".into()),
            review_decision: None,
            author_login: None,
            author_avatar: None,
            comment_count: None,
            branch: None,
            base_branch: None,
            url: None,
            linear_identifier: None,
            updated_at: None,
            merged_at: None,
            additions: None,
            deletions: None,
            changed_files: None,
            reviewers: Vec::new(),
        }
    }
}
