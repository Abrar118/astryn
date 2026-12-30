//! Jira wire format to the neutral task shapes: search/issue/comment parsing
//! and the status, priority, sprint and link mappings.

use serde_json::{json, Value};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

use super::adf::adf_to_markdown;
use super::{prefixed, JiraError};

/// Issues per search page (the enhanced search accepts far more; 100 keeps bodies small).
pub const PAGE_SIZE: u32 = 100;
/// Pages fetched per sync run; a run stops there and resumes from the cursor next time.
pub const MAX_PAGES: usize = 50;
/// Pages of the project catalog.
pub const PROJECT_MAX_PAGES: usize = 20;
/// Comments fetched for one issue.
pub const COMMENT_LIMIT: u32 = 100;

/// Fields every list/detail fetch asks for (the sprint custom field is appended).
const BASE_FIELDS: [&str; 15] = [
    "summary",
    "status",
    "assignee",
    "reporter",
    "priority",
    "labels",
    "duedate",
    "created",
    "updated",
    "resolutiondate",
    "parent",
    "issuetype",
    "project",
    "issuelinks",
    "subtasks",
];

pub fn field_list(sprint_field: Option<&str>) -> Vec<String> {
    BASE_FIELDS
        .iter()
        .map(|f| f.to_string())
        .chain(sprint_field.map(str::to_string))
        .collect()
}

/// The `/field` entry that holds sprints, as a custom field id.
pub fn find_sprint_field(fields: &Value) -> Option<String> {
    fields.as_array()?.iter().find_map(|f| {
        let custom = f.get("schema")?.get("custom")?.as_str()?;
        (custom == "com.pyxis.greenhopper.jira:gh-sprint")
            .then(|| f.get("id")?.as_str().map(str::to_string))
            .flatten()
    })
}

// ── Mappings ────────────────────────────────────────────────────────────────

/// Jira status category key to the neutral state type.
pub fn state_type(category_key: &str) -> &'static str {
    match category_key {
        "indeterminate" => "started",
        "done" => "completed",
        _ => "unstarted",
    }
}

pub fn state_color(state_type: &str) -> &'static str {
    match state_type {
        "started" => "#f2c94c",
        "completed" => "#5e6ad2",
        _ => "#95a2b3",
    }
}

/// Jira priority to the neutral scale (0 none, 1 urgent, 2 high, 3 medium, 4 low).
/// Names win; the default scheme's ids (1 = Highest … 5 = Lowest) are the fallback.
pub fn priority_scale(name: Option<&str>, id: Option<&str>) -> i64 {
    match name.map(|n| n.trim().to_ascii_lowercase()).as_deref() {
        Some("highest" | "blocker" | "critical") => 1,
        Some("high" | "major") => 2,
        Some("medium" | "normal") => 3,
        Some("low" | "minor" | "lowest" | "trivial") => 4,
        _ => match id {
            Some("1") => 1,
            Some("2") => 2,
            Some("3") => 3,
            Some("4" | "5") => 4,
            _ => 0,
        },
    }
}

/// A link's relation type from this issue's side. `outward` is true when the
/// other issue is the link's outward end (this issue "blocks" it).
pub fn relation_type(link_type: &Value, outward: bool) -> &'static str {
    let text = ["name", "inward", "outward"]
        .iter()
        .filter_map(|k| link_type.get(k).and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    if text.contains("block") {
        if outward {
            "blocks"
        } else {
            "blocked_by"
        }
    } else if text.contains("duplicate") {
        "duplicate"
    } else {
        "related"
    }
}

/// Jira's `2024-05-01T10:20:30.123+0000` as fixed-width UTC
/// (`2024-05-01T10:20:30.123Z`), so stored timestamps order as strings.
pub fn normalize_ts(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let split = raw.len().checked_sub(5)?;
    let rfc = if raw.ends_with('Z') {
        raw.to_string()
    } else if matches!(raw.as_bytes().get(split), Some(b'+' | b'-')) && raw.is_char_boundary(split)
    {
        format!("{}:{}", &raw[..split + 3], &raw[split + 3..])
    } else {
        raw.to_string()
    };
    let parsed = OffsetDateTime::parse(&rfc, &Rfc3339)
        .ok()?
        .to_offset(time::UtcOffset::UTC);
    let fmt = time::format_description::parse_borrowed::<2>(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z",
    )
    .ok()?;
    parsed.format(&fmt).ok()
}

