//! SQLite cache of Jira issues, in the neutral Issue read-shape so the list
//! and calendar screens treat them like any other tracker's tasks.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, SqlitePool, Transaction};

use super::issues::{
    CalendarIssue, FilterOptions, Issue, IssueListItem, Label, RelationItem, TeamOption,
};
use crate::jira::issues::{state_color, ParsedComment, ParsedIssue, StatusRow};

pub const SITE_KEY: &str = "jira_site";
pub const EMAIL_KEY: &str = "jira_email";
pub const ACCOUNT_ID_KEY: &str = "jira_account_id";
pub const ACCOUNT_NAME_KEY: &str = "jira_account_name";
pub const PROJECTS_KEY: &str = "jira_projects";
pub const CURSOR_KEY: &str = "jira_sync_cursor";
/// Epoch seconds of the last complete board-layout refresh.
pub const COLUMNS_SYNCED_KEY: &str = "jira_columns_synced_at";

const ISSUE_TABLES: [&str; 5] = [
    "jira_issues",
    "jira_statuses",
    "jira_labels",
    "jira_relations",
    "jira_comments",
];

/// Every synced ticket's key.
pub async fn identifiers(pool: &SqlitePool) -> Result<HashSet<String>, sqlx::Error> {
    let keys: Vec<String> = sqlx::query_scalar("SELECT upper(identifier) FROM jira_issues")
        .fetch_all(pool)
        .await?;
    Ok(keys.into_iter().collect())
}

/// The synced ticket with this key, in any case.
pub async fn id_for_key(pool: &SqlitePool, key: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM jira_issues WHERE upper(identifier) = upper(?1)")
        .bind(key)
        .fetch_optional(pool)
        .await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedTicket {
    pub id: String,
    pub key: String,
    pub title: String,
    pub state_name: Option<String>,
}

/// The synced ticket with this key (any case), with its title and current status.
pub async fn cached_ticket_for_key(
    pool: &SqlitePool,
    key: &str,
) -> Result<Option<CachedTicket>, sqlx::Error> {
    let row: Option<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT id, identifier, title, state_name FROM jira_issues WHERE upper(identifier) = upper(?1)",
    )
    .bind(key)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id, key, title, state_name)| CachedTicket {
        id,
        key,
        title,
        state_name,
    }))
}

