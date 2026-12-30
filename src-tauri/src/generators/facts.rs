//! Deterministic fact assembly for the report generators. All rows come from
//! the local SQLite cache — no network. The rendered "fact sheet" is both the
//! LLM's source material and the offline fallback output, so it must read as a
//! usable standup on its own.
//!
//! All window math (Dhaka calendar, workday gaps, week start) happens in the
//! frontend; this module only receives ready-made UTC instants and labels.

use sqlx::SqlitePool;

use super::sections::SectionDef;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportKind {
    Daily,
    Weekly,
}

/// Frontend-computed report window (see `src/lib/reportWindow.ts`).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowArgs {
    pub kind: ReportKind,
    /// UTC instant lower bound of the window (ISO 8601, `Z`).
    pub since: String,
    /// Human label for the window start, e.g. "Thursday" or "Sunday".
    pub since_label: String,
    /// Today's Dhaka calendar date, YYYY-MM-DD.
    pub today: String,
    /// Header date, e.g. "Saturday, July 26".
    pub title_date: String,
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct FactIssue {
    pub identifier: String,
    pub title: String,
    pub state_name: Option<String>,
    pub project_name: Option<String>,
    pub due_date: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlockedIssue {
    pub issue: FactIssue,
    /// "AST-8 (Fix auth)" per blocker, unfinished blockers only.
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct FactPr {
    pub repo: String,
    pub number: i64,
    pub title: Option<String>,
    pub draft: Option<bool>,
    pub ci_status: Option<String>,
    pub review_decision: Option<String>,
}

#[derive(Debug)]
pub struct ReportFacts {
    pub window: WindowArgs,
    pub viewer_name: String,
    /// Completed inside the window (daily: since last workday; weekly: this week).
    pub completed: Vec<FactIssue>,
    pub in_progress: Vec<FactIssue>,
    pub blocked: Vec<BlockedIssue>,
    /// Daily only: due today and not finished.
    pub due_today: Vec<FactIssue>,
    /// Weekly only: created inside the window.
    pub new_this_week: Vec<FactIssue>,
    pub merged_prs: Vec<FactPr>,
    pub open_prs: Vec<FactPr>,
    /// The sections the user chose, in fact-sheet order; only these render.
    pub sections: Vec<&'static SectionDef>,
}

const ISSUE_COLS: &str = "identifier, title, state_name, project_name, due_date";
/// urgent(1) first, none(0) last — same rank the agenda uses.
const PRIO_ORDER: &str = "CASE priority WHEN 0 THEN 5 ELSE priority END, identifier";

/// A tracker whose cached tasks feed the report (module spec 3). Each active
/// tracker contributes its own sections; they are concatenated in order.
#[derive(Debug, Clone, PartialEq)]
pub enum FactSource {
    /// Linear's issue cache, scoped to the viewer.
    Linear { viewer_id: String },
    /// Local tasks assigned to me (the source of truth, not a cache).
    LocalTasks,
    /// Google Tasks: every task is the signed-in user's own.
    GoogleTasks,
    /// Jira's issue cache, scoped to the viewer's account (`jr_<accountId>`).
    Jira { viewer_id: String },
}

/// The task sections one tracker contributes.
#[derive(Debug, Default)]
struct TaskFacts {
    completed: Vec<FactIssue>,
    in_progress: Vec<FactIssue>,
    blocked: Vec<BlockedIssue>,
    due_today: Vec<FactIssue>,
    new_this_week: Vec<FactIssue>,
}

impl TaskFacts {
    fn extend(&mut self, other: TaskFacts) {
        self.completed.extend(other.completed);
        self.in_progress.extend(other.in_progress);
        self.blocked.extend(other.blocked);
        self.due_today.extend(other.due_today);
        self.new_this_week.extend(other.new_this_week);
    }
}

/// What one report draws on: the active trackers and code hosts, and the
/// sections the user chose. Only chosen sections are loaded and rendered.
pub struct FactScope<'a> {
    pub sources: &'a [FactSource],
    /// PR cache tables of the active code hosts (`github_prs`, …).
    pub pr_tables: &'a [&'static str],
    pub sections: Vec<&'static SectionDef>,
}

impl FactScope<'_> {
    fn wants(&self, prefix: &str) -> bool {
        self.sections.iter().any(|s| s.id.starts_with(prefix))
    }

    fn has(&self, id: &str) -> bool {
        self.sections.iter().any(|s| s.id == id)
    }
}