// ── Parsed shapes ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedLink {
    pub r#type: &'static str,
    pub related_id: String,
    pub related_key: Option<String>,
    pub related_title: Option<String>,
    pub related_state_name: Option<String>,
    pub related_state_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedRef {
    pub id: String,
    pub key: String,
    pub title: String,
    pub state_name: Option<String>,
    pub state_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedIssue {
    /// Neutral id (`jr_` + Jira's numeric id).
    pub id: String,
    pub key: String,
    pub title: String,
    pub state_id: Option<String>,
    pub state_name: Option<String>,
    pub state_type: &'static str,
    pub assignee_id: Option<String>,
    pub assignee_name: Option<String>,
    /// The assignee's avatar (public https image), when Jira sent one.
    pub assignee_avatar: Option<String>,
    pub reporter_name: Option<String>,
    pub priority: i64,
    pub labels: Vec<String>,
    pub due_date: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    pub parent: Option<ParsedRef>,
    pub issue_type: Option<String>,
    pub team_id: Option<String>,
    pub team_key: Option<String>,
    pub team_name: Option<String>,
    pub sprint: Option<(i64, String)>,
    pub links: Vec<ParsedLink>,
    pub subtasks: Vec<ParsedRef>,
    /// Markdown; set only when the response carried a description (detail fetch).
    pub description: Option<String>,
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

/// A user's avatar: the largest small rendition, https only (it is shown as an `<img>`).
fn avatar_url(user: &Value) -> Option<String> {
    let urls = user.get("avatarUrls")?;
    ["48x48", "32x32", "24x24", "16x16"]
        .iter()
        .find_map(|k| s(urls, k))
        .filter(|u| u.starts_with("https://"))
}

fn issue_ref(v: &Value) -> Option<ParsedRef> {
    let id = s(v, "id")?;
    let fields = v.get("fields");
    let f = |k: &str| fields.and_then(|f| f.get(k));
    let status = f("status");
    Some(ParsedRef {
        id: prefixed(&id),
        key: s(v, "key").unwrap_or_default(),
        title: f("summary")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        state_name: status.and_then(|st| s(st, "name")),
        state_type: status
            .and_then(|st| st.get("statusCategory"))
            .and_then(|c| s(c, "key"))
            .map(|k| state_type(&k).to_string()),
    })
}

/// The sprint a task shows: active, else upcoming, else the latest closed one.
fn pick_sprint(value: Option<&Value>) -> Option<(i64, String)> {
    let sprints = value?.as_array()?;
    let rank = |sp: &Value| match sp.get("state").and_then(Value::as_str) {
        Some("active") => 2,
        Some("future") => 1,
        _ => 0,
    };
    let best = sprints
        .iter()
        .filter(|sp| sp.get("id").and_then(Value::as_i64).is_some())
        .max_by_key(|sp| (rank(sp), sp.get("id").and_then(Value::as_i64)))?;
    Some((best.get("id")?.as_i64()?, s(best, "name")?))
}

/// One issue; `None` when it lacks the fields a task cannot do without.
pub fn parse_issue(v: &Value, sprint_field: Option<&str>) -> Option<ParsedIssue> {
    let id = s(v, "id")?;
    let key = s(v, "key")?;
    let f = v.get("fields")?;
    let status = f.get("status");
    let category = status
        .and_then(|st| st.get("statusCategory"))
        .and_then(|c| c.get("key"))
        .and_then(Value::as_str)
        .unwrap_or("new");
    let state_type = state_type(category);
    let assignee = f.get("assignee").filter(|a| a.is_object());
    let priority = f.get("priority").filter(|p| p.is_object());
    let project = f.get("project").filter(|p| p.is_object());

    let links = f
        .get("issuelinks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|l| {
            let (other, outward) = match (l.get("outwardIssue"), l.get("inwardIssue")) {
                (Some(o), _) => (o, true),
                (None, Some(i)) => (i, false),
                _ => return None,
            };
            let r = issue_ref(other)?;
            Some(ParsedLink {
                r#type: relation_type(l.get("type").unwrap_or(&Value::Null), outward),
                related_id: r.id,
                related_key: Some(r.key),
                related_title: Some(r.title),
                related_state_name: r.state_name,
                related_state_type: r.state_type,
            })
        })
        .collect();

    Some(ParsedIssue {
        id: prefixed(&id),
        key,
        title: s(f, "summary").unwrap_or_default(),
        state_id: status.and_then(|st| s(st, "id")).map(|i| prefixed(&i)),
        state_name: status.and_then(|st| s(st, "name")),
        state_type,
        assignee_id: assignee
            .and_then(|a| s(a, "accountId"))
            .map(|i| prefixed(&i)),
        assignee_name: assignee.and_then(|a| s(a, "displayName")),
        assignee_avatar: assignee.and_then(avatar_url),
        reporter_name: f
            .get("reporter")
            .filter(|r| r.is_object())
            .and_then(|r| s(r, "displayName")),
        priority: priority_scale(
            priority.and_then(|p| p.get("name")).and_then(Value::as_str),
            priority.and_then(|p| p.get("id")).and_then(Value::as_str),
        ),
        labels: f
            .get("labels")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|l| l.as_str().map(str::to_owned))
            .collect(),
        due_date: s(f, "duedate"),
        created_at: s(f, "created").and_then(|t| normalize_ts(&t))?,
        updated_at: s(f, "updated").and_then(|t| normalize_ts(&t))?,
        completed_at: s(f, "resolutiondate").and_then(|t| normalize_ts(&t)),
        parent: f
            .get("parent")
            .filter(|p| p.is_object())
            .and_then(issue_ref),
        issue_type: f
            .get("issuetype")
            .filter(|t| t.is_object())
            .and_then(|t| s(t, "name")),
        team_id: project.and_then(|p| s(p, "id")).map(|i| prefixed(&i)),
        team_key: project.and_then(|p| s(p, "key")),
        team_name: project.and_then(|p| s(p, "name")),
        sprint: sprint_field.and_then(|k| pick_sprint(f.get(k))),
        links,
        subtasks: f
            .get("subtasks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(issue_ref)
            .collect(),
        description: f
            .get("description")
            .filter(|d| !d.is_null())
            .map(adf_to_markdown),
    })
}

/// One `search/jql` page: its issues and the token of the next page, if any.
/// A malformed issue fails the page rather than being silently dropped.
pub fn parse_search_page(
    page: &Value,
    sprint_field: Option<&str>,
) -> Result<(Vec<ParsedIssue>, Option<String>), JiraError> {
    let issues = page
        .get("issues")
        .and_then(Value::as_array)
        .ok_or(JiraError::Malformed)?
        .iter()
        .map(|i| parse_issue(i, sprint_field).ok_or(JiraError::Malformed))
        .collect::<Result<Vec<_>, _>>()?;
    let next = match page.get("nextPageToken") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) if !t.is_empty() => Some(t.clone()),
        Some(Value::String(_)) => None,
        Some(_) => return Err(JiraError::Malformed),
    };
    Ok((issues, next))
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraProject {
    pub id: String,
    pub key: String,
    pub name: String,
}

