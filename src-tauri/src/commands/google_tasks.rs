//! Google Tasks commands: sync into the SQLite cache and the editable tracker
//! (create, edit, tick, delete). Google stays the source of truth: a write goes
//! to Google first and the returned task is upserted into the cache. Wrappers
//! stay thin; the `_logic` fns take injected network closures.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;
use tauri::State;
use time::{Duration, OffsetDateTime};

use super::google::map_google_err;
use super::{AppState, CmdError};
use crate::db::google as google_db;
use crate::db::google_tasks::{self as gdb, Filters, NeutralStatus, TaskRow};
use crate::google::calendar;
use crate::google::client::{paginate, Paged};
use crate::google::tasks::{self, ParsedList, ParsedTask, TaskChange, TaskPatch};
use crate::google::{GoogleAccountHandle, GoogleError};
use crate::modules::ModuleId;

/// Pages read per request (100 per page).
const MAX_LIST_PAGES: usize = 10;
const MAX_TASK_PAGES: usize = 25;
/// A list is fully re-read at least this often, so a missed change never lingers.
const FULL_RESYNC_DAYS: i64 = 7;

fn internal(_: sqlx::Error) -> CmdError {
    CmdError::Internal
}

fn now_iso(now: OffsetDateTime) -> String {
    calendar::format_instant(now)
}

// ---- Sync -----------------------------------------------------------------

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TasksSyncSummary {
    pub lists: i64,
    pub tasks: i64,
}

/// `updatedMin` for an incremental read of a list, or `None` when it needs a
/// full read (never synced, or the last full read is older than a week).
fn updated_min(state: &gdb::ListSync, now: OffsetDateTime) -> Option<String> {
    let synced = state
        .synced_at
        .as_deref()
        .and_then(calendar::parse_instant)?;
    let full = state
        .full_synced_at
        .as_deref()
        .and_then(calendar::parse_instant)?;
    (now - full < Duration::days(FULL_RESYNC_DAYS))
        .then(|| calendar::format_instant(synced - Duration::minutes(1)))
}

/// Refresh the lists, then each list: incrementally (changed and deleted
/// tasks since the last read) when a recent full read exists, else everything.
/// A list the account can't read is skipped; auth, network and rate-limit
/// failures abort and keep the previous cache. A generation change (sign-out,
/// module disabled) discards the result.
pub async fn sync_tasks_logic<LL, LLF, FT, FTF>(
    pool: &SqlitePool,
    account_id: &str,
    generation: &AtomicU64,
    now: OffsetDateTime,
    list_lists: LL,
    fetch_tasks: FT,
) -> Result<TasksSyncSummary, CmdError>
where
    LL: FnOnce() -> LLF,
    LLF: Future<Output = Result<Vec<ParsedList>, GoogleError>>,
    FT: Fn(String, Option<String>) -> FTF,
    FTF: Future<Output = Result<Paged, GoogleError>>,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let lists = list_lists().await.map_err(map_google_err)?;
    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    gdb::upsert_lists(pool, &lists).await.map_err(internal)?;
    let states = gdb::list_sync_states(pool).await.map_err(internal)?;
    let stamp = now_iso(now);
    let mut count = 0;
    for st in &states {
        let min = updated_min(st, now);
        let full = min.is_none();
        let paged = match fetch_tasks(st.google_id.clone(), min).await {
            Ok(p) => p,
            // A list the account can't read (or an odd payload) is skipped.
            Err(
                GoogleError::Forbidden
                | GoogleError::NotFound
                | GoogleError::Malformed
                | GoogleError::Api(_),
            ) => continue,
            Err(e) => return Err(map_google_err(e)),
        };
        let mut upserts: Vec<ParsedTask> = Vec::new();
        let mut deletes: Vec<String> = Vec::new();
        for item in &paged.items {
            match tasks::task_change(item) {
                Some(TaskChange::Upsert(t)) => upserts.push(*t),
                Some(TaskChange::Delete(id)) => deletes.push(id),
                None => {}
            }
        }
        if generation.load(Ordering::SeqCst) != gen0 {
            return Err(CmdError::WorkspaceChanged);
        }
        count += upserts.len() as i64;
        gdb::apply_list_read(
            pool,
            &st.id,
            &upserts,
            &deletes,
            full,
            !paged.truncated,
            &stamp,
        )
        .await
        .map_err(internal)?;
    }
    google_db::save_sync_value(pool, account_id, gdb::SYNCED_AT_KEY, &stamp)
        .await
        .map_err(internal)?;
    Ok(TasksSyncSummary {
        lists: states.len() as i64,
        tasks: count,
    })
}