pub async fn assemble(
    pool: &SqlitePool,
    scope: FactScope<'_>,
    viewer_name: &str,
    window: WindowArgs,
) -> Result<ReportFacts, sqlx::Error> {
    let mut tasks = TaskFacts::default();
    if scope.wants("tasks.") {
        for source in scope.sources {
            let part = match source {
                FactSource::Linear { viewer_id } => linear_facts(pool, viewer_id, &window).await?,
                FactSource::LocalTasks => local_facts(pool, &window).await?,
                FactSource::GoogleTasks => google_facts(pool, &window).await?,
                FactSource::Jira { viewer_id } => jira_facts(pool, viewer_id, &window).await?,
            };
            tasks.extend(part);
        }
    }

    // GitHub, Bitbucket and GitLab caches share their columns; 'merged' is the
    // GitHub and GitLab bucket for merged PRs, Bitbucket stamps `merged_at` on
    // 'mine' rows.
    const PR_COLS: &str = "repo, number, title, draft, ci_status, review_decision";
    let mut merged_prs: Vec<FactPr> = Vec::new();
    let mut open_prs: Vec<FactPr> = Vec::new();
    for table in scope.pr_tables {
        if scope.has("prs.merged") {
            merged_prs.extend(
                sqlx::query_as::<_, FactPr>(&format!(
                    "SELECT {PR_COLS} FROM {table}
                     WHERE bucket IN ('merged', 'mine') AND merged_at >= ?1
                     GROUP BY id ORDER BY merged_at"
                ))
                .bind(&window.since)
                .fetch_all(pool)
                .await?,
            );
        }
        if scope.has("prs.open") {
            open_prs.extend(
                sqlx::query_as::<_, FactPr>(&format!(
                    "SELECT {PR_COLS} FROM {table}
                     WHERE bucket = 'mine' AND merged_at IS NULL ORDER BY updated_at DESC"
                ))
                .fetch_all(pool)
                .await?,
            );
        }
    }

    Ok(ReportFacts {
        window,
        viewer_name: viewer_name.to_string(),
        completed: tasks.completed,
        in_progress: tasks.in_progress,
        blocked: tasks.blocked,
        due_today: tasks.due_today,
        new_this_week: tasks.new_this_week,
        merged_prs,
        open_prs,
        sections: scope.sections,
    })
}

/// Linear's sections, read from the issue cache.
async fn linear_facts(
    pool: &SqlitePool,
    viewer_id: &str,
    window: &WindowArgs,
) -> Result<TaskFacts, sqlx::Error> {
    // `completed_at` is NULL for rows cached before migration 0015; fall back
    // to updated_at (a completed issue's last touch is usually its completion).
    let completed: Vec<FactIssue> = sqlx::query_as(&format!(
        "SELECT {ISSUE_COLS} FROM issues
         WHERE assignee_id = ?1 AND archived_at IS NULL AND state_type = 'completed'
           AND COALESCE(completed_at, updated_at) >= ?2
         ORDER BY COALESCE(completed_at, updated_at)"
    ))
    .bind(viewer_id)
    .bind(&window.since)
    .fetch_all(pool)
    .await?;

    let in_progress: Vec<FactIssue> = sqlx::query_as(&format!(
        "SELECT {ISSUE_COLS} FROM issues
         WHERE assignee_id = ?1 AND archived_at IS NULL AND state_type = 'started'
         ORDER BY {PRIO_ORDER}"
    ))
    .bind(viewer_id)
    .fetch_all(pool)
    .await?;

    let blocked = blocked_issues(pool, viewer_id).await?;

    let due_today: Vec<FactIssue> = match window.kind {
        ReportKind::Daily => {
            sqlx::query_as(&format!(
                "SELECT {ISSUE_COLS} FROM issues
                 WHERE assignee_id = ?1 AND archived_at IS NULL AND due_date = ?2
                   AND state_type NOT IN ('completed','canceled')
                 ORDER BY {PRIO_ORDER}"
            ))
            .bind(viewer_id)
            .bind(&window.today)
            .fetch_all(pool)
            .await?
        }
        ReportKind::Weekly => Vec::new(),
    };

    let new_this_week: Vec<FactIssue> = match window.kind {
        ReportKind::Weekly => {
            sqlx::query_as(&format!(
                "SELECT {ISSUE_COLS} FROM issues
                 WHERE assignee_id = ?1 AND archived_at IS NULL AND created_at >= ?2
                 ORDER BY created_at"
            ))
            .bind(viewer_id)
            .bind(&window.since)
            .fetch_all(pool)
            .await?
        }
        ReportKind::Daily => Vec::new(),
    };

    Ok(TaskFacts {
        completed,
        in_progress,
        blocked,
        due_today,
        new_this_week,
    })
}

/// Local tasks assigned to me, as fact rows (identifier = list key + number).
const LOCAL_SELECT: &str =
    "SELECT l.key || '-' || t.number AS identifier, t.title, s.name AS state_name,
        l.name AS project_name, t.due_date
    FROM lt_tasks t JOIN lt_lists l ON l.id = t.list_id
    LEFT JOIN lt_statuses s ON s.id = t.status_id
    WHERE t.assigned_to_me = 1";
const LOCAL_PRIO: &str = "CASE t.priority WHEN 0 THEN 5 ELSE t.priority END, identifier";