/// One `project/search` page: its projects and whether it was the last.
pub fn parse_project_page(page: &Value) -> Result<(Vec<JiraProject>, bool), JiraError> {
    let values = page
        .get("values")
        .and_then(Value::as_array)
        .ok_or(JiraError::Malformed)?;
    let projects = values
        .iter()
        .map(|p| {
            Some(JiraProject {
                id: s(p, "id")?,
                key: s(p, "key")?,
                name: s(p, "name")?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(JiraError::Malformed)?;
    let last = page.get("isLast").and_then(Value::as_bool).unwrap_or(true);
    Ok((projects, last))
}

// ── Board layout ────────────────────────────────────────────────────────────

/// A status of a project's workflow.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowStatus {
    /// Jira's raw status id.
    pub id: String,
    pub name: String,
    pub state_type: &'static str,
}

/// One board column and the raw status ids it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct BoardColumn {
    pub name: String,
    pub status_ids: Vec<String>,
}

/// A status as stored: where it sits on the board.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusRow {
    /// Neutral (prefixed) status id.
    pub status_id: String,
    pub name: String,
    pub state_type: &'static str,
    pub column_name: String,
    pub column_rank: i64,
}

fn category_rank(state_type: &str) -> u8 {
    match state_type {
        "unstarted" => 0,
        "started" => 1,
        _ => 2,
    }
}

/// `/project/{key}/statuses`: the distinct statuses over all issue types, in
/// Jira's order but grouped To Do, In Progress, Done.
pub fn parse_project_statuses(v: &Value) -> Result<Vec<WorkflowStatus>, JiraError> {
    let mut out: Vec<WorkflowStatus> = Vec::new();
    for issue_type in v.as_array().ok_or(JiraError::Malformed)? {
        for st in issue_type
            .get("statuses")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let (Some(id), Some(name)) = (s(st, "id"), s(st, "name")) else {
                return Err(JiraError::Malformed);
            };
            if out.iter().any(|o| o.id == id) {
                continue;
            }
            let category = st
                .get("statusCategory")
                .and_then(|c| c.get("key"))
                .and_then(Value::as_str)
                .unwrap_or("new");
            out.push(WorkflowStatus {
                id,
                name,
                state_type: state_type(category),
            });
        }
    }
    out.sort_by_key(|st| category_rank(st.state_type));
    Ok(out)
}