async fn tasks_account_id(pool: &SqlitePool) -> Result<String, CmdError> {
    google_db::accounts_for_service(pool, ModuleId::GoogleTasks)
        .await
        .map_err(internal)?
        .into_iter()
        .next()
        .map(|a| a.id)
        .ok_or(CmdError::GoogleNotConfigured)
}

async fn live_lists(handle: &GoogleAccountHandle) -> Result<Vec<ParsedList>, GoogleError> {
    let paged = paginate("items", MAX_LIST_PAGES, |t| async move {
        handle.get_json(&tasks::lists_url(t.as_deref())).await
    })
    .await?;
    Ok(tasks::parse_lists(&paged.items))
}

async fn live_tasks(
    handle: &GoogleAccountHandle,
    list_id: String,
    updated_min: Option<String>,
) -> Result<Paged, GoogleError> {
    paginate("items", MAX_TASK_PAGES, |t| {
        let url = tasks::tasks_url(&list_id, updated_min.as_deref(), t.as_deref());
        async move { handle.get_json(&url).await }
    })
    .await
}

// ---- Writes ---------------------------------------------------------------

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTaskInput {
    pub list_id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub status_id: Option<String>,
}

fn upserted(resp: &Value) -> Result<ParsedTask, CmdError> {
    match tasks::task_change(resp) {
        Some(TaskChange::Upsert(t)) => Ok(*t),
        _ => Err(CmdError::GoogleApi),
    }
}

async fn stored(pool: &SqlitePool, id: &str) -> Result<TaskRow, CmdError> {
    gdb::get_task(pool, id)
        .await
        .map_err(internal)?
        .ok_or(CmdError::InvalidInput)
}

/// Create a task (or sub-task) at Google, then cache what Google returned.
pub async fn create_task_logic<S, SF>(
    pool: &SqlitePool,
    generation: &AtomicU64,
    now: OffsetDateTime,
    input: CreateTaskInput,
    send: S,
) -> Result<TaskRow, CmdError>
where
    S: Fn(reqwest::Method, String, Option<Value>) -> SF,
    SF: Future<Output = Result<Value, GoogleError>>,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let list_gid = gdb::list_google_id(pool, &input.list_id)
        .await
        .map_err(internal)?
        .ok_or(CmdError::InvalidInput)?;
    let parent_gid = match &input.parent_id {
        Some(p) => {
            let r = gdb::task_ref(pool, p)
                .await
                .map_err(internal)?
                .ok_or(CmdError::InvalidInput)?;
            // Google nests one level, within a list.
            if r.list_id != input.list_id || r.parent_id.is_some() {
                return Err(CmdError::InvalidInput);
            }
            Some(r.google_id)
        }
        None => None,
    };
    let done = input
        .status_id
        .as_deref()
        .and_then(tasks::status_completed)
        .unwrap_or(false);
    let body = tasks::insert_body(
        &input.title,
        input.description.as_deref(),
        input.due_date.as_deref(),
        done,
    )
    .map_err(|_| CmdError::InvalidInput)?;
    let resp = send(
        reqwest::Method::POST,
        tasks::insert_url(&list_gid, parent_gid.as_deref()),
        Some(body),
    )
    .await
    .map_err(map_google_err)?;
    let task = upserted(&resp)?;
    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    gdb::upsert_task(pool, &input.list_id, &task, &now_iso(now))
        .await
        .map_err(internal)?;
    stored(pool, &tasks::app_id(&task.id)).await
}