/// Local tasks' sections, read from the local-tasks tables.
async fn local_facts(pool: &SqlitePool, window: &WindowArgs) -> Result<TaskFacts, sqlx::Error> {
    let completed = sqlx::query_as(&format!(
        "{LOCAL_SELECT} AND s.category = 'completed' AND COALESCE(t.completed_at, t.updated_at) >= ?1
         ORDER BY COALESCE(t.completed_at, t.updated_at)"
    ))
    .bind(&window.since)
    .fetch_all(pool)
    .await?;
    let in_progress = sqlx::query_as(&format!(
        "{LOCAL_SELECT} AND s.category = 'started' ORDER BY {LOCAL_PRIO}"
    ))
    .fetch_all(pool)
    .await?;
    let due_today = match window.kind {
        ReportKind::Daily => {
            sqlx::query_as(&format!(
                "{LOCAL_SELECT} AND t.due_date = ?1
                   AND COALESCE(s.category, '') NOT IN ('completed','canceled')
                 ORDER BY {LOCAL_PRIO}"
            ))
            .bind(&window.today)
            .fetch_all(pool)
            .await?
        }
        ReportKind::Weekly => Vec::new(),
    };
    let new_this_week = match window.kind {
        ReportKind::Weekly => {
            sqlx::query_as(&format!(
                "{LOCAL_SELECT} AND t.created_at >= ?1 ORDER BY t.created_at"
            ))
            .bind(&window.since)
            .fetch_all(pool)
            .await?
        }
        ReportKind::Daily => Vec::new(),
    };

    #[derive(sqlx::FromRow)]
    struct BlockedRow {
        identifier: String,
        title: String,
        state_name: Option<String>,
        project_name: Option<String>,
        due_date: Option<String>,
        blocker: String,
    }
    let rows: Vec<BlockedRow> = sqlx::query_as(
        "SELECT l.key || '-' || t.number AS identifier, t.title, s.name AS state_name, l.name AS project_name,
                t.due_date, bl.key || '-' || b.number || ' (' || b.title || ')' AS blocker
         FROM lt_relations r
         JOIN lt_tasks t ON t.id = r.related_id
         JOIN lt_lists l ON l.id = t.list_id
         LEFT JOIN lt_statuses s ON s.id = t.status_id
         JOIN lt_tasks b ON b.id = r.task_id
         JOIN lt_lists bl ON bl.id = b.list_id
         LEFT JOIN lt_statuses bs ON bs.id = b.status_id
         WHERE r.type = 'blocks' AND t.assigned_to_me = 1
           AND COALESCE(s.category, '') NOT IN ('completed','canceled')
           AND COALESCE(bs.category, '') NOT IN ('completed','canceled')
         ORDER BY identifier, blocker",
    )
    .fetch_all(pool)
    .await?;
    let mut blocked: Vec<BlockedIssue> = Vec::new();
    for r in rows {
        match blocked
            .last_mut()
            .filter(|b| b.issue.identifier == r.identifier)
        {
            Some(b) => b.blockers.push(r.blocker),
            None => blocked.push(BlockedIssue {
                issue: FactIssue {
                    identifier: r.identifier,
                    title: r.title,
                    state_name: r.state_name,
                    project_name: r.project_name,
                    due_date: r.due_date,
                },
                blockers: vec![r.blocker],
            }),
        }
    }
    Ok(TaskFacts {
        completed,
        in_progress,
        blocked,
        due_today,
        new_this_week,
    })
}

/// Google tasks as fact rows (identifier `GT-<number>`, project = the list).
const GOOGLE_SELECT: &str = "SELECT 'GT-' || t.number AS identifier, t.title,
        CASE t.completed WHEN 1 THEN 'Done' ELSE 'To do' END AS state_name,
        l.title AS project_name, t.due_date
    FROM google_tasks t JOIN google_task_lists l ON l.id = t.list_id";

/// Google Tasks' sections. It has no "started" state, relations or creation
/// time, so only completed and due-today tasks are reported.
async fn google_facts(pool: &SqlitePool, window: &WindowArgs) -> Result<TaskFacts, sqlx::Error> {
    let completed = sqlx::query_as(&format!(
        "{GOOGLE_SELECT} WHERE t.completed = 1 AND COALESCE(t.completed_at, t.updated_at) >= ?1
         ORDER BY COALESCE(t.completed_at, t.updated_at)"
    ))
    .bind(&window.since)
    .fetch_all(pool)
    .await?;
    let due_today = match window.kind {
        ReportKind::Daily => {
            sqlx::query_as(&format!(
                "{GOOGLE_SELECT} WHERE t.completed = 0 AND t.due_date = ?1 ORDER BY t.number"
            ))
            .bind(&window.today)
            .fetch_all(pool)
            .await?
        }
        ReportKind::Weekly => Vec::new(),
    };
    Ok(TaskFacts {
        completed,
        due_today,
        ..Default::default()
    })
}

/// Jira issues assigned to the viewer, as fact rows (project = the Jira project key).
const JIRA_SELECT: &str = "SELECT identifier, title, state_name, team_key AS project_name, due_date
    FROM jira_issues WHERE assignee_id = ?1";