/// `/agile/1.0/board?projectKeyOrId=…`: the id of the first board, if any.
pub fn parse_first_board_id(v: &Value) -> Option<i64> {
    v.get("values")?.as_array()?.first()?.get("id")?.as_i64()
}

/// `/agile/1.0/board/{id}/configuration`: the board's columns, in order.
pub fn parse_board_columns(v: &Value) -> Result<Vec<BoardColumn>, JiraError> {
    v.get("columnConfig")
        .and_then(|c| c.get("columns"))
        .and_then(Value::as_array)
        .ok_or(JiraError::Malformed)?
        .iter()
        .map(|c| {
            Some(BoardColumn {
                name: s(c, "name")?,
                status_ids: c
                    .get("statuses")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|st| s(st, "id"))
                    .collect(),
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(JiraError::Malformed)
}

/// Place a project's statuses: into its board's columns when it has a board,
/// then (or without one) each remaining status as a column of its own, after.
pub fn build_status_rows(
    statuses: &[WorkflowStatus],
    columns: Option<&[BoardColumn]>,
) -> Vec<StatusRow> {
    let mut rows: Vec<StatusRow> = Vec::new();
    let mut placed: Vec<&str> = Vec::new();
    let columns = columns.unwrap_or_default();
    for (rank, col) in columns.iter().enumerate() {
        for id in &col.status_ids {
            let Some(st) = statuses.iter().find(|st| st.id == *id) else {
                continue;
            };
            if placed.contains(&st.id.as_str()) {
                continue;
            }
            placed.push(&st.id);
            rows.push(StatusRow {
                status_id: prefixed(&st.id),
                name: st.name.clone(),
                state_type: st.state_type,
                column_name: col.name.clone(),
                column_rank: rank as i64,
            });
        }
    }
    let rest = statuses
        .iter()
        .filter(|st| !placed.contains(&st.id.as_str()));
    for (i, st) in rest.enumerate() {
        rows.push(StatusRow {
            status_id: prefixed(&st.id),
            name: st.name.clone(),
            state_type: st.state_type,
            column_name: st.name.clone(),
            column_rank: (columns.len() + i) as i64,
        });
    }
    rows
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedComment {
    pub id: String,
    pub author: Option<String>,
    pub body: String,
    pub created_at: String,
    pub updated_at: Option<String>,
}

pub fn parse_comments(page: &Value) -> Result<Vec<ParsedComment>, JiraError> {
    page.get("comments")
        .and_then(Value::as_array)
        .ok_or(JiraError::Malformed)?
        .iter()
        .map(|c| {
            Some(ParsedComment {
                id: s(c, "id")?,
                author: c
                    .get("author")
                    .filter(|a| a.is_object())
                    .and_then(|a| s(a, "displayName")),
                body: c.get("body").map(adf_to_markdown).unwrap_or_default(),
                created_at: s(c, "created").and_then(|t| normalize_ts(&t))?,
                updated_at: s(c, "updated").and_then(|t| normalize_ts(&t)),
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(JiraError::Malformed)
}

/// The viewer from `/myself`: (neutral id, display name).
pub fn parse_myself(v: &Value) -> Result<(String, String), JiraError> {
    let id = s(v, "accountId").ok_or(JiraError::Malformed)?;
    let name = s(v, "displayName")
        .or_else(|| s(v, "emailAddress"))
        .unwrap_or_else(|| "Jira user".to_string());
    Ok((prefixed(&id), name))
}

/// The enhanced-search body for one page.
pub fn search_body(jql: &str, fields: &[String], next_page_token: Option<&str>) -> Value {
    let mut body = json!({ "jql": jql, "fields": fields, "maxResults": PAGE_SIZE });
    if let Some(t) = next_page_token {
        body["nextPageToken"] = json!(t);
    }
    body
}

/// A project key as Jira defines it; anything else must never reach a JQL string.
pub fn valid_project_key(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && key.len() <= 10
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A Jira issue key (`PROJ-123`); anything else must never reach a URL path.
pub fn valid_issue_key(key: &str) -> bool {
    let Some((project, num)) = key.split_once('-') else {
        return false;
    };
    let mut chars = project.bytes();
    matches!(chars.next(), Some(b) if b.is_ascii_uppercase())
        && project.len() <= 10
        && chars.all(|b| b.is_ascii_uppercase() || b == b'_' || b.is_ascii_digit())
        && !num.is_empty()
        && num.len() <= 10
        && num.bytes().all(|b| b.is_ascii_digit())
        && !num.starts_with('0')
}

/// A Jira transition id: short ASCII token with no path or control characters.
pub fn valid_transition_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JiraTransition {
    pub id: String,
    pub name: String,
    pub to_status: String,
}

/// Parse `/rest/api/3/issue/{key}/transitions`.
pub fn parse_transitions(v: &Value) -> Result<Vec<JiraTransition>, JiraError> {
    v.get("transitions")
        .and_then(Value::as_array)
        .ok_or(JiraError::Malformed)?
        .iter()
        .map(|t| {
            Some(JiraTransition {
                id: s(t, "id")?,
                name: s(t, "name")?,
                to_status: s(t.get("to")?, "name")?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(JiraError::Malformed)
}

/// `project in ("A","B") [AND updated >= "…"] ORDER BY updated ASC`. Oldest
/// first, so a run cut short by the page cap can resume from the newest row it saw.
pub fn build_jql(project_keys: &[String], since: Option<&str>) -> String {
    let keys = project_keys
        .iter()
        .map(|k| format!("\"{k}\""))
        .collect::<Vec<_>>()
        .join(",");
    match since {
        Some(s) => format!("project in ({keys}) AND updated >= \"{s}\" ORDER BY updated ASC"),
        None => format!("project in ({keys}) ORDER BY updated ASC"),
    }
}

/// The `updated >=` bound for an incremental sync: the stored cursor minus a
/// day. JQL reads the time in the user's profile time zone (unknown to us), so
/// the margin makes the bound conservative; upserts make the overlap harmless.
pub fn since_bound(cursor: &str) -> Option<String> {
    let t = OffsetDateTime::parse(cursor, &Rfc3339).ok()? - time::Duration::days(1);
    let fmt = time::format_description::parse_borrowed::<2>("[year]-[month]-[day] [hour]:[minute]")
        .ok()?;
    t.format(&fmt).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue_json() -> Value {
        json!({
            "id": "10001", "key": "PROJ-12",
            "fields": {
                "summary": "Fix login",
                "status": {"id": "3", "name": "In Progress", "statusCategory": {"key": "indeterminate"}},
                "assignee": {"accountId": "abc", "displayName": "Ada"},
                "reporter": {"displayName": "Bob"},
                "priority": {"id": "2", "name": "High"},
                "labels": ["backend", "urgent"],
                "duedate": "2026-12-24",
                "created": "2026-11-01T09:00:00.000+0200",
                "updated": "2026-12-05T10:20:30.456+0000",
                "resolutiondate": null,
                "parent": {"id": "10000", "key": "PROJ-1", "fields": {"summary": "Epic", "status": {"name": "To Do", "statusCategory": {"key": "new"}}}},
                "issuetype": {"name": "Story"},
                "project": {"id": "10", "key": "PROJ", "name": "Project"},
                "customfield_10020": [
                    {"id": 5, "name": "Sprint 5", "state": "closed"},
                    {"id": 6, "name": "Sprint 6", "state": "active"}
                ],
                "issuelinks": [
                    {"type": {"name": "Blocks", "inward": "is blocked by", "outward": "blocks"},
                     "outwardIssue": {"id": "10002", "key": "PROJ-13", "fields": {"summary": "Deploy", "status": {"name": "Done", "statusCategory": {"key": "done"}}}}},
                    {"type": {"name": "Blocks", "inward": "is blocked by", "outward": "blocks"},
                     "inwardIssue": {"id": "10003", "key": "PROJ-14", "fields": {"summary": "Infra"}}},
                    {"type": {"name": "Relates", "inward": "relates to", "outward": "relates to"},
                     "outwardIssue": {"id": "10004", "key": "OTHER-1", "fields": {"summary": "Related"}}},
                    {"type": {"name": "Duplicate", "inward": "is duplicated by", "outward": "duplicates"},
                     "inwardIssue": {"id": "10005", "key": "PROJ-15", "fields": {"summary": "Dup"}}}
                ],
                "subtasks": [{"id": "10006", "key": "PROJ-16", "fields": {"summary": "Sub", "status": {"name": "To Do", "statusCategory": {"key": "new"}}}}]
            }
        })
    }

    #[test]
    fn parses_a_search_page_into_the_neutral_shape() {
        let page = json!({"issues": [issue_json()], "nextPageToken": "tok2"});
        let (issues, next) = parse_search_page(&page, Some("customfield_10020")).unwrap();
        assert_eq!(next.as_deref(), Some("tok2"));
        let i = &issues[0];
        assert_eq!((i.id.as_str(), i.key.as_str()), ("jr_10001", "PROJ-12"));
        assert_eq!(i.title, "Fix login");
        assert_eq!(i.state_type, "started");
        assert_eq!(i.state_id.as_deref(), Some("jr_3"));
        assert_eq!(i.assignee_id.as_deref(), Some("jr_abc"));
        assert_eq!(i.reporter_name.as_deref(), Some("Bob"));
        assert_eq!(i.priority, 2);
        assert_eq!(i.labels, vec!["backend", "urgent"]);
        assert_eq!(i.due_date.as_deref(), Some("2026-12-24"));
        assert_eq!(i.created_at, "2026-11-01T07:00:00.000Z");
        assert_eq!(i.updated_at, "2026-12-05T10:20:30.456Z");
        assert_eq!(i.team_id.as_deref(), Some("jr_10"));
        assert_eq!(i.team_key.as_deref(), Some("PROJ"));
        assert_eq!(i.parent.as_ref().unwrap().id, "jr_10000");
        assert_eq!(i.sprint, Some((6, "Sprint 6".to_string())));
        assert_eq!(i.subtasks[0].key, "PROJ-16");
        assert_eq!(i.description, None);
        let links: Vec<_> = i
            .links
            .iter()
            .map(|l| (l.r#type, l.related_id.as_str()))
            .collect();
        assert_eq!(
            links,
            vec![
                ("blocks", "jr_10002"),
                ("blocked_by", "jr_10003"),
                ("related", "jr_10004"),
                ("duplicate", "jr_10005"),
            ]
        );
        assert_eq!(i.links[0].related_state_type.as_deref(), Some("completed"));
    }

    #[test]
    fn assignee_avatar_prefers_a_48px_https_url() {
        let mut v = issue_json();
        v["fields"]["assignee"]["avatarUrls"] =
            json!({"24x24": "https://a/24.png", "48x48": "https://a/48.png"});
        assert_eq!(
            parse_issue(&v, None).unwrap().assignee_avatar.as_deref(),
            Some("https://a/48.png")
        );
        v["fields"]["assignee"]["avatarUrls"] = json!({"48x48": "http://a/48.png"});
        assert_eq!(parse_issue(&v, None).unwrap().assignee_avatar, None);
        assert_eq!(
            parse_issue(&issue_json(), None).unwrap().assignee_avatar,
            None
        );
    }

    fn workflow() -> Vec<WorkflowStatus> {
        parse_project_statuses(&json!([
            {"id": "1", "statuses": [
                {"id": "10", "name": "Done", "statusCategory": {"key": "done"}},
                {"id": "11", "name": "To Do", "statusCategory": {"key": "new"}},
                {"id": "12", "name": "Review", "statusCategory": {"key": "indeterminate"}}]},
            {"id": "2", "statuses": [
                {"id": "11", "name": "To Do", "statusCategory": {"key": "new"}},
                {"id": "13", "name": "Doing", "statusCategory": {"key": "indeterminate"}}]}
        ]))
        .unwrap()
    }

    #[test]
    fn without_a_board_every_status_is_a_column_ordered_by_category() {
        let names: Vec<_> = workflow().iter().map(|s| s.name.clone()).collect();
        assert_eq!(names, ["To Do", "Review", "Doing", "Done"]);
        let rows = build_status_rows(&workflow(), None);
        let cols: Vec<_> = rows
            .iter()
            .map(|r| (r.column_name.as_str(), r.column_rank))
            .collect();
        assert_eq!(
            cols,
            [("To Do", 0), ("Review", 1), ("Doing", 2), ("Done", 3)]
        );
        assert_eq!(rows[0].status_id, "jr_11");
    }

    #[test]
    fn board_columns_group_statuses_and_unmapped_ones_follow() {
        let config = json!({"columnConfig": {"columns": [
            {"name": "Backlog", "statuses": [{"id": "11"}]},
            {"name": "In flight", "statuses": [{"id": "13"}, {"id": "12"}]},
            {"name": "Shipped", "statuses": [{"id": "10"}, {"id": "99"}]}
        ]}});
        let cols = parse_board_columns(&config).unwrap();
        let rows = build_status_rows(&workflow(), Some(&cols));
        let got: Vec<_> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.column_name.as_str(), r.column_rank))
            .collect();
        assert_eq!(
            got,
            [
                ("To Do", "Backlog", 0),
                ("Doing", "In flight", 1),
                ("Review", "In flight", 1),
                ("Done", "Shipped", 2)
            ]
        );
        // A board with leftover statuses appends each as its own column.
        let partial = parse_board_columns(&json!({"columnConfig": {"columns": [
            {"name": "Todo", "statuses": [{"id": "11"}]}]}}))
        .unwrap();
        let rows = build_status_rows(&workflow(), Some(&partial));
        assert_eq!(
            rows.iter()
                .map(|r| (r.column_name.as_str(), r.column_rank))
                .collect::<Vec<_>>(),
            [("Todo", 0), ("Review", 1), ("Doing", 2), ("Done", 3)]
        );
        assert_eq!(parse_board_columns(&json!({})), Err(JiraError::Malformed));
        assert_eq!(
            parse_first_board_id(&json!({"values": [{"id": 7}, {"id": 8}]})),
            Some(7)
        );
        assert_eq!(parse_first_board_id(&json!({"values": []})), None);
    }

    #[test]
    fn last_page_has_no_token_and_bad_pages_fail() {
        let page = json!({"issues": []});
        assert_eq!(parse_search_page(&page, None).unwrap(), (vec![], None));
        assert_eq!(
            parse_search_page(&json!({"nope": 1}), None),
            Err(JiraError::Malformed)
        );
        // An issue without an id fails the page instead of vanishing.
        let bad = json!({"issues": [{"key": "A-1", "fields": {}}]});
        assert_eq!(parse_search_page(&bad, None), Err(JiraError::Malformed));
    }

    #[test]
    fn status_categories_map_to_neutral_types() {
        assert_eq!(state_type("new"), "unstarted");
        assert_eq!(state_type("indeterminate"), "started");
        assert_eq!(state_type("done"), "completed");
        assert_eq!(state_type("whatever"), "unstarted");
    }

    #[test]
    fn priorities_map_to_the_neutral_scale() {
        for (name, want) in [
            ("Highest", 1),
            ("High", 2),
            ("Medium", 3),
            ("Low", 4),
            ("Lowest", 4),
            ("Weird", 0),
        ] {
            assert_eq!(priority_scale(Some(name), None), want, "{name}");
        }
        assert_eq!(priority_scale(None, Some("1")), 1);
        assert_eq!(priority_scale(None, Some("5")), 4);
        assert_eq!(priority_scale(None, None), 0);
    }

    #[test]
    fn sprint_field_is_discovered_from_the_field_list() {
        let fields = json!([
            {"id": "summary", "schema": {"type": "string"}},
            {"id": "customfield_10020", "schema": {"custom": "com.pyxis.greenhopper.jira:gh-sprint"}}
        ]);
        assert_eq!(
            find_sprint_field(&fields).as_deref(),
            Some("customfield_10020")
        );
        assert_eq!(find_sprint_field(&json!([])), None);
    }

    #[test]
    fn timestamps_normalize_to_fixed_width_utc() {
        assert_eq!(
            normalize_ts("2026-12-05T10:20:30.456+0000").as_deref(),
            Some("2026-12-05T10:20:30.456Z")
        );
        assert_eq!(
            normalize_ts("2026-12-05T01:00:00.000-0530").as_deref(),
            Some("2026-12-05T06:30:00.000Z")
        );
        assert_eq!(normalize_ts("garbage"), None);
    }

    #[test]
    fn jql_is_bounded_and_the_cursor_gets_a_margin() {
        let keys = vec!["A".to_string(), "B_2".to_string()];
        assert_eq!(
            build_jql(&keys, None),
            "project in (\"A\",\"B_2\") ORDER BY updated ASC"
        );
        let since = since_bound("2026-12-05T00:30:00.000Z").unwrap();
        assert_eq!(since, "2026-12-04 00:30");
        assert!(build_jql(&keys, Some(&since)).contains("updated >= \"2026-12-04 00:30\""));
        assert!(valid_project_key("PROJ_1"));
        assert!(!valid_project_key("1PROJ"));
        assert!(!valid_project_key("A\") OR (1=1"));
    }

    #[test]
    fn comments_convert_adf_bodies() {
        let page = json!({"comments": [{
            "id": "9", "author": {"displayName": "Ada"},
            "body": {"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Looks good"}]}]},
            "created": "2026-12-05T10:00:00.000+0000"
        }]});
        let c = parse_comments(&page).unwrap();
        assert_eq!(c[0].body, "Looks good");
        assert_eq!(c[0].author.as_deref(), Some("Ada"));
    }

    #[test]
    fn validates_issue_keys_transition_ids_and_parses_transitions() {
        assert!(valid_issue_key("PROJ-1"));
        assert!(valid_issue_key("MY_P2-12345"));
        for bad in [
            "",
            "proj-1",
            "PROJ",
            "PROJ-",
            "PROJ-0",
            "PROJ-01",
            "1PROJ-1",
            "PROJ-1-2",
            "PROJ-1/../x",
            "PROJ-1?a=b",
            "ABCDEFGHIJK-1",
            "PROJ-12345678901",
        ] {
            assert!(!valid_issue_key(bad), "expected invalid key: {bad:?}");
        }

        assert!(valid_transition_id("21"));
        assert!(valid_transition_id("to_done-2"));
        assert!(!valid_transition_id(""));
        assert!(!valid_transition_id("21/extra"));
        assert!(!valid_transition_id("21 22"));

        let parsed = parse_transitions(&json!({
            "transitions": [
                { "id": "21", "name": "Start work", "to": { "name": "In Progress" } },
                { "id": "31", "name": "Finish", "to": { "name": "Done" } }
            ]
        }))
        .unwrap();
        assert_eq!(
            parsed,
            vec![
                JiraTransition {
                    id: "21".into(),
                    name: "Start work".into(),
                    to_status: "In Progress".into(),
                },
                JiraTransition {
                    id: "31".into(),
                    name: "Finish".into(),
                    to_status: "Done".into(),
                },
            ]
        );
        assert_eq!(
            parse_transitions(&json!({ "transitions": [{ "id": "1", "name": "X" }] })),
            Err(JiraError::Malformed)
        );
    }
}