/// Drop the cached issues and the sync cursor (kept: credentials, picked projects).
pub async fn wipe_cache(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for t in ISSUE_TABLES {
        sqlx::query(&format!("DELETE FROM {t}"))
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM settings WHERE key IN (?1, ?2)")
        .bind(CURSOR_KEY)
        .bind(COLUMNS_SYNCED_KEY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// Drop every trace of the module: cache plus all `jira_*` settings.
pub async fn wipe_all(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for t in ISSUE_TABLES {
        sqlx::query(&format!("DELETE FROM {t}"))
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM settings WHERE key LIKE 'jira\\_%' ESCAPE '\\'")
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

const BOARDS_KEY: &str = "jira_boards";

async fn chosen_boards(
    pool: &SqlitePool,
) -> Result<std::collections::BTreeMap<String, i64>, sqlx::Error> {
    Ok(crate::db::load_setting(pool, BOARDS_KEY)
        .await?
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default())
}

/// The board the owner picked for a space, if any.
pub async fn chosen_board(pool: &SqlitePool, key: &str) -> Result<Option<i64>, sqlx::Error> {
    Ok(chosen_boards(pool).await?.get(key).copied())
}

pub async fn choose_board(
    pool: &SqlitePool,
    key: &str,
    board: Option<i64>,
) -> Result<(), sqlx::Error> {
    let mut boards = chosen_boards(pool).await?;
    match board {
        Some(id) => boards.insert(key.to_string(), id),
        None => boards.remove(key),
    };
    let text = serde_json::to_string(&boards).unwrap_or_default();
    crate::db::save_setting(pool, BOARDS_KEY, &text).await
}

pub async fn load_project_keys(pool: &SqlitePool) -> Result<Vec<String>, sqlx::Error> {
    Ok(super::load_setting(pool, PROJECTS_KEY)
        .await?
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default())
}

/// Store the picked projects. A different set invalidates the cache (rows of
/// dropped projects must go, new ones need a full sync).
pub async fn save_project_keys(pool: &SqlitePool, keys: &[String]) -> Result<(), sqlx::Error> {
    if load_project_keys(pool).await? != keys {
        wipe_cache(pool).await?;
    }
    super::save_setting(
        pool,
        PROJECTS_KEY,
        &serde_json::to_string(keys).expect("keys serialize"),
    )
    .await
}

// ── Writes ──────────────────────────────────────────────────────────────────

async fn upsert_issue(
    tx: &mut Transaction<'_, Sqlite>,
    site: &str,
    i: &ParsedIssue,
) -> Result<(), sqlx::Error> {
    let (cycle_number, cycle_name) = match &i.sprint {
        Some((id, name)) => (Some(*id), Some(name.as_str())),
        None => (None, None),
    };
    sqlx::query(
        "INSERT INTO jira_issues
           (id, identifier, title, description, due_date, priority, url, state_id, state_name,
            state_type, state_color, assignee_id, assignee_name, assignee_avatar, team_id, team_key,
            parent_id, parent_key, parent_title, cycle_name, cycle_number, link_count,
            issue_type, reporter_name, created_at, updated_at, completed_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27)
         ON CONFLICT(id) DO UPDATE SET
           identifier=excluded.identifier, title=excluded.title,
           description=COALESCE(excluded.description, jira_issues.description),
           due_date=excluded.due_date, priority=excluded.priority, url=excluded.url,
           state_id=excluded.state_id, state_name=excluded.state_name,
           state_type=excluded.state_type, state_color=excluded.state_color,
           assignee_id=excluded.assignee_id, assignee_name=excluded.assignee_name,
           assignee_avatar=excluded.assignee_avatar,
           team_id=excluded.team_id, team_key=excluded.team_key,
           parent_id=excluded.parent_id, parent_key=excluded.parent_key,
           parent_title=excluded.parent_title, cycle_name=excluded.cycle_name,
           cycle_number=excluded.cycle_number, link_count=excluded.link_count,
           issue_type=excluded.issue_type, reporter_name=excluded.reporter_name,
           created_at=excluded.created_at, updated_at=excluded.updated_at,
           completed_at=excluded.completed_at
         WHERE excluded.updated_at >= jira_issues.updated_at",
    )
    .bind(&i.id)
    .bind(&i.key)
    .bind(&i.title)
    .bind(&i.description)
    .bind(&i.due_date)
    .bind(i.priority)
    .bind(format!("{site}/browse/{}", i.key))
    .bind(&i.state_id)
    .bind(&i.state_name)
    .bind(i.state_type)
    .bind(state_color(i.state_type))
    .bind(&i.assignee_id)
    .bind(&i.assignee_name)
    .bind(&i.assignee_avatar)
    .bind(&i.team_id)
    .bind(&i.team_key)
    .bind(i.parent.as_ref().map(|p| p.id.as_str()))
    .bind(i.parent.as_ref().map(|p| p.key.as_str()))
    .bind(i.parent.as_ref().map(|p| p.title.as_str()))
    .bind(cycle_name)
    .bind(cycle_number)
    .bind(i.links.len() as i64)
    .bind(&i.issue_type)
    .bind(&i.reporter_name)
    .bind(&i.created_at)
    .bind(&i.updated_at)
    .bind(&i.completed_at)
    .execute(&mut **tx)
    .await?;

    sqlx::query("DELETE FROM jira_labels WHERE issue_id = ?1")
        .bind(&i.id)
        .execute(&mut **tx)
        .await?;
    for name in &i.labels {
        sqlx::query("INSERT OR IGNORE INTO jira_labels (issue_id, name) VALUES (?1, ?2)")
            .bind(&i.id)
            .bind(name)
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query("DELETE FROM jira_relations WHERE issue_id = ?1")
        .bind(&i.id)
        .execute(&mut **tx)
        .await?;
    for l in &i.links {
        sqlx::query(
            "INSERT OR REPLACE INTO jira_relations
               (issue_id, type, related_id, related_identifier, related_title,
                related_state_name, related_state_type)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
        )
        .bind(&i.id)
        .bind(l.r#type)
        .bind(&l.related_id)
        .bind(&l.related_key)
        .bind(&l.related_title)
        .bind(&l.related_state_name)
        .bind(&l.related_state_type)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Upsert one page of issues atomically.
pub async fn save_issues(
    pool: &SqlitePool,
    site: &str,
    issues: &[ParsedIssue],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for i in issues {
        upsert_issue(&mut tx, site, i).await?;
    }
    tx.commit().await
}

/// Save a detail fetch: the issue, its description (a cleared description
/// must clear the cache, unlike a list sync that never carries one) and comments.
pub async fn save_detail(
    pool: &SqlitePool,
    site: &str,
    issue: &ParsedIssue,
    comments: &[ParsedComment],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    upsert_issue(&mut tx, site, issue).await?;
    sqlx::query("UPDATE jira_issues SET description = ?1 WHERE id = ?2")
        .bind(issue.description.as_deref().unwrap_or(""))
        .bind(&issue.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM jira_comments WHERE issue_id = ?1")
        .bind(&issue.id)
        .execute(&mut *tx)
        .await?;
    for c in comments {
        sqlx::query(
            "INSERT OR REPLACE INTO jira_comments (id, issue_id, author, body, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6)",
        )
        .bind(&c.id)
        .bind(&issue.id)
        .bind(&c.author)
        .bind(&c.body)
        .bind(&c.created_at)
        .bind(&c.updated_at)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

// ── Reads ───────────────────────────────────────────────────────────────────

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filters {
    /// Jira project id.
    pub team_id: Option<String>,
    pub assignee_id: Option<String>,
    /// Jira has no second grouping level; accepted and ignored.
    #[allow(dead_code)]
    pub project_id: Option<String>,
}

const ISSUE_SELECT: &str = "SELECT id, identifier, title, description, due_date,
    CAST(NULL AS TEXT) AS started_at, priority, url, state_id, state_name, state_type, state_color,
    assignee_id, assignee_name, team_id, team_key,
    CAST(NULL AS TEXT) AS project_id, CAST(NULL AS TEXT) AS project_name, parent_id,
    CAST(NULL AS REAL) AS estimate, cycle_name, cycle_number, CAST(NULL AS TEXT) AS milestone_name,
    link_count, 0 AS pr_count, 0 AS attachments_truncated, created_at, updated_at
    FROM jira_issues";

const FILTER: &str = "(?1 IS NULL OR team_id = ?1) AND (?2 IS NULL OR assignee_id = ?2)";

async fn labels_by_issue(pool: &SqlitePool) -> Result<HashMap<String, Vec<Label>>, sqlx::Error> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT issue_id, name FROM jira_labels ORDER BY name COLLATE NOCASE")
            .fetch_all(pool)
            .await?;
    let mut by: HashMap<String, Vec<Label>> = HashMap::new();
    for (issue, name) in rows {
        by.entry(issue).or_default().push(Label {
            id: format!("jr_label_{name}"),
            name: Some(name),
            color: None,
        });
    }
    Ok(by)
}

pub async fn list_tasks(pool: &SqlitePool, f: &Filters) -> Result<Vec<IssueListItem>, sqlx::Error> {
    let rows: Vec<Issue> = sqlx::query_as(&format!(
        "{ISSUE_SELECT} WHERE {FILTER} ORDER BY updated_at DESC"
    ))
    .bind(&f.team_id)
    .bind(&f.assignee_id)
    .fetch_all(pool)
    .await?;
    let mut labels = labels_by_issue(pool).await?;
    Ok(rows
        .into_iter()
        .map(|issue| IssueListItem {
            labels: labels.remove(&issue.id).unwrap_or_default(),
            issue,
        })
        .collect())
}

const CALENDAR_SELECT: &str = "SELECT id, identifier, title, due_date, priority, state_type,
    state_color, assignee_id, team_id, team_key, CAST(NULL AS TEXT) AS project_id FROM jira_issues";

/// Tasks due in `[start, end)`.
pub async fn list_calendar(
    pool: &SqlitePool,
    start: &str,
    end: &str,
    f: &Filters,
) -> Result<Vec<CalendarIssue>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{CALENDAR_SELECT} WHERE {FILTER} AND due_date >= ?3 AND due_date < ?4 ORDER BY due_date, identifier"
    ))
    .bind(&f.team_id)
    .bind(&f.assignee_id)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await
}

pub async fn list_unscheduled(
    pool: &SqlitePool,
    f: &Filters,
) -> Result<Vec<CalendarIssue>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{CALENDAR_SELECT} WHERE {FILTER} AND due_date IS NULL ORDER BY identifier"
    ))
    .bind(&f.team_id)
    .bind(&f.assignee_id)
    .fetch_all(pool)
    .await
}

async fn relations_where(
    pool: &SqlitePool,
    issue_id: Option<&str>,
) -> Result<Vec<RelationItem>, sqlx::Error> {
    let mut rows: Vec<RelationItem> = sqlx::query_as(
        "SELECT issue_id, type, related_id, related_identifier, related_title,
                related_state_name, related_state_type, CAST(NULL AS TEXT) AS related_state_color
         FROM jira_relations WHERE (?1 IS NULL OR issue_id = ?1) ORDER BY issue_id, related_id",
    )
    .bind(issue_id)
    .fetch_all(pool)
    .await?;
    for r in &mut rows {
        r.related_state_color = r
            .related_state_type
            .as_deref()
            .map(|t| state_color(t).to_string());
    }
    Ok(rows)
}

#[cfg(test)]
pub async fn relations(pool: &SqlitePool) -> Result<Vec<RelationItem>, sqlx::Error> {
    relations_where(pool, None).await
}

/// The picked projects as the neutral "teams" (workflow scopes).
pub async fn filter_options(pool: &SqlitePool) -> Result<FilterOptions, sqlx::Error> {
    Ok(FilterOptions {
        teams: sqlx::query_as::<_, TeamOption>(
            "SELECT DISTINCT team_id AS id, team_key AS key FROM jira_issues
             WHERE team_id IS NOT NULL AND team_key IS NOT NULL ORDER BY team_key",
        )
        .fetch_all(pool)
        .await?,
        projects: Vec::new(),
    })
}

/// A status in the neutral workflow-state shape (`teamId` = the project it was seen in).
/// `column` is the board column it sits in and `rank` that column's place, over
/// all picked projects (columns of the same name merge, the first board leads).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusOption {
    pub id: String,
    pub name: String,
    pub r#type: String,
    pub color: String,
    pub team_id: String,
    pub column: String,
    pub rank: i64,
}

/// Replace the stored layout of the given projects (all or nothing).
pub async fn replace_statuses(
    pool: &SqlitePool,
    projects: &[(String, Vec<StatusRow>)],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for (key, rows) in projects {
        sqlx::query("DELETE FROM jira_statuses WHERE team_key = ?1")
            .bind(key)
            .execute(&mut *tx)
            .await?;
        for r in rows {
            sqlx::query(
                "INSERT OR REPLACE INTO jira_statuses
                   (team_key, status_id, name, state_type, column_name, column_rank)
                 VALUES (?1,?2,?3,?4,?5,?6)",
            )
            .bind(key)
            .bind(&r.status_id)
            .bind(&r.name)
            .bind(r.state_type)
            .bind(&r.column_name)
            .bind(r.column_rank)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await
}

fn category_order(state_type: &str) -> i64 {
    match state_type {
        "unstarted" => 0,
        "started" => 1,
        _ => 2,
    }
}

/// The statuses of the picked projects (stored workflow layout), plus any
/// status only seen on a cached issue, which goes after the known columns.
pub async fn statuses(pool: &SqlitePool) -> Result<Vec<StatusOption>, sqlx::Error> {
    let project_order = load_project_keys(pool).await?;
    let teams: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT team_key, team_id FROM jira_issues
         WHERE team_key IS NOT NULL AND team_id IS NOT NULL",
    )
    .fetch_all(pool)
    .await?;
    let team_id_of = |key: &str| {
        teams
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, id)| id.clone())
    };

    // (known board column?, project position, column rank, option)
    let mut rows: Vec<(bool, usize, i64, StatusOption)> = Vec::new();
    let stored: Vec<(String, String, String, String, String, i64)> = sqlx::query_as(
        "SELECT team_key, status_id, name, state_type, column_name, column_rank FROM jira_statuses",
    )
    .fetch_all(pool)
    .await?;
    for (team_key, id, name, state_type, column, column_rank) in stored {
        let Some(team_id) = team_id_of(&team_key) else {
            continue;
        };
        let position = project_order
            .iter()
            .position(|k| *k == team_key)
            .unwrap_or(usize::MAX);
        rows.push((
            true,
            position,
            column_rank,
            StatusOption {
                color: state_color(&state_type).to_string(),
                id,
                name,
                r#type: state_type,
                team_id,
                column,
                rank: 0,
            },
        ));
    }
    let seen: Vec<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT state_id, state_name, state_type, state_color, team_id FROM jira_issues
         WHERE state_id IS NOT NULL AND state_name IS NOT NULL AND team_id IS NOT NULL
         GROUP BY team_id, state_id",
    )
    .fetch_all(pool)
    .await?;
    for (id, name, state_type, color, team_id) in seen {
        if rows
            .iter()
            .any(|(_, _, _, o)| o.id == id && o.team_id == team_id)
        {
            continue;
        }
        rows.push((
            false,
            usize::MAX,
            category_order(&state_type),
            StatusOption {
                column: name.clone(),
                id,
                name,
                r#type: state_type,
                color,
                team_id,
                rank: 0,
            },
        ));
    }

    // Known columns first, the first project's board leading; a column's rank is
    // where its name first appears, so equal names across projects merge.
    rows.sort_by(|a, b| (!a.0, a.1, a.2, &a.3.name).cmp(&(!b.0, b.1, b.2, &b.3.name)));
    let mut columns: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(rows.len());
    for (_, _, _, mut o) in rows {
        let rank = match columns.iter().position(|c| *c == o.column) {
            Some(i) => i,
            None => {
                columns.push(o.column.clone());
                columns.len() - 1
            }
        };
        o.rank = rank as i64;
        out.push(o);
    }
    out.sort_by(|a, b| (a.rank, &a.name).cmp(&(b.rank, &b.name)));
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct UserOption {
    pub id: String,
    pub name: String,
    pub avatar_url: Option<String>,
}

/// Assignees seen in the cache, plus the viewer.
pub async fn users(pool: &SqlitePool) -> Result<Vec<UserOption>, sqlx::Error> {
    let mut users: Vec<UserOption> = sqlx::query_as(
        "SELECT assignee_id AS id, MAX(assignee_name) AS name, MAX(assignee_avatar) AS avatar_url
         FROM jira_issues WHERE assignee_id IS NOT NULL AND assignee_name IS NOT NULL
         GROUP BY assignee_id ORDER BY name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await?;
    if let Some((id, name)) = load_viewer(pool).await? {
        if !users.iter().any(|u| u.id == id) {
            users.push(UserOption {
                id,
                name,
                avatar_url: None,
            });
        }
    }
    Ok(users)
}

pub async fn save_viewer(pool: &SqlitePool, id: &str, name: &str) -> Result<(), sqlx::Error> {
    super::save_setting(pool, ACCOUNT_ID_KEY, id).await?;
    super::save_setting(pool, ACCOUNT_NAME_KEY, name).await
}

pub async fn load_viewer(pool: &SqlitePool) -> Result<Option<(String, String)>, sqlx::Error> {
    let id = super::load_setting(pool, ACCOUNT_ID_KEY).await?;
    let name = super::load_setting(pool, ACCOUNT_NAME_KEY).await?;
    Ok(id.zip(name))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefOut {
    pub id: String,
    pub identifier: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ChildOut {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub state_name: Option<String>,
    pub state_type: String,
    pub state_color: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct CommentOut {
    pub id: String,
    pub author: Option<String>,
    pub body: String,
    pub created_at: String,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraDetail {
    #[serde(flatten)]
    pub issue: Issue,
    pub labels: Vec<Label>,
    pub issue_type: Option<String>,
    pub reporter_name: Option<String>,
    pub parent: Option<RefOut>,
    pub subtasks: Vec<ChildOut>,
    pub relations: Vec<RelationItem>,
    pub comments: Vec<CommentOut>,
}

/// One cached issue with everything the read-only detail view shows.
pub async fn get_detail(pool: &SqlitePool, id: &str) -> Result<Option<JiraDetail>, sqlx::Error> {
    let Some(issue): Option<Issue> = sqlx::query_as(&format!("{ISSUE_SELECT} WHERE id = ?1"))
        .bind(id)
        .fetch_optional(pool)
        .await?
    else {
        return Ok(None);
    };
    let (issue_type, reporter_name, parent_key, parent_title): (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT issue_type, reporter_name, parent_key, parent_title FROM jira_issues WHERE id = ?1",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    let labels = sqlx::query_scalar::<_, String>(
        "SELECT name FROM jira_labels WHERE issue_id = ?1 ORDER BY name COLLATE NOCASE",
    )
    .bind(id)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|name| Label {
        id: format!("jr_label_{name}"),
        name: Some(name),
        color: None,
    })
    .collect();
    let subtasks = sqlx::query_as(
        "SELECT id, identifier, title, state_name, state_type, state_color FROM jira_issues
         WHERE parent_id = ?1 ORDER BY identifier",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    let comments = sqlx::query_as(
        "SELECT id, author, body, created_at, updated_at FROM jira_comments
         WHERE issue_id = ?1 ORDER BY created_at",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    let parent = issue
        .parent_id
        .clone()
        .zip(parent_key)
        .map(|(id, identifier)| RefOut {
            id,
            identifier,
            title: parent_title.unwrap_or_default(),
        });
    Ok(Some(JiraDetail {
        relations: relations_where(pool, Some(id)).await?,
        issue,
        labels,
        issue_type,
        reporter_name,
        parent,
        subtasks,
        comments,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jira::issues::parse_search_page;
    use serde_json::json;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = super::super::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn issue(
        id: &str,
        key: &str,
        updated: &str,
        status_cat: &str,
        due: Option<&str>,
    ) -> serde_json::Value {
        json!({"id": id, "key": key, "fields": {
            "summary": format!("Task {key}"),
            "status": {"id": "3", "name": "Doing", "statusCategory": {"key": status_cat}},
            "assignee": {"accountId": "abc", "displayName": "Ada",
                "avatarUrls": {"48x48": "https://secure.gravatar.com/avatar/ada"}},
            "priority": {"name": "High"}, "labels": ["x"], "duedate": due,
            "created": "2026-11-01T09:00:00.000+0000", "updated": updated,
            "project": {"id": "10", "key": "PROJ", "name": "Project"},
            "issuelinks": [{"type": {"name": "Blocks", "inward": "is blocked by", "outward": "blocks"},
                "outwardIssue": {"id": "99", "key": "PROJ-99", "fields": {"summary": "Other"}}}],
        }})
    }

    async fn save(pool: &SqlitePool, issues: Vec<serde_json::Value>) {
        let page = json!({ "issues": issues });
        let (parsed, _) = parse_search_page(&page, None).unwrap();
        save_issues(pool, "https://acme.atlassian.net", &parsed)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn migration_creates_the_cache_and_rows_round_trip() {
        let (_d, pool) = pool().await;
        save(
            &pool,
            vec![
                issue(
                    "1",
                    "PROJ-1",
                    "2026-12-05T10:00:00.000+0000",
                    "indeterminate",
                    Some("2026-12-24"),
                ),
                issue("2", "PROJ-2", "2026-12-06T10:00:00.000+0000", "new", None),
            ],
        )
        .await;
        let all = list_tasks(&pool, &Filters::default()).await.unwrap();
        assert_eq!(
            all.iter()
                .map(|i| i.issue.identifier.as_str())
                .collect::<Vec<_>>(),
            ["PROJ-2", "PROJ-1"]
        );
        let one = all.iter().find(|i| i.issue.id == "jr_1").unwrap();
        assert_eq!(one.issue.url, "https://acme.atlassian.net/browse/PROJ-1");
        assert_eq!(one.issue.state_type, "started");
        assert_eq!(one.issue.priority, 2);
        assert_eq!(one.labels[0].name.as_deref(), Some("x"));

        let mine = Filters {
            assignee_id: Some("jr_abc".into()),
            ..Default::default()
        };
        assert_eq!(list_tasks(&pool, &mine).await.unwrap().len(), 2);
        let other = Filters {
            assignee_id: Some("jr_zzz".into()),
            ..Default::default()
        };
        assert!(list_tasks(&pool, &other).await.unwrap().is_empty());

        let cal = list_calendar(&pool, "2026-12-01", "2027-01-01", &Filters::default())
            .await
            .unwrap();
        assert_eq!(cal.len(), 1);
        let un = list_unscheduled(&pool, &Filters::default()).await.unwrap();
        assert_eq!(un[0].identifier, "PROJ-2");

        let rels = relations(&pool).await.unwrap();
        assert_eq!(rels.len(), 2);
        assert_eq!(rels[0].r#type, "blocks");
        assert_eq!(rels[0].related_id, "jr_99");
        assert_eq!(filter_options(&pool).await.unwrap().teams[0].key, "PROJ");
        // Both rows share one status id, so it is one status.
        assert_eq!(statuses(&pool).await.unwrap().len(), 1);
        let u = users(&pool).await.unwrap();
        assert_eq!(u[0].name, "Ada");
        assert_eq!(
            u[0].avatar_url.as_deref(),
            Some("https://secure.gravatar.com/avatar/ada")
        );
    }

    #[tokio::test]
    async fn an_older_copy_never_clobbers_a_newer_row_and_detail_keeps_the_description() {
        let (_d, pool) = pool().await;
        let mut with_desc = issue("1", "PROJ-1", "2026-12-06T10:00:00.000+0000", "new", None);
        with_desc["fields"]["description"] = json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Details"}]}]});
        save(&pool, vec![with_desc]).await;
        save(
            &pool,
            vec![issue(
                "1",
                "PROJ-1",
                "2026-12-01T10:00:00.000+0000",
                "done",
                None,
            )],
        )
        .await;
        let d = get_detail(&pool, "jr_1").await.unwrap().unwrap();
        assert_eq!(d.issue.state_type, "unstarted");
        // A later list sync (no description) keeps the cached text.
        save(
            &pool,
            vec![issue(
                "1",
                "PROJ-1",
                "2026-12-07T10:00:00.000+0000",
                "done",
                None,
            )],
        )
        .await;
        let d = get_detail(&pool, "jr_1").await.unwrap().unwrap();
        assert_eq!(d.issue.state_type, "completed");
        assert_eq!(d.issue.description.as_deref(), Some("Details"));
        assert!(get_detail(&pool, "jr_404").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn changing_projects_wipes_the_cache_and_wipe_all_clears_settings() {
        let (_d, pool) = pool().await;
        save_project_keys(&pool, &["PROJ".into()]).await.unwrap();
        save(
            &pool,
            vec![issue(
                "1",
                "PROJ-1",
                "2026-12-05T10:00:00.000+0000",
                "new",
                None,
            )],
        )
        .await;
        crate::db::save_setting(&pool, CURSOR_KEY, "2026-12-05T10:00:00.000Z")
            .await
            .unwrap();
        // Same set: cache survives.
        save_project_keys(&pool, &["PROJ".into()]).await.unwrap();
        assert_eq!(
            list_tasks(&pool, &Filters::default()).await.unwrap().len(),
            1
        );
        // Different set: cache and cursor reset.
        save_project_keys(&pool, &["PROJ".into(), "OPS".into()])
            .await
            .unwrap();
        assert!(list_tasks(&pool, &Filters::default())
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            crate::db::load_setting(&pool, CURSOR_KEY).await.unwrap(),
            None
        );
        assert_eq!(load_project_keys(&pool).await.unwrap(), ["PROJ", "OPS"]);

        crate::db::save_setting(&pool, SITE_KEY, "https://acme.atlassian.net")
            .await
            .unwrap();
        crate::db::save_setting(&pool, "jiraXother", "keep")
            .await
            .unwrap();
        wipe_all(&pool).await.unwrap();
        assert_eq!(
            crate::db::load_setting(&pool, SITE_KEY).await.unwrap(),
            None
        );
        assert!(load_project_keys(&pool).await.unwrap().is_empty());
        assert_eq!(
            crate::db::load_setting(&pool, "jiraXother")
                .await
                .unwrap()
                .as_deref(),
            Some("keep")
        );
    }
}