/// Jira's sections, read from the (read-only) Jira cache.
async fn jira_facts(
    pool: &SqlitePool,
    viewer_id: &str,
    window: &WindowArgs,
) -> Result<TaskFacts, sqlx::Error> {
    let completed = sqlx::query_as(&format!(
        "{JIRA_SELECT} AND state_type = 'completed' AND COALESCE(completed_at, updated_at) >= ?2
         ORDER BY COALESCE(completed_at, updated_at)"
    ))
    .bind(viewer_id)
    .bind(&window.since)
    .fetch_all(pool)
    .await?;
    let in_progress = sqlx::query_as(&format!(
        "{JIRA_SELECT} AND state_type = 'started' ORDER BY {PRIO_ORDER}"
    ))
    .bind(viewer_id)
    .fetch_all(pool)
    .await?;
    let due_today = match window.kind {
        ReportKind::Daily => {
            sqlx::query_as(&format!(
                "{JIRA_SELECT} AND due_date = ?2 AND state_type NOT IN ('completed','canceled')
                 ORDER BY {PRIO_ORDER}"
            ))
            .bind(viewer_id)
            .bind(&window.today)
            .fetch_all(pool)
            .await?
        }
        ReportKind::Weekly => Vec::new(),
    };
    let new_this_week = match window.kind {
        ReportKind::Weekly => {
            sqlx::query_as(&format!(
                "{JIRA_SELECT} AND created_at >= ?2 ORDER BY created_at"
            ))
            .bind(viewer_id)
            .bind(&window.since)
            .fetch_all(pool)
            .await?
        }
        ReportKind::Daily => Vec::new(),
    };

    // Blocked: an unfinished issue with a `blocked_by` link to an unfinished
    // issue (the cached link carries the blocker's own state).
    #[derive(sqlx::FromRow)]
    struct Row {
        identifier: String,
        title: String,
        state_name: Option<String>,
        project_name: Option<String>,
        due_date: Option<String>,
        related_identifier: Option<String>,
        related_title: Option<String>,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT i.identifier, i.title, i.state_name, i.team_key AS project_name, i.due_date,
                r.related_identifier, r.related_title
         FROM jira_issues i JOIN jira_relations r ON r.issue_id = i.id
         WHERE i.assignee_id = ?1 AND i.state_type NOT IN ('completed','canceled')
           AND r.type = 'blocked_by'
           AND COALESCE(r.related_state_type, '') NOT IN ('completed','canceled')
         ORDER BY i.identifier, r.related_identifier",
    )
    .bind(viewer_id)
    .fetch_all(pool)
    .await?;
    let mut blocked: Vec<BlockedIssue> = Vec::new();
    for r in rows {
        let blocker = match (&r.related_identifier, &r.related_title) {
            (Some(id), Some(t)) => format!("{id} ({t})"),
            (Some(id), None) => id.clone(),
            _ => "unknown issue".to_string(),
        };
        match blocked
            .last_mut()
            .filter(|b| b.issue.identifier == r.identifier)
        {
            Some(b) => b.blockers.push(blocker),
            None => blocked.push(BlockedIssue {
                issue: FactIssue {
                    identifier: r.identifier,
                    title: r.title,
                    state_name: r.state_name,
                    project_name: r.project_name,
                    due_date: r.due_date,
                },
                blockers: vec![blocker],
            }),
        }
    }
    Ok(TaskFacts {
        completed,
        in_progress,
        blocked,
        due_today,
        new_this_week,
    })
}

/// The viewer's unfinished issues that have at least one unfinished blocker
/// (the relations cache stores both directions, so `blocked_by` rows exist).
async fn blocked_issues(
    pool: &SqlitePool,
    viewer_id: &str,
) -> Result<Vec<BlockedIssue>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        identifier: String,
        title: String,
        state_name: Option<String>,
        project_name: Option<String>,
        due_date: Option<String>,
        related_identifier: Option<String>,
        related_title: Option<String>,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT i.identifier, i.title, i.state_name, i.project_name, i.due_date,
                r.related_identifier, r.related_title
         FROM issues i JOIN relations r ON r.issue_id = i.id
         WHERE i.assignee_id = ?1 AND i.archived_at IS NULL
           AND i.state_type NOT IN ('completed','canceled')
           AND r.type = 'blocked_by'
           AND COALESCE(r.related_state_type, '') NOT IN ('completed','canceled')
         ORDER BY i.identifier, r.related_identifier",
    )
    .bind(viewer_id)
    .fetch_all(pool)
    .await?;

    let mut out: Vec<BlockedIssue> = Vec::new();
    for r in rows {
        let blocker = match (&r.related_identifier, &r.related_title) {
            (Some(id), Some(t)) => format!("{id} ({t})"),
            (Some(id), None) => id.clone(),
            _ => "unknown issue".to_string(),
        };
        match out
            .last_mut()
            .filter(|b| b.issue.identifier == r.identifier)
        {
            Some(b) => b.blockers.push(blocker),
            None => out.push(BlockedIssue {
                issue: FactIssue {
                    identifier: r.identifier,
                    title: r.title,
                    state_name: r.state_name,
                    project_name: r.project_name,
                    due_date: r.due_date,
                },
                blockers: vec![blocker],
            }),
        }
    }
    Ok(out)
}

// ---- Rendering ----

pub(super) fn issue_line(i: &FactIssue) -> String {
    let mut s = format!("- {} — {}", i.identifier, i.title);
    if let Some(p) = &i.project_name {
        s.push_str(&format!(" [{p}]"));
    }
    s
}

pub(super) fn pr_line(p: &FactPr, merged: bool) -> String {
    let title = p.title.as_deref().unwrap_or("(untitled)");
    let mut s = format!("- {}#{} — {}", p.repo, p.number, title);
    if merged {
        return s;
    }
    let mut notes: Vec<&str> = Vec::new();
    if p.draft == Some(true) {
        notes.push("draft");
    }
    match p.ci_status.as_deref() {
        Some("failure") => notes.push("CI failing"),
        Some("pending") => notes.push("CI running"),
        _ => {}
    }
    match p.review_decision.as_deref() {
        Some("approved") => notes.push("approved"),
        Some("changes_requested") => notes.push("changes requested"),
        Some("review_required") => notes.push("awaiting review"),
        _ => {}
    }
    if !notes.is_empty() {
        s.push_str(&format!(" ({})", notes.join(", ")));
    }
    s
}

fn section(out: &mut String, heading: &str, lines: Vec<String>) {
    out.push_str(&format!("\n## {heading}\n"));
    if lines.is_empty() {
        out.push_str("- Nothing to report.\n");
    } else {
        for l in lines {
            out.push_str(&l);
            out.push('\n');
        }
    }
}

/// Deterministic markdown fact sheet — the offline fallback output and the
/// LLM's only source of truth.
pub fn render_fact_sheet(f: &ReportFacts) -> String {
    let w = &f.window;
    let mut out = match w.kind {
        ReportKind::Daily => format!(
            "# Daily scrum — {}\n_Covering work since {} · {}_\n",
            w.title_date, w.since_label, f.viewer_name
        ),
        ReportKind::Weekly => format!(
            "# Weekly review — {}\n_Week starting {} · {}_\n",
            w.title_date, w.since_label, f.viewer_name
        ),
    };

    for def in &f.sections {
        section(&mut out, &(def.heading)(w), (def.lines)(f));
    }
    out
}

