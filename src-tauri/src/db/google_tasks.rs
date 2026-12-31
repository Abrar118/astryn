//! The Google Tasks cache: task lists, tasks and per-list sync state. Rows are
//! read in the tracker-neutral task shape (team = task list, status = To do /
//! Done) so the shared screens render them like any other tracker.

use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::google::tasks::{self, ParsedList, ParsedTask};

pub const SYNCED_AT_KEY: &str = "google_tasks_synced_at";

/// Drop every cached list and task and the sync time.
pub async fn wipe_tasks_cache(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM google_tasks")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_task_lists")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_account_sync WHERE key = ?1")
        .bind(SYNCED_AT_KEY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

// ---- Lists and sync state --------------------------------------------------

/// Store the lists Google returns, in its order. Lists it no longer returns
/// are dropped with their tasks.
pub async fn upsert_lists(pool: &SqlitePool, lists: &[ParsedList]) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for (i, l) in lists.iter().enumerate() {
        sqlx::query(
            "INSERT INTO google_task_lists (id, google_id, title, position) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET title = excluded.title, position = excluded.position",
        )
        .bind(tasks::app_id(&l.id))
        .bind(&l.id)
        .bind(&l.title)
        .bind(i as i64)
        .execute(&mut *tx)
        .await?;
    }
    let keep: Vec<String> = lists.iter().map(|l| tasks::app_id(&l.id)).collect();
    let existing: Vec<String> = sqlx::query_scalar("SELECT id FROM google_task_lists")
        .fetch_all(&mut *tx)
        .await?;
    for id in existing.iter().filter(|id| !keep.contains(id)) {
        sqlx::query("DELETE FROM google_tasks WHERE list_id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM google_task_lists WHERE id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

#[derive(Debug, sqlx::FromRow, PartialEq)]
pub struct ListSync {
    pub id: String,
    pub google_id: String,
    pub synced_at: Option<String>,
    pub full_synced_at: Option<String>,
}

pub async fn list_sync_states(pool: &SqlitePool) -> Result<Vec<ListSync>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, google_id, synced_at, full_synced_at FROM google_task_lists ORDER BY position",
    )
    .fetch_all(pool)
    .await
}

/// The Tasks API list id behind an Astryn list id.
pub async fn list_google_id(pool: &SqlitePool, id: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT google_id FROM google_task_lists WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// A cached task's Tasks API coordinates.
#[derive(Debug, sqlx::FromRow, PartialEq)]
pub struct TaskRef {
    pub google_id: String,
    pub list_id: String,
    pub list_google_id: String,
    pub parent_id: Option<String>,
}

pub async fn task_ref(pool: &SqlitePool, id: &str) -> Result<Option<TaskRef>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.google_id, t.list_id, l.google_id AS list_google_id, t.parent_id
         FROM google_tasks t JOIN google_task_lists l ON l.id = t.list_id WHERE t.id = ?1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

// ---- Writing tasks ---------------------------------------------------------

async fn upsert_in(
    tx: &mut Transaction<'_, Sqlite>,
    list_id: &str,
    t: &ParsedTask,
    now: &str,
) -> Result<(), sqlx::Error> {
    let updated = if t.updated.is_empty() {
        now
    } else {
        &t.updated
    };
    sqlx::query(
        "INSERT INTO google_tasks
           (id, google_id, list_id, parent_id, number, title, notes, completed, completed_at,
            due_date, position, web_link, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4,
                 (SELECT COALESCE(MAX(number), 0) + 1 FROM google_tasks),
                 ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)
         ON CONFLICT(id) DO UPDATE SET
           list_id = excluded.list_id, parent_id = excluded.parent_id, title = excluded.title,
           notes = excluded.notes, completed = excluded.completed,
           completed_at = excluded.completed_at, due_date = excluded.due_date,
           position = excluded.position, web_link = excluded.web_link,
           updated_at = excluded.updated_at",
    )
    .bind(tasks::app_id(&t.id))
    .bind(&t.id)
    .bind(list_id)
    .bind(t.parent.as_deref().map(tasks::app_id))
    .bind(&t.title)
    .bind(&t.notes)
    .bind(t.completed)
    .bind(&t.completed_at)
    .bind(&t.due_date)
    .bind(&t.position)
    .bind(&t.web_link)
    .bind(updated)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Insert or update one task (after a create or edit at Google succeeded).
pub async fn upsert_task(
    pool: &SqlitePool,
    list_id: &str,
    t: &ParsedTask,
    now: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    upsert_in(&mut tx, list_id, t, now).await?;
    tx.commit().await
}

/// A task and its sub-tasks (Google deletes them together).
pub async fn delete_task(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM google_tasks WHERE id = ?1 OR parent_id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// After reading one list. `full`: the list's tasks become exactly `upserts`
/// (only when the read was complete, else nothing is removed). Otherwise the
/// changes apply on top. A complete read advances the list's sync time.
pub async fn apply_list_read(
    pool: &SqlitePool,
    list_id: &str,
    upserts: &[ParsedTask],
    deletes: &[String],
    full: bool,
    complete: bool,
    now: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for t in upserts {
        upsert_in(&mut tx, list_id, t, now).await?;
    }
    if full && complete {
        let keep: Vec<String> = upserts.iter().map(|t| tasks::app_id(&t.id)).collect();
        let cached: Vec<String> =
            sqlx::query_scalar("SELECT id FROM google_tasks WHERE list_id = ?1")
                .bind(list_id)
                .fetch_all(&mut *tx)
                .await?;
        for id in cached.iter().filter(|id| !keep.contains(id)) {
            sqlx::query("DELETE FROM google_tasks WHERE id = ?1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    }
    for id in deletes {
        sqlx::query("DELETE FROM google_tasks WHERE id = ?1")
            .bind(tasks::app_id(id))
            .execute(&mut *tx)
            .await?;
    }
    if complete {
        sqlx::query(
            "UPDATE google_task_lists SET synced_at = ?2,
               full_synced_at = CASE WHEN ?3 THEN ?2 ELSE full_synced_at END WHERE id = ?1",
        )
        .bind(list_id)
        .bind(now)
        .bind(full)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

// ---- Reading tasks ---------------------------------------------------------

/// A task in the tracker-neutral row shape (`IssueListItem` in TS). Google
/// Tasks has no assignee, priority or labels: every task is the viewer's own
/// (`assigneeId` is the viewer) and the rest are empty.
#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct TaskRow {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub description: Option<String>,
    pub due_date: Option<String>,
    pub started_at: Option<String>,
    pub priority: i64,
    pub url: String,
    pub state_id: Option<String>,
    pub state_name: Option<String>,
    pub state_type: String,
    pub state_color: String,
    pub assignee_id: Option<String>,
    pub assignee_name: Option<String>,
    pub team_id: Option<String>,
    pub team_key: Option<String>,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub parent_id: Option<String>,
    pub estimate: Option<f64>,
    pub cycle_name: Option<String>,
    pub cycle_number: Option<i64>,
    pub milestone_name: Option<String>,
    pub link_count: i64,
    pub pr_count: i64,
    pub attachments_truncated: bool,
    pub created_at: String,
    pub updated_at: String,
    pub position: f64,
    pub list_name: String,
    #[sqlx(skip)]
    pub labels: Vec<String>,
}

fn task_select() -> String {
    let (todo, done) = (tasks::status_of(false), tasks::status_of(true));
    format!(
        "SELECT t.id, 'GT-' || t.number AS identifier, t.title, t.notes AS description, t.due_date,
            CAST(NULL AS TEXT) AS started_at, 0 AS priority, COALESCE(t.web_link, '') AS url,
            CASE t.completed WHEN 1 THEN '{done_id}' ELSE '{todo_id}' END AS state_id,
            CASE t.completed WHEN 1 THEN '{done_name}' ELSE '{todo_name}' END AS state_name,
            CASE t.completed WHEN 1 THEN '{done_type}' ELSE '{todo_type}' END AS state_type,
            CASE t.completed WHEN 1 THEN '{done_color}' ELSE '{todo_color}' END AS state_color,
            '{me}' AS assignee_id, 'Me' AS assignee_name,
            t.list_id AS team_id, l.title AS team_key,
            CAST(NULL AS TEXT) AS project_id, CAST(NULL AS TEXT) AS project_name,
            t.parent_id, CAST(NULL AS REAL) AS estimate, CAST(NULL AS TEXT) AS cycle_name,
            CAST(NULL AS INTEGER) AS cycle_number, CAST(NULL AS TEXT) AS milestone_name,
            0 AS link_count, 0 AS pr_count, 0 AS attachments_truncated,
            t.created_at, t.updated_at, CAST(t.position AS REAL) AS position, l.title AS list_name
         FROM google_tasks t JOIN google_task_lists l ON l.id = t.list_id",
        done_id = done.0,
        done_name = done.1,
        done_type = done.2,
        done_color = done.3,
        todo_id = todo.0,
        todo_name = todo.1,
        todo_type = todo.2,
        todo_color = todo.3,
        me = tasks::ME,
    )
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filters {
    /// Task list id.
    pub team_id: Option<String>,
    /// Only the viewer matches anything: every task is theirs.
    pub assignee_id: Option<String>,
    /// Google Tasks has no projects, so any project filter matches nothing.
    pub project_id: Option<String>,
}

/// `?1` list, `?2` assignee, `?3` project.
const FILTER: &str = "(?1 IS NULL OR t.list_id = ?1)
    AND (?2 IS NULL OR ?2 = 'gt_me') AND ?3 IS NULL";
const ORDER: &str = "l.position, t.position, t.number";

async fn attach_tasks_authuser(pool: &SqlitePool, rows: &mut [TaskRow]) -> Result<(), sqlx::Error> {
    if !rows.iter().any(|r| !r.url.is_empty()) {
        return Ok(());
    }
    let email =
        crate::db::google::accounts_for_service(pool, crate::modules::ModuleId::GoogleTasks)
            .await?
            .into_iter()
            .next()
            .and_then(|a| a.email);
    if email.is_some() {
        for r in rows {
            if !r.url.is_empty() {
                r.url = crate::google::with_authuser(&r.url, email.as_deref());
            }
        }
    }
    Ok(())
}

pub async fn list_tasks(pool: &SqlitePool, f: &Filters) -> Result<Vec<TaskRow>, sqlx::Error> {
    let mut rows: Vec<TaskRow> = sqlx::query_as(&format!(
        "{} WHERE {FILTER} ORDER BY {ORDER}",
        task_select()
    ))
    .bind(&f.team_id)
    .bind(&f.assignee_id)
    .bind(&f.project_id)
    .fetch_all(pool)
    .await?;
    attach_tasks_authuser(pool, &mut rows).await?;
    Ok(rows)
}

/// Tasks due in `[start, end)`.
pub async fn list_calendar(
    pool: &SqlitePool,
    start: &str,
    end: &str,
    f: &Filters,
) -> Result<Vec<TaskRow>, sqlx::Error> {
    let mut rows: Vec<TaskRow> = sqlx::query_as(&format!(
        "{} WHERE {FILTER} AND t.due_date >= ?4 AND t.due_date < ?5
         ORDER BY t.due_date, t.number",
        task_select()
    ))
    .bind(&f.team_id)
    .bind(&f.assignee_id)
    .bind(&f.project_id)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await?;
    attach_tasks_authuser(pool, &mut rows).await?;
    Ok(rows)
}

pub async fn list_unscheduled(pool: &SqlitePool, f: &Filters) -> Result<Vec<TaskRow>, sqlx::Error> {
    let mut rows: Vec<TaskRow> = sqlx::query_as(&format!(
        "{} WHERE {FILTER} AND t.due_date IS NULL ORDER BY t.number",
        task_select()
    ))
    .bind(&f.team_id)
    .bind(&f.assignee_id)
    .bind(&f.project_id)
    .fetch_all(pool)
    .await?;
    attach_tasks_authuser(pool, &mut rows).await?;
    Ok(rows)
}

pub async fn get_task(pool: &SqlitePool, id: &str) -> Result<Option<TaskRow>, sqlx::Error> {
    let mut row: Option<TaskRow> = sqlx::query_as(&format!("{} WHERE t.id = ?1", task_select()))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    if let Some(r) = row.as_mut() {
        attach_tasks_authuser(pool, std::slice::from_mut(r)).await?;
    }
    Ok(row)
}

pub async fn subtasks(pool: &SqlitePool, parent: &str) -> Result<Vec<TaskRow>, sqlx::Error> {
    let mut rows: Vec<TaskRow> = sqlx::query_as(&format!(
        "{} WHERE t.parent_id = ?1 ORDER BY t.position, t.number",
        task_select()
    ))
    .bind(parent)
    .fetch_all(pool)
    .await?;
    attach_tasks_authuser(pool, &mut rows).await?;
    Ok(rows)
}

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
pub struct TeamOption {
    pub id: String,
    pub key: String,
}

/// The filter options: every task list is a team; there are no projects.
pub async fn list_options(pool: &SqlitePool) -> Result<Vec<TeamOption>, sqlx::Error> {
    sqlx::query_as("SELECT id, title AS key FROM google_task_lists ORDER BY position")
        .fetch_all(pool)
        .await
}

/// A status in the neutral workflow-state shape (`teamId` = the list).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NeutralStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub r#type: &'static str,
    pub color: &'static str,
    pub team_id: String,
}

/// Every list has the same two statuses.
pub async fn statuses(pool: &SqlitePool) -> Result<Vec<NeutralStatus>, sqlx::Error> {
    let mut out = Vec::new();
    for l in list_options(pool).await? {
        for done in [false, true] {
            let (id, name, r#type, color) = tasks::status_of(done);
            out.push(NeutralStatus {
                id,
                name,
                r#type,
                color,
                team_id: l.id.clone(),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn list(id: &str, title: &str) -> ParsedList {
        ParsedList {
            id: id.into(),
            title: title.into(),
        }
    }

    pub fn task(id: &str, title: &str) -> ParsedTask {
        ParsedTask {
            id: id.into(),
            parent: None,
            title: title.into(),
            notes: None,
            completed: false,
            completed_at: None,
            due_date: None,
            position: format!("{id:0>20}"),
            web_link: None,
            updated: "2026-12-01T00:00:00.000Z".into(),
        }
    }

    #[tokio::test]
    async fn migration_creates_the_tables_on_a_temp_db() {
        let (_d, pool) = pool().await;
        assert!(list_tasks(&pool, &Filters::default())
            .await
            .unwrap()
            .is_empty());
        assert!(list_options(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn tasks_read_in_the_neutral_shape_with_two_statuses() {
        let (_d, pool) = pool().await;
        upsert_lists(&pool, &[list("L1", "Home")]).await.unwrap();
        let mut a = task("1", "Rent");
        a.due_date = Some("2026-12-05".into());
        a.notes = Some("by the 5th".into());
        let mut b = task("2", "Done thing");
        b.completed = true;
        b.parent = Some("1".into());
        for t in [&a, &b] {
            upsert_task(&pool, "gt_L1", t, "now").await.unwrap();
        }
        let rows = list_tasks(&pool, &Filters::default()).await.unwrap();
        assert_eq!(rows.len(), 2);
        let (r1, r2) = (&rows[0], &rows[1]);
        assert_eq!((r1.id.as_str(), r1.identifier.as_str()), ("gt_1", "GT-1"));
        assert_eq!(r1.state_type, "unstarted");
        assert_eq!(r1.state_id.as_deref(), Some("gt_todo"));
        assert_eq!(r1.description.as_deref(), Some("by the 5th"));
        assert_eq!(r1.team_id.as_deref(), Some("gt_L1"));
        assert_eq!(r1.team_key.as_deref(), Some("Home"));
        assert_eq!(r1.assignee_id.as_deref(), Some("gt_me"));
        assert_eq!(r2.state_type, "completed");
        assert_eq!(r2.state_name.as_deref(), Some("Done"));
        assert_eq!(r2.parent_id.as_deref(), Some("gt_1"));
        assert!(r1.position < r2.position);

        // Due-date views, and the viewer filter ("me" is everything, anyone else nothing).
        let cal = list_calendar(&pool, "2026-12-01", "2026-12-08", &Filters::default())
            .await
            .unwrap();
        assert_eq!(cal.len(), 1);
        assert_eq!(
            list_unscheduled(&pool, &Filters::default())
                .await
                .unwrap()
                .len(),
            1
        );
        let me = Filters {
            assignee_id: Some("gt_me".into()),
            ..Default::default()
        };
        assert_eq!(list_tasks(&pool, &me).await.unwrap().len(), 2);
        let other = Filters {
            assignee_id: Some("u1".into()),
            ..Default::default()
        };
        assert!(list_tasks(&pool, &other).await.unwrap().is_empty());
        assert_eq!(statuses(&pool).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn numbers_are_assigned_once_and_survive_updates() {
        let (_d, pool) = pool().await;
        upsert_lists(&pool, &[list("L1", "Home")]).await.unwrap();
        upsert_task(&pool, "gt_L1", &task("1", "a"), "now")
            .await
            .unwrap();
        upsert_task(&pool, "gt_L1", &task("2", "b"), "now")
            .await
            .unwrap();
        upsert_task(&pool, "gt_L1", &task("1", "a renamed"), "now")
            .await
            .unwrap();
        let rows = list_tasks(&pool, &Filters::default()).await.unwrap();
        let ids: Vec<_> = rows.iter().map(|r| r.identifier.as_str()).collect();
        assert_eq!(ids, ["GT-1", "GT-2"]);
        assert_eq!(rows[0].title, "a renamed");
    }

    #[tokio::test]
    async fn a_full_read_replaces_but_a_truncated_one_never_deletes() {
        let (_d, pool) = pool().await;
        upsert_lists(&pool, &[list("L1", "Home")]).await.unwrap();
        let both = [task("1", "a"), task("2", "b")];
        apply_list_read(&pool, "gt_L1", &both, &[], true, true, "t1")
            .await
            .unwrap();
        // Truncated: task 2 is simply absent from what was read, not deleted.
        apply_list_read(&pool, "gt_L1", &both[..1], &[], true, false, "t2")
            .await
            .unwrap();
        assert_eq!(
            list_tasks(&pool, &Filters::default()).await.unwrap().len(),
            2
        );
        let s = &list_sync_states(&pool).await.unwrap()[0];
        assert_eq!(s.synced_at.as_deref(), Some("t1"));
        // Complete and full: task 2 is gone.
        apply_list_read(&pool, "gt_L1", &both[..1], &[], true, true, "t3")
            .await
            .unwrap();
        assert_eq!(
            list_tasks(&pool, &Filters::default()).await.unwrap().len(),
            1
        );
    }

    #[tokio::test]
    async fn an_incremental_read_applies_deletes_and_keeps_full_sync_time() {
        let (_d, pool) = pool().await;
        upsert_lists(&pool, &[list("L1", "Home")]).await.unwrap();
        apply_list_read(
            &pool,
            "gt_L1",
            &[task("1", "a"), task("2", "b")],
            &[],
            true,
            true,
            "t1",
        )
        .await
        .unwrap();
        apply_list_read(
            &pool,
            "gt_L1",
            &[task("1", "a2")],
            &["2".to_string()],
            false,
            true,
            "t2",
        )
        .await
        .unwrap();
        let rows = list_tasks(&pool, &Filters::default()).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "a2");
        let s = &list_sync_states(&pool).await.unwrap()[0];
        assert_eq!(s.synced_at.as_deref(), Some("t2"));
        assert_eq!(s.full_synced_at.as_deref(), Some("t1"));
    }

    #[tokio::test]
    async fn deleting_a_task_removes_its_subtasks_and_a_vanished_list_goes() {
        let (_d, pool) = pool().await;
        upsert_lists(&pool, &[list("L1", "Home"), list("L2", "Work")])
            .await
            .unwrap();
        let mut child = task("2", "child");
        child.parent = Some("1".into());
        upsert_task(&pool, "gt_L1", &task("1", "parent"), "n")
            .await
            .unwrap();
        upsert_task(&pool, "gt_L1", &child, "n").await.unwrap();
        upsert_task(&pool, "gt_L2", &task("3", "other"), "n")
            .await
            .unwrap();
        delete_task(&pool, "gt_1").await.unwrap();
        assert_eq!(
            list_tasks(&pool, &Filters::default()).await.unwrap().len(),
            1
        );
        upsert_lists(&pool, &[list("L1", "Home")]).await.unwrap();
        assert!(list_tasks(&pool, &Filters::default())
            .await
            .unwrap()
            .is_empty());
        assert_eq!(list_options(&pool).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn wipe_clears_everything() {
        let (_d, pool) = pool().await;
        crate::db::google::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        upsert_lists(&pool, &[list("L1", "Home")]).await.unwrap();
        upsert_task(&pool, "gt_L1", &task("1", "a"), "n")
            .await
            .unwrap();
        crate::db::google::save_sync_value(&pool, "a1", SYNCED_AT_KEY, "x")
            .await
            .unwrap();
        wipe_tasks_cache(&pool).await.unwrap();
        assert!(list_tasks(&pool, &Filters::default())
            .await
            .unwrap()
            .is_empty());
        assert!(list_options(&pool).await.unwrap().is_empty());
        assert_eq!(
            crate::db::google::load_sync_value(&pool, "a1", SYNCED_AT_KEY)
                .await
                .unwrap(),
            None
        );
    }
}