/// Patch a task at Google, then cache what Google returned. A patch that
/// changes nothing Google Tasks has makes no request.
pub async fn update_task_logic<S, SF>(
    pool: &SqlitePool,
    generation: &AtomicU64,
    now: OffsetDateTime,
    id: &str,
    patch: TaskPatch,
    send: S,
) -> Result<TaskRow, CmdError>
where
    S: Fn(reqwest::Method, String, Option<Value>) -> SF,
    SF: Future<Output = Result<Value, GoogleError>>,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let r = gdb::task_ref(pool, id)
        .await
        .map_err(internal)?
        .ok_or(CmdError::InvalidInput)?;
    let body = tasks::patch_body(&patch).map_err(|_| CmdError::InvalidInput)?;
    if body.as_object().is_some_and(|o| o.is_empty()) {
        return stored(pool, id).await;
    }
    let resp = send(
        reqwest::Method::PATCH,
        tasks::task_url(&r.list_google_id, &r.google_id),
        Some(body),
    )
    .await
    .map_err(map_google_err)?;
    let task = upserted(&resp)?;
    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    gdb::upsert_task(pool, &r.list_id, &task, &now_iso(now))
        .await
        .map_err(internal)?;
    stored(pool, id).await
}

/// Delete a task at Google, then from the cache. A task already gone at
/// Google counts as deleted.
pub async fn delete_task_logic<S, SF>(
    pool: &SqlitePool,
    generation: &AtomicU64,
    id: &str,
    send: S,
) -> Result<(), CmdError>
where
    S: Fn(reqwest::Method, String, Option<Value>) -> SF,
    SF: Future<Output = Result<Value, GoogleError>>,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let r = gdb::task_ref(pool, id)
        .await
        .map_err(internal)?
        .ok_or(CmdError::InvalidInput)?;
    match send(
        reqwest::Method::DELETE,
        tasks::task_url(&r.list_google_id, &r.google_id),
        None,
    )
    .await
    {
        Ok(_) | Err(GoogleError::NotFound) => {}
        Err(e) => return Err(map_google_err(e)),
    }
    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    gdb::delete_task(pool, id).await.map_err(internal)
}

// ---- Reads ----------------------------------------------------------------

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ParentRef {
    pub id: String,
    pub identifier: String,
    pub title: String,
}

/// A task with what its detail view needs.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TaskDetail {
    #[serde(flatten)]
    pub task: TaskRow,
    pub statuses: Vec<NeutralStatus>,
    pub subtasks: Vec<TaskRow>,
    pub parent: Option<ParentRef>,
}

pub async fn detail_logic(pool: &SqlitePool, id: &str) -> Result<TaskDetail, CmdError> {
    let task = stored(pool, id).await?;
    let list = task.team_id.clone().unwrap_or_default();
    let statuses = gdb::statuses(pool)
        .await
        .map_err(internal)?
        .into_iter()
        .filter(|s| s.team_id == list)
        .collect();
    let subtasks = gdb::subtasks(pool, id).await.map_err(internal)?;
    let parent = match &task.parent_id {
        Some(p) => gdb::get_task(pool, p)
            .await
            .map_err(internal)?
            .map(|p| ParentRef {
                id: p.id,
                identifier: p.identifier,
                title: p.title,
            }),
        None => None,
    };
    Ok(TaskDetail {
        task,
        statuses,
        subtasks,
        parent,
    })
}