/// (system, user) messages for the LLM. The model only rewrites the facts into
/// prose — bucketing already happened here, which keeps small local models honest.
pub fn build_prompt(f: &ReportFacts, fact_sheet: &str) -> (String, String) {
    let what = match f.window.kind {
        ReportKind::Daily => "daily scrum update",
        ReportKind::Weekly => "weekly review",
    };
    let headings = f
        .sections
        .iter()
        .map(|s| format!("'**{}**'", (s.heading)(&f.window)))
        .collect::<Vec<_>>()
        .join(", ");
    let system = format!(
        "You write a software engineer's {what}. Write in first person as {name}. \
         Use ONLY the facts provided — never invent tasks, issues, numbers, or details. \
         Output plain Markdown with exactly these sections, in this order, one for each section of the facts: {headings}. \
         Short bullet points; keep issue ids (like AST-12) and PR references. \
         If a section has nothing, write '- Nothing to report.' \
         No preamble, no sign-off, no commentary.",
        name = f.viewer_name,
    );
    (system, format!("Facts:\n\n{fact_sheet}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::issues::{upsert_issue, IssueRecord, RelationRecord};

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn rec(id: &str, state_type: &str) -> IssueRecord {
        IssueRecord {
            id: id.into(),
            identifier: format!("AST-{id}"),
            title: format!("Task {id}"),
            description: None,
            due_date: None,
            started_at: None,
            completed_at: None,
            priority: 0,
            url: "u".into(),
            state_id: None,
            state_name: Some(state_type.into()),
            state_type: Some(state_type.into()),
            state_color: None,
            assignee_id: Some("me".into()),
            assignee_name: Some("Abrar".into()),
            team_id: None,
            team_key: None,
            project_id: None,
            project_name: None,
            parent_id: None,
            estimate: None,
            cycle_name: None,
            cycle_number: None,
            milestone_name: None,
            link_count: 0,
            pr_count: 0,
            attachments_truncated: false,
            created_at: "2026-07-01T00:00:00.000Z".into(),
            updated_at: "2026-07-01T00:00:00.000Z".into(),
            archived_at: None,
            raw_json: "{}".into(),
        }
    }

    async fn insert(pool: &SqlitePool, r: &IssueRecord) {
        let mut tx = pool.begin().await.unwrap();
        upsert_issue(&mut tx, r).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn insert_relation(pool: &SqlitePool, issue_id: &str, r: &RelationRecord) {
        let mut tx = pool.begin().await.unwrap();
        crate::db::issues::replace_relations(&mut tx, issue_id, std::slice::from_ref(r))
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    /// Every section on offer for `kind` with all three code hosts active;
    /// `prs` picks whether any PR cache is read at all.
    fn scope<'a>(sources: &'a [FactSource], prs: bool, kind: ReportKind) -> FactScope<'a> {
        use crate::modules::ModuleId::*;
        let enabled = [
            Reports,
            Linear,
            LocalTasks,
            GoogleTasks,
            Jira,
            Github,
            Bitbucket,
            Gitlab,
        ]
        .into_iter()
        .collect();
        FactScope {
            sources,
            pr_tables: if prs { &["github_prs"] } else { &[] },
            sections: crate::generators::sections::selected(kind, None, &enabled),
        }
    }

    fn linear(viewer_id: &str) -> Vec<FactSource> {
        vec![FactSource::Linear {
            viewer_id: viewer_id.into(),
        }]
    }

    #[tokio::test]
    async fn local_tasks_feed_their_own_sections() {
        use crate::local_tasks::db as lt;
        let (_d, pool) = pool().await;
        lt::ensure_seeded(&pool).await.unwrap();
        let tree = lt::load_tree(&pool).await.unwrap();
        let list = tree.lists[0].id.clone();
        let status = |cat: &str| {
            tree.statuses
                .iter()
                .find(|s| s.category == cat)
                .unwrap()
                .id
                .clone()
        };
        let mk = |title: &str, state: String, due: Option<&str>| lt::CreateTaskInput {
            list_id: list.clone(),
            title: title.into(),
            status_id: Some(state),
            assigned_to_me: Some(true),
            due_date: due.map(Into::into),
            ..Default::default()
        };
        let doing = lt::create_task(&pool, &mk("Doing", status("started"), None))
            .await
            .unwrap();
        let blocker = lt::create_task(
            &pool,
            &mk("Blocker", status("unstarted"), Some("2026-07-26")),
        )
        .await
        .unwrap();
        lt::create_relation(&pool, &blocker.id, &doing.id, "blocks")
            .await
            .unwrap();
        let mut theirs = mk("Not mine", status("started"), None);
        theirs.assigned_to_me = Some(false);
        lt::create_task(&pool, &theirs).await.unwrap();

        let f = assemble(
            &pool,
            scope(&[FactSource::LocalTasks], false, ReportKind::Daily),
            "Me",
            daily_window(),
        )
        .await
        .unwrap();
        assert_eq!(f.in_progress.len(), 1);
        assert_eq!(f.in_progress[0].identifier, "TASK-1");
        assert_eq!(f.due_today[0].title, "Blocker");
        assert_eq!(f.blocked[0].blockers, vec!["TASK-2 (Blocker)".to_string()]);
    }

    #[tokio::test]
    async fn google_tasks_feed_completed_and_due_today() {
        use crate::db::google_tasks as gt;
        use crate::google::tasks::{ParsedList, ParsedTask};
        let (_d, pool) = pool().await;
        gt::upsert_lists(
            &pool,
            &[ParsedList {
                id: "L1".into(),
                title: "Home".into(),
            }],
        )
        .await
        .unwrap();
        let task = |id: &str, completed: bool, due: Option<&str>, when: &str| ParsedTask {
            id: id.into(),
            parent: None,
            title: format!("task {id}"),
            notes: None,
            completed,
            completed_at: completed.then(|| when.to_string()),
            due_date: due.map(Into::into),
            position: id.into(),
            web_link: None,
            updated: when.into(),
        };
        let w = daily_window();
        for t in [
            task("1", true, None, "2099-01-01T00:00:00.000Z"),
            task("2", true, None, "2000-01-01T00:00:00.000Z"),
            task(
                "3",
                false,
                Some(w.today.as_str()),
                "2000-01-01T00:00:00.000Z",
            ),
            task("4", false, Some("2000-01-01"), "2000-01-01T00:00:00.000Z"),
        ] {
            gt::upsert_task(&pool, "gt_L1", &t, "now").await.unwrap();
        }
        let f = assemble(
            &pool,
            scope(&[FactSource::GoogleTasks], false, ReportKind::Daily),
            "Me",
            w,
        )
        .await
        .unwrap();
        assert_eq!(f.completed.len(), 1);
        assert_eq!(f.completed[0].identifier, "GT-1");
        assert_eq!(f.completed[0].project_name.as_deref(), Some("Home"));
        assert_eq!(f.due_today.len(), 1);
        assert_eq!(f.due_today[0].title, "task 3");
    }

    #[tokio::test]
    async fn jira_feeds_my_completed_in_progress_blocked_and_due_today() {
        let (_d, pool) = pool().await;
        let w = daily_window();
        let issue = |id: &str, assignee: &str, state: &str, due: Option<&str>, done: &str| {
            let due = due.map(String::from);
            let done = done.to_string();
            let (id, assignee, state) = (id.to_string(), assignee.to_string(), state.to_string());
            let pool = pool.clone();
            async move {
                sqlx::query(
                    "INSERT INTO jira_issues (id, identifier, title, url, state_name, state_type,
                        assignee_id, team_key, due_date, created_at, updated_at, completed_at)
                     VALUES (?1, 'PROJ-' || ?1, 'issue ' || ?1, 'u', ?3, ?3, ?2, 'PROJ', ?4,
                        '2000-01-01T00:00:00.000Z', ?5, ?5)",
                )
                .bind(id)
                .bind(assignee)
                .bind(state)
                .bind(due)
                .bind(done)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        let old = "2000-01-01T00:00:00.000Z";
        // Mine: done now, done long ago, started (blocked), due today.
        issue("1", "jr_me", "completed", None, "2099-01-01T00:00:00.000Z").await;
        issue("2", "jr_me", "completed", None, old).await;
        issue("3", "jr_me", "started", None, old).await;
        issue("4", "jr_me", "unstarted", Some(w.today.as_str()), old).await;
        // Someone else's issue never shows.
        issue(
            "5",
            "jr_other",
            "completed",
            None,
            "2099-01-01T00:00:00.000Z",
        )
        .await;
        for (blocker_state, blocker) in [("started", "PROJ-9"), ("completed", "PROJ-8")] {
            sqlx::query(
                "INSERT INTO jira_relations (issue_id, type, related_id, related_identifier,
                    related_title, related_state_type)
                 VALUES ('3', 'blocked_by', 'x' || ?1, ?1, 'blocker', ?2)",
            )
            .bind(blocker)
            .bind(blocker_state)
            .execute(&pool)
            .await
            .unwrap();
        }
        let f = assemble(
            &pool,
            scope(
                &[FactSource::Jira {
                    viewer_id: "jr_me".into(),
                }],
                false,
                ReportKind::Daily,
            ),
            "Me",
            w,
        )
        .await
        .unwrap();
        assert_eq!(f.completed.len(), 1);
        assert_eq!(f.completed[0].identifier, "PROJ-1");
        assert_eq!(f.completed[0].project_name.as_deref(), Some("PROJ"));
        assert_eq!(f.in_progress.len(), 1);
        assert_eq!(f.in_progress[0].identifier, "PROJ-3");
        assert_eq!(f.due_today.len(), 1);
        assert_eq!(f.due_today[0].identifier, "PROJ-4");
        // Only the unfinished blocker counts.
        assert_eq!(f.blocked.len(), 1);
        assert_eq!(f.blocked[0].blockers, vec!["PROJ-9 (blocker)".to_string()]);
    }

    #[tokio::test]
    async fn no_tracker_sources_means_no_task_sections() {
        let (_d, pool) = pool().await;
        let mut started = rec("1", "started");
        started.priority = 1;
        insert(&pool, &started).await;
        let f = assemble(
            &pool,
            scope(&[], true, ReportKind::Daily),
            "Abrar",
            daily_window(),
        )
        .await
        .unwrap();
        assert!(f.in_progress.is_empty());
        assert!(f.completed.is_empty());
        let with = assemble(
            &pool,
            scope(&linear("me"), true, ReportKind::Daily),
            "Abrar",
            daily_window(),
        )
        .await
        .unwrap();
        assert_eq!(with.in_progress.len(), 1);
    }

    fn daily_window() -> WindowArgs {
        WindowArgs {
            kind: ReportKind::Daily,
            since: "2026-07-23T18:00:00.000Z".into(), // Jul 24 00:00 Dhaka
            since_label: "Thursday".into(),
            today: "2026-07-26".into(),
            title_date: "Sunday, July 26".into(),
        }
    }

    #[tokio::test]
    async fn buckets_respect_assignee_window_and_state() {
        let (_d, pool) = pool().await;

        // Completed inside the window via completed_at.
        let mut done = rec("1", "completed");
        done.completed_at = Some("2026-07-24T09:00:00.000Z".into());
        insert(&pool, &done).await;
        // Completed but BEFORE the window — excluded.
        let mut old = rec("2", "completed");
        old.completed_at = Some("2026-07-20T09:00:00.000Z".into());
        insert(&pool, &old).await;
        // NULL completed_at falls back to updated_at (inside window).
        let mut legacy = rec("3", "completed");
        legacy.updated_at = "2026-07-25T01:00:00.000Z".into();
        insert(&pool, &legacy).await;
        // Someone else's — excluded.
        let mut other = rec("4", "completed");
        other.assignee_id = Some("them".into());
        other.completed_at = Some("2026-07-24T09:00:00.000Z".into());
        insert(&pool, &other).await;
        // In progress + due today.
        let mut wip = rec("5", "started");
        wip.due_date = Some("2026-07-26".into());
        insert(&pool, &wip).await;

        let f = assemble(
            &pool,
            scope(&linear("me"), true, ReportKind::Daily),
            "Abrar",
            daily_window(),
        )
        .await
        .unwrap();
        let ids: Vec<&str> = f.completed.iter().map(|i| i.identifier.as_str()).collect();
        assert_eq!(ids, vec!["AST-1", "AST-3"]);
        assert_eq!(f.in_progress.len(), 1);
        assert_eq!(f.due_today[0].identifier, "AST-5");
        assert!(f.blocked.is_empty());
    }

    #[tokio::test]
    async fn blocked_lists_only_unfinished_blockers() {
        let (_d, pool) = pool().await;
        insert(&pool, &rec("1", "started")).await;
        // Blocked by an unfinished issue → counts.
        insert_relation(
            &pool,
            "1",
            &RelationRecord {
                related_issue_id: "9".into(),
                r#type: "blocked_by".into(),
                related_identifier: Some("AST-9".into()),
                related_title: Some("Auth fix".into()),
                related_state_name: Some("In Progress".into()),
                related_state_type: Some("started".into()),
                related_state_color: None,
            },
        )
        .await;
        // Blocked by a DONE issue → not blocked.
        insert(&pool, &rec("2", "started")).await;
        insert_relation(
            &pool,
            "2",
            &RelationRecord {
                related_issue_id: "8".into(),
                r#type: "blocked_by".into(),
                related_identifier: Some("AST-8".into()),
                related_title: None,
                related_state_name: None,
                related_state_type: Some("completed".into()),
                related_state_color: None,
            },
        )
        .await;

        let f = assemble(
            &pool,
            scope(&linear("me"), true, ReportKind::Daily),
            "Abrar",
            daily_window(),
        )
        .await
        .unwrap();
        assert_eq!(f.blocked.len(), 1);
        assert_eq!(f.blocked[0].issue.identifier, "AST-1");
        assert_eq!(f.blocked[0].blockers, vec!["AST-9 (Auth fix)"]);
    }

    #[tokio::test]
    async fn weekly_includes_new_issues_and_skips_due_today() {
        let (_d, pool) = pool().await;
        let mut fresh = rec("1", "unstarted");
        fresh.created_at = "2026-07-24T05:00:00.000Z".into();
        insert(&pool, &fresh).await;

        let mut w = daily_window();
        w.kind = ReportKind::Weekly;
        let f = assemble(
            &pool,
            scope(&linear("me"), true, ReportKind::Weekly),
            "Abrar",
            w,
        )
        .await
        .unwrap();
        assert_eq!(f.new_this_week[0].identifier, "AST-1");
        assert!(f.due_today.is_empty());
    }

    #[tokio::test]
    async fn prs_come_from_merged_and_mine_buckets() {
        let (_d, pool) = pool().await;
        for (id, bucket, merged_at) in [
            ("o/r#1", "merged", Some("2026-07-24T10:00:00Z")),
            ("o/r#2", "merged", Some("2026-07-01T10:00:00Z")), // before window
            ("o/r#3", "mine", None),
        ] {
            sqlx::query(
                "INSERT INTO github_prs (id, bucket, repo, number, title, draft, ci_status,
                   review_decision, updated_at, synced_at, merged_at)
                 VALUES (?1, ?2, 'o/r', ?3, 'PR', 0, 'success', 'approved', 't', 't', ?4)",
            )
            .bind(id)
            .bind(bucket)
            .bind(id.rsplit('#').next().unwrap().parse::<i64>().unwrap())
            .bind(merged_at)
            .execute(&pool)
            .await
            .unwrap();
        }
        let f = assemble(
            &pool,
            scope(&linear("me"), true, ReportKind::Daily),
            "Abrar",
            daily_window(),
        )
        .await
        .unwrap();
        assert_eq!(f.merged_prs.len(), 1);
        assert_eq!(f.merged_prs[0].number, 1);
        assert_eq!(f.open_prs.len(), 1);
        assert_eq!(f.open_prs[0].review_decision.as_deref(), Some("approved"));
    }

    #[tokio::test]
    async fn assemble_without_code_host_skips_prs() {
        let (_d, pool) = pool().await;
        for (id, bucket, merged_at) in [
            ("o/r#1", "merged", Some("2026-07-24T10:00:00Z")),
            ("o/r#3", "mine", None),
        ] {
            sqlx::query(
                "INSERT INTO github_prs (id, bucket, repo, number, title, draft, ci_status,
                   review_decision, updated_at, synced_at, merged_at)
                 VALUES (?1, ?2, 'o/r', ?3, 'PR', 0, 'success', 'approved', 't', 't', ?4)",
            )
            .bind(id)
            .bind(bucket)
            .bind(id.rsplit('#').next().unwrap().parse::<i64>().unwrap())
            .bind(merged_at)
            .execute(&pool)
            .await
            .unwrap();
        }
        let off = assemble(
            &pool,
            scope(&linear("me"), false, ReportKind::Daily),
            "Abrar",
            daily_window(),
        )
        .await
        .unwrap();
        assert!(off.merged_prs.is_empty());
        assert!(off.open_prs.is_empty());
        let on = assemble(
            &pool,
            scope(&linear("me"), true, ReportKind::Daily),
            "Abrar",
            daily_window(),
        )
        .await
        .unwrap();
        assert_eq!(on.merged_prs.len(), 1);
        assert_eq!(on.open_prs.len(), 1);
    }

    #[tokio::test]
    async fn fact_sheet_renders_all_sections() {
        let (_d, pool) = pool().await;
        let mut done = rec("1", "completed");
        done.completed_at = Some("2026-07-24T09:00:00.000Z".into());
        done.project_name = Some("Astryn".into());
        insert(&pool, &done).await;

        let f = assemble(
            &pool,
            scope(&linear("me"), true, ReportKind::Daily),
            "Abrar",
            daily_window(),
        )
        .await
        .unwrap();
        let sheet = render_fact_sheet(&f);
        assert!(sheet.starts_with("# Daily scrum — Sunday, July 26"));
        assert!(sheet.contains("## Done since Thursday"));
        assert!(sheet.contains("- AST-1 — Task 1 [Astryn]"));
        assert!(sheet.contains("## In progress\n- Nothing to report."));
        assert!(sheet.contains("## Due today"));
        assert!(sheet.contains("## Blocked"));
        assert!(sheet.contains("## Merged pull requests\n- Nothing to report."));
        assert!(sheet.contains("## Open pull requests"));

        let (system, user) = build_prompt(&f, &sheet);
        assert!(system.contains("as Abrar"));
        assert!(system.contains("Done since Thursday"));
        assert!(user.contains("AST-1"));
    }

    #[tokio::test]
    async fn only_chosen_sections_reach_the_fact_sheet_and_the_prompt() {
        use crate::generators::sections::selected;
        use crate::modules::ModuleId::*;
        let (_d, pool) = pool().await;
        let mut wip = rec("1", "started");
        wip.title = "Ship it".into();
        insert(&pool, &wip).await;
        let mut done = rec("2", "completed");
        done.completed_at = Some("2026-07-24T09:00:00.000Z".into());
        insert(&pool, &done).await;

        let enabled = [Reports, Linear, Github].into_iter().collect();
        let only_wip = selected(
            ReportKind::Daily,
            Some(r#"["tasks.in_progress"]"#),
            &enabled,
        );
        let sources = linear("me");
        let f = assemble(
            &pool,
            FactScope {
                sources: &sources,
                pr_tables: &["github_prs"],
                sections: only_wip,
            },
            "Abrar",
            daily_window(),
        )
        .await
        .unwrap();
        let sheet = render_fact_sheet(&f);
        assert!(sheet.contains("## In progress\n- AST-1 — Ship it"));
        assert!(!sheet.contains("Done since") && !sheet.contains("Blocked"));
        assert!(!sheet.contains("AST-2"), "unchosen sections aren't loaded");

        let (system, _) = build_prompt(&f, &sheet);
        assert!(system.contains("'**In progress**'"));
        assert!(!system.contains("Blocked") && !system.contains("Since Thursday"));
    }

    #[tokio::test]
    async fn pull_requests_from_every_active_code_host_are_merged() {
        use crate::db::code_host::{BITBUCKET, GITHUB, GITLAB};
        let (_d, pool) = pool().await;
        for (t, repo) in [
            (GITHUB.prs, "o/gh"),
            (BITBUCKET.prs, "w/bb"),
            (GITLAB.prs, "g/s/gl"),
        ] {
            for (id, bucket, merged_at) in [
                (format!("{repo}#1"), "mine", None),
                (format!("{repo}#2"), "mine", Some("2026-07-24T10:00:00Z")),
            ] {
                sqlx::query(&format!(
                    "INSERT INTO {t} (id, bucket, repo, number, title, updated_at, synced_at, merged_at)
                     VALUES (?1, ?2, ?3, 1, 'PR', 't', 't', ?4)"
                ))
                .bind(id)
                .bind(bucket)
                .bind(repo)
                .bind(merged_at)
                .execute(&pool)
                .await
                .unwrap();
            }
        }
        let tables = [GITHUB.prs, BITBUCKET.prs, GITLAB.prs];
        let mut sc = scope(&[], false, ReportKind::Daily);
        sc.pr_tables = &tables;
        let f = assemble(&pool, sc, "Abrar", daily_window()).await.unwrap();
        let repos = |v: &[FactPr]| v.iter().map(|p| p.repo.clone()).collect::<Vec<_>>();
        assert_eq!(repos(&f.merged_prs), ["o/gh", "w/bb", "g/s/gl"]);
        assert_eq!(repos(&f.open_prs), ["o/gh", "w/bb", "g/s/gl"]);
    }
}