#[derive(Serialize, Debug, PartialEq)]
pub struct ProjectOption {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Debug)]
pub struct FilterOptions {
    pub teams: Vec<gdb::TeamOption>,
    /// Google Tasks has no projects.
    pub projects: Vec<ProjectOption>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarArgs {
    pub start: String,
    pub end: String,
    #[serde(flatten)]
    pub filters: Filters,
}

// ---- Tauri commands -------------------------------------------------------

#[tauri::command]
pub async fn sync_google_tasks(state: State<'_, AppState>) -> Result<TasksSyncSummary, CmdError> {
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    let _g = state.google.tasks_lock.lock().await;
    // It may have been turned off while this waited for the lock.
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    let aid = tasks_account_id(&state.pool).await?;
    let handle = state.google.account(&aid);
    let h = handle.as_ref();
    sync_tasks_logic(
        &state.pool,
        &aid,
        &state.google.tasks_generation,
        OffsetDateTime::now_utc(),
        || live_lists(h),
        |list, min| live_tasks(h, list, min),
    )
    .await
}

#[tauri::command]
pub async fn list_google_tasks(
    state: State<'_, AppState>,
    args: Filters,
) -> Result<Vec<TaskRow>, CmdError> {
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    gdb::list_tasks(&state.pool, &args).await.map_err(internal)
}

#[tauri::command]
pub async fn list_google_tasks_calendar(
    state: State<'_, AppState>,
    args: CalendarArgs,
) -> Result<Vec<TaskRow>, CmdError> {
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    if !tasks::valid_day(&args.start) || !tasks::valid_day(&args.end) {
        return Err(CmdError::InvalidInput);
    }
    gdb::list_calendar(&state.pool, &args.start, &args.end, &args.filters)
        .await
        .map_err(internal)
}

#[tauri::command]
pub async fn list_google_tasks_unscheduled(
    state: State<'_, AppState>,
    args: Filters,
) -> Result<Vec<TaskRow>, CmdError> {
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    gdb::list_unscheduled(&state.pool, &args)
        .await
        .map_err(internal)
}

#[tauri::command]
pub async fn list_google_tasks_filter_options(
    state: State<'_, AppState>,
) -> Result<FilterOptions, CmdError> {
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    Ok(FilterOptions {
        teams: gdb::list_options(&state.pool).await.map_err(internal)?,
        projects: Vec::new(),
    })
}

#[tauri::command]
pub async fn list_google_tasks_statuses(
    state: State<'_, AppState>,
) -> Result<Vec<NeutralStatus>, CmdError> {
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    gdb::statuses(&state.pool).await.map_err(internal)
}

#[tauri::command]
pub async fn get_google_task_detail(
    state: State<'_, AppState>,
    id: String,
) -> Result<TaskDetail, CmdError> {
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    detail_logic(&state.pool, &id).await
}

#[tauri::command]
pub async fn create_google_task(
    state: State<'_, AppState>,
    input: CreateTaskInput,
) -> Result<TaskRow, CmdError> {
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    let _g = state.google.tasks_lock.lock().await;
    // It may have been turned off while this waited for the lock.
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    let aid = tasks_account_id(&state.pool).await?;
    let handle = state.google.account(&aid);
    create_task_logic(
        &state.pool,
        &state.google.tasks_generation,
        OffsetDateTime::now_utc(),
        input,
        |m, url, body| {
            let h = handle.clone();
            async move { h.send_json(m, &url, body.as_ref()).await }
        },
    )
    .await
}

#[tauri::command]
pub async fn update_google_task(
    state: State<'_, AppState>,
    id: String,
    patch: TaskPatch,
) -> Result<TaskRow, CmdError> {
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    let _g = state.google.tasks_lock.lock().await;
    // It may have been turned off while this waited for the lock.
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    let aid = tasks_account_id(&state.pool).await?;
    let handle = state.google.account(&aid);
    update_task_logic(
        &state.pool,
        &state.google.tasks_generation,
        OffsetDateTime::now_utc(),
        &id,
        patch,
        |m, url, body| {
            let h = handle.clone();
            async move { h.send_json(m, &url, body.as_ref()).await }
        },
    )
    .await
}

#[tauri::command]
pub async fn delete_google_task(state: State<'_, AppState>, id: String) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    let _g = state.google.tasks_lock.lock().await;
    // It may have been turned off while this waited for the lock.
    state.require(crate::modules::ModuleId::GoogleTasks)?;
    let aid = tasks_account_id(&state.pool).await?;
    let handle = state.google.account(&aid);
    delete_task_logic(
        &state.pool,
        &state.google.tasks_generation,
        &id,
        |m, url, body| {
            let h = handle.clone();
            async move { h.send_json(m, &url, body.as_ref()).await }
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn at(s: &str) -> OffsetDateTime {
        calendar::parse_instant(s).unwrap()
    }

    fn page(tasks: Vec<Value>, truncated: bool) -> Paged {
        Paged {
            items: tasks,
            next_sync_token: None,
            truncated,
        }
    }

    fn lists() -> Vec<ParsedList> {
        vec![ParsedList {
            id: "L1".into(),
            title: "Home".into(),
        }]
    }

    fn t(id: &str, title: &str) -> Value {
        json!({"id": id, "title": title, "status": "needsAction", "updated": "2026-12-01T00:00:00.000Z"})
    }

    #[tokio::test]
    async fn first_sync_reads_in_full_then_incrementally_with_updated_min() {
        let (_d, pool) = pool().await;
        google_db::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let gen = AtomicU64::new(0);
        let seen: Mutex<Vec<Option<String>>> = Mutex::new(Vec::new());
        let run = |now: &str, items: Vec<Value>| {
            let items = items.clone();
            let seen = &seen;
            let pool = &pool;
            let gen = &gen;
            let now = at(now);
            async move {
                sync_tasks_logic(
                    pool,
                    "a1",
                    gen,
                    now,
                    || async { Ok(lists()) },
                    |_, min| {
                        seen.lock().unwrap().push(min);
                        let items = items.clone();
                        async move { Ok(page(items, false)) }
                    },
                )
                .await
                .unwrap()
            }
        };
        let first = run("2026-12-10T10:00:00Z", vec![t("a", "A"), t("b", "B")]).await;
        assert_eq!(first, TasksSyncSummary { lists: 1, tasks: 2 });
        // Second sync: only a change and a deletion come back.
        let second = run(
            "2026-12-10T10:05:00Z",
            vec![t("a", "A2"), json!({"id":"b","deleted":true})],
        )
        .await;
        assert_eq!(second.tasks, 1);
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0], None);
        // One minute of skew before the previous read started.
        assert_eq!(seen[1].as_deref(), Some("2026-12-10T09:59:00Z"));
        let rows = gdb::list_tasks(&pool, &Filters::default()).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "A2");
    }

    #[tokio::test]
    async fn a_week_old_full_read_forces_a_full_read_again() {
        let (_d, pool) = pool().await;
        google_db::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let gen = AtomicU64::new(0);
        let mins: Mutex<Vec<Option<String>>> = Mutex::new(Vec::new());
        for now in ["2026-12-01T00:00:00Z", "2026-12-09T00:00:00Z"] {
            sync_tasks_logic(
                &pool,
                "a1",
                &gen,
                at(now),
                || async { Ok(lists()) },
                |_, min| {
                    mins.lock().unwrap().push(min);
                    async { Ok(page(vec![t("a", "A")], false)) }
                },
            )
            .await
            .unwrap();
        }
        assert_eq!(*mins.lock().unwrap(), vec![None, None]);
    }

    #[tokio::test]
    async fn a_generation_change_discards_the_read_and_writes_nothing() {
        let (_d, pool) = pool().await;
        google_db::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let gen = AtomicU64::new(0);
        let r = sync_tasks_logic(
            &pool,
            "a1",
            &gen,
            at("2026-12-10T10:00:00Z"),
            || async { Ok(lists()) },
            |_, _| {
                // The module is disabled while the list is being read.
                gen.fetch_add(1, Ordering::SeqCst);
                async { Ok(page(vec![t("a", "A")], false)) }
            },
        )
        .await;
        assert!(matches!(r, Err(CmdError::WorkspaceChanged)));
        assert!(gdb::list_tasks(&pool, &Filters::default())
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn auth_failures_abort_but_an_unreadable_list_is_skipped() {
        let (_d, pool) = pool().await;
        google_db::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let gen = AtomicU64::new(0);
        let r = sync_tasks_logic(
            &pool,
            "a1",
            &gen,
            at("2026-12-10T10:00:00Z"),
            || async { Ok(lists()) },
            |_, _| async { Err(GoogleError::Auth) },
        )
        .await;
        assert!(matches!(r, Err(CmdError::GoogleAuth)));
        let r = sync_tasks_logic(
            &pool,
            "a1",
            &gen,
            at("2026-12-10T10:00:00Z"),
            || async { Ok(lists()) },
            |_, _| async { Err(GoogleError::Forbidden) },
        )
        .await
        .unwrap();
        assert_eq!(r.tasks, 0);
    }

    async fn seeded() -> (tempfile::TempDir, SqlitePool) {
        let (d, pool) = pool().await;
        gdb::upsert_lists(&pool, &lists()).await.unwrap();
        gdb::apply_list_read(
            &pool,
            "gt_L1",
            &[tasks::task_change(&t("a", "Rent"))
                .map(|c| match c {
                    TaskChange::Upsert(p) => *p,
                    TaskChange::Delete(_) => unreachable!(),
                })
                .unwrap()],
            &[],
            true,
            true,
            "2026-12-10T10:00:00Z",
        )
        .await
        .unwrap();
        (d, pool)
    }

    type Calls = Mutex<Vec<(String, String, Option<Value>)>>;

    #[tokio::test]
    async fn ticking_a_task_patches_google_and_caches_the_returned_task() {
        let (_d, pool) = seeded().await;
        let gen = AtomicU64::new(0);
        let calls: Calls = Mutex::new(Vec::new());
        let row = update_task_logic(
            &pool,
            &gen,
            at("2026-12-10T11:00:00Z"),
            "gt_a",
            serde_json::from_value(json!({"stateId":"gt_done","priority":3})).unwrap(),
            |m, url, body| {
                calls.lock().unwrap().push((m.to_string(), url, body));
                async {
                    Ok(json!({"id":"a","title":"Rent","status":"completed",
                        "completed":"2026-12-10T11:00:00.000Z",
                        "updated":"2026-12-10T11:00:00.000Z"}))
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(row.state_type, "completed");
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "PATCH");
        assert!(calls[0].1.ends_with("/lists/L1/tasks/a"));
        assert_eq!(calls[0].2, Some(json!({"status":"completed"})));
    }

    #[tokio::test]
    async fn a_failed_write_leaves_the_cache_untouched() {
        let (_d, pool) = seeded().await;
        let gen = AtomicU64::new(0);
        let r = update_task_logic(
            &pool,
            &gen,
            at("2026-12-10T11:00:00Z"),
            "gt_a",
            serde_json::from_value(json!({"title":"New"})).unwrap(),
            |_, _, _| async { Err(GoogleError::Forbidden) },
        )
        .await;
        assert!(matches!(r, Err(CmdError::GoogleForbidden)));
        assert_eq!(
            gdb::get_task(&pool, "gt_a").await.unwrap().unwrap().title,
            "Rent"
        );
    }

    #[tokio::test]
    async fn a_patch_with_nothing_google_has_makes_no_request() {
        let (_d, pool) = seeded().await;
        let gen = AtomicU64::new(0);
        let row = update_task_logic(
            &pool,
            &gen,
            at("2026-12-10T11:00:00Z"),
            "gt_a",
            serde_json::from_value(json!({"priority":2,"assigneeId":null})).unwrap(),
            |_, _, _| async { panic!("no request expected") },
        )
        .await
        .unwrap();
        assert_eq!(row.title, "Rent");
    }

    #[tokio::test]
    async fn creating_a_subtask_posts_with_the_parent_and_caches_it() {
        let (_d, pool) = seeded().await;
        let gen = AtomicU64::new(0);
        let calls: Calls = Mutex::new(Vec::new());
        let row = create_task_logic(
            &pool,
            &gen,
            at("2026-12-10T11:00:00Z"),
            CreateTaskInput {
                list_id: "gt_L1".into(),
                title: "Call landlord".into(),
                parent_id: Some("gt_a".into()),
                due_date: Some("2026-12-12".into()),
                ..Default::default()
            },
            |m, url, body| {
                calls.lock().unwrap().push((m.to_string(), url, body));
                async {
                    Ok(
                        json!({"id":"c","title":"Call landlord","status":"needsAction",
                        "parent":"a","due":"2026-12-12T00:00:00.000Z",
                        "updated":"2026-12-10T11:00:00.000Z"}),
                    )
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(row.id, "gt_c");
        assert_eq!(row.parent_id.as_deref(), Some("gt_a"));
        assert_eq!(row.due_date.as_deref(), Some("2026-12-12"));
        let calls = calls.lock().unwrap();
        assert_eq!(calls[0].0, "POST");
        assert!(calls[0].1.ends_with("/lists/L1/tasks?parent=a"));
        // A sub-task of a sub-task is refused before any request.
        let r = create_task_logic(
            &pool,
            &gen,
            at("2026-12-10T11:00:00Z"),
            CreateTaskInput {
                list_id: "gt_L1".into(),
                title: "deeper".into(),
                parent_id: Some("gt_c".into()),
                ..Default::default()
            },
            |_, _, _| async { panic!("no request expected") },
        )
        .await;
        assert!(matches!(r, Err(CmdError::InvalidInput)));
    }

    #[tokio::test]
    async fn deleting_removes_the_task_and_tolerates_one_already_gone() {
        let (_d, pool) = seeded().await;
        let gen = AtomicU64::new(0);
        delete_task_logic(&pool, &gen, "gt_a", |_, _, _| async {
            Err(GoogleError::NotFound)
        })
        .await
        .unwrap();
        assert!(gdb::get_task(&pool, "gt_a").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_write_that_finishes_after_the_module_was_disabled_is_dropped() {
        let (_d, pool) = seeded().await;
        let gen = AtomicU64::new(0);
        let r = update_task_logic(
            &pool,
            &gen,
            at("2026-12-10T11:00:00Z"),
            "gt_a",
            serde_json::from_value(json!({"title":"New"})).unwrap(),
            |_, _, _| {
                gen.fetch_add(1, Ordering::SeqCst);
                async { Ok(json!({"id":"a","title":"New","updated":"2026-12-10T11:00:00.000Z"})) }
            },
        )
        .await;
        assert!(matches!(r, Err(CmdError::WorkspaceChanged)));
        assert_eq!(
            gdb::get_task(&pool, "gt_a").await.unwrap().unwrap().title,
            "Rent"
        );
    }

    #[tokio::test]
    async fn detail_carries_the_lists_two_statuses_and_subtasks() {
        let (_d, pool) = seeded().await;
        let child = tasks::task_change(&json!({"id":"c","title":"Sub","parent":"a"}))
            .map(|c| match c {
                TaskChange::Upsert(p) => *p,
                TaskChange::Delete(_) => unreachable!(),
            })
            .unwrap();
        gdb::upsert_task(&pool, "gt_L1", &child, "n").await.unwrap();
        let d = detail_logic(&pool, "gt_a").await.unwrap();
        assert_eq!(d.statuses.len(), 2);
        assert_eq!(d.subtasks.len(), 1);
        let c = detail_logic(&pool, "gt_c").await.unwrap();
        assert_eq!(c.parent.unwrap().title, "Rent");
        assert!(detail_logic(&pool, "gt_missing").await.is_err());
    }
}
