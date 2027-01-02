//! Read and write helpers for Linear issues, Google Tasks, reminders, and docs
//! sync exposed to the local assistant. Write actions validate against cached
//! rows and live team options, build plain-text approval summaries, and reuse
//! the existing command logic on approval.

use std::collections::HashSet;
use std::fmt::Write;
use std::future::Future;

use serde_json::{json, Map, Value};
use sqlx::SqlitePool;
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, OffsetDateTime};

use super::approvals::{self, MODULE_OFF_MSG, TASK_NOT_FOUND_MSG};
use super::store::{self, ReminderRow};
use super::tools::{INVALID_ARGS, UNKNOWN_TOOL};
use crate::commands::docs::{list_docs_sources_logic, ActiveProviders};
use crate::commands::{self, AppState, CmdError, IssueDetailResult};
use crate::db::docs::DocsSource;
use crate::db::gmail::escape_like;
use crate::db::{google_tasks as gdb, issues as idb};
use crate::doc_search::index::IndexStats;
use crate::google::tasks as gtasks;
use crate::linear::issues::{
    CreateIssueInput, ParsedCycle, TeamOptionLabel, TeamOptionUser, UpdateIssuePatch, WorkflowState,
};
use crate::modules::ModuleId;

pub(crate) const MAX_TASK_TITLE_CHARS: usize = 300;
pub(crate) const MAX_TASK_DESC_CHARS: usize = 10_000;
pub(crate) const MAX_GOOGLE_NOTES_CHARS: usize = 8_192;
pub(crate) const MAX_TASK_LABELS: usize = 20;
pub(crate) const MAX_TASK_ID_CHARS: usize = 200;
pub(crate) const MAX_COMMENT_CHARS: usize = 5_000;
pub(crate) const MAX_QUERY_CHARS: usize = 300;
pub(crate) const MAX_FIND_LIMIT: i64 = 50;
pub(crate) const DEFAULT_FIND_LIMIT: i64 = 20;
const MAX_FIND_WORDS: usize = 12;
const MAX_OPTIONS_PER_GROUP: usize = 100;
const MAX_DESC_RESULT_CHARS: usize = 4_000;
const MAX_COMMENTS_SHOWN: usize = 20;
const MAX_COMMENT_RESULT_CHARS: usize = 1_000;
const MAX_PREVIEW_CHARS: usize = 80;
const MAX_SOURCE_ID_CHARS: usize = 300;

pub(crate) const REMINDER_NOT_FOUND_MSG: &str = "Reminder not found.";
pub(crate) const REMINDER_NOT_DONE_MSG: &str = "That reminder is not marked done.";
pub(crate) const DOCS_ALREADY_SYNCING_MSG: &str = "Documents are already syncing.";
pub(crate) const NO_GOOGLE_LIST_MSG: &str = "No Google Tasks list found in Astryn's cache.";
pub(crate) const UNKNOWN_DOC_SOURCE_MSG: &str = "Unknown document source.";
pub(crate) const REPLY_NOT_FOUND_MSG: &str = "That comment was not found on this issue.";
pub(crate) const REPLY_CHECK_FAILED_MSG: &str =
    "Could not check the comment to reply to right now.";

/// Serializes assistant-triggered docs syncs so only one runs at a time.
pub static DOCS_SYNC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) fn task_source_module(source: &str) -> Option<ModuleId> {
    match source {
        "linear" => Some(ModuleId::Linear),
        "google-tasks" => Some(ModuleId::GoogleTasks),
        _ => None,
    }
}

pub(crate) fn source_display_name(source: &str) -> &'static str {
    match source {
        "linear" => "Linear",
        "google-tasks" => "Google Tasks",
        _ => "task",
    }
}

pub(crate) fn priority_label(p: i64) -> &'static str {
    match p {
        1 => "Urgent",
        2 => "High",
        3 => "Medium",
        4 => "Low",
        _ => "None",
    }
}

fn check_allowed_keys(obj: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }
    Ok(())
}

fn parse_source(obj: &Map<String, Value>) -> Result<String, String> {
    let source = obj
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    if task_source_module(source).is_none() {
        return Err("source must be \"linear\" or \"google-tasks\".".to_string());
    }
    Ok(source.to_string())
}

fn parse_non_empty_id(obj: &Map<String, Value>, key: &str) -> Result<String, String> {
    let raw = obj
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| format!("Missing field \"{key}\"."))?;
    let len = raw.chars().count();
    if len == 0 || len > MAX_TASK_ID_CHARS {
        return Err(format!("Invalid \"{key}\"."));
    }
    Ok(raw.to_string())
}

fn parse_title(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > MAX_TASK_TITLE_CHARS {
        return Err("Title must be 1 to 300 characters.".to_string());
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err("Title must be on one line without control characters.".to_string());
    }
    Ok(trimmed.to_string())
}

fn parse_description(raw: &str, source: &str) -> Result<String, String> {
    let max = if source == "google-tasks" {
        MAX_GOOGLE_NOTES_CHARS
    } else {
        MAX_TASK_DESC_CHARS
    };
    if raw.chars().count() > max {
        return Err(if source == "google-tasks" {
            "Description must be at most 8,192 characters for Google Tasks.".to_string()
        } else {
            "Description must be at most 10,000 characters.".to_string()
        });
    }
    Ok(raw.to_string())
}

fn parse_day_str(raw: &str) -> Result<String, String> {
    if !gtasks::valid_day(raw) {
        return Err("dueDate must be a YYYY-MM-DD date.".to_string());
    }
    Ok(raw.to_string())
}

fn parse_priority(v: &Value) -> Result<i64, String> {
    let n = v
        .as_i64()
        .ok_or_else(|| "priority must be an integer from 0 to 4.".to_string())?;
    if !(0..=4).contains(&n) {
        return Err("priority must be an integer from 0 to 4.".to_string());
    }
    Ok(n)
}

fn parse_label_ids(v: &Value) -> Result<Vec<String>, String> {
    let arr = v
        .as_array()
        .ok_or_else(|| "labelIds must be an array of strings.".to_string())?;
    if arr.len() > MAX_TASK_LABELS {
        return Err("At most 20 labels are allowed.".to_string());
    }
    let mut out = Vec::with_capacity(arr.len());
    let mut seen = HashSet::new();
    for item in arr {
        let id = item
            .as_str()
            .map(str::trim)
            .ok_or_else(|| "Each labelId must be a non-empty string.".to_string())?;
        let len = id.chars().count();
        if len == 0 || len > MAX_TASK_ID_CHARS {
            return Err("Each labelId must be a non-empty string.".to_string());
        }
        if seen.insert(id.to_string()) {
            out.push(id.to_string());
        }
    }
    Ok(out)
}

fn cut_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].to_string(),
        None => s.to_string(),
    }
}

pub(crate) fn text_preview(raw: &str) -> String {
    let count = raw.chars().count();
    let start = approvals::clean_text_max(raw, MAX_PREVIEW_CHARS);
    format!("\"{start}\" ({count} chars)")
}

fn format_short_day(raw: &str) -> String {
    Date::parse(raw, &Iso8601::DATE)
        .ok()
        .filter(|_| raw.len() == 10)
        .map(approvals::format_short_date)
        .unwrap_or_else(|| approvals::clean_text(raw))
}

fn format_reminder_when(due_at: &str) -> String {
    OffsetDateTime::parse(due_at, &Rfc3339)
        .ok()
        .map(|dt| {
            let local = dt.to_offset(approvals::dhaka_offset());
            format!(
                "{}, {:04}-{:02}-{:02} {:02}:{:02} (Dhaka time)",
                local.weekday(),
                local.year(),
                u8::from(local.month()),
                local.day(),
                local.hour(),
                local.minute(),
            )
        })
        .unwrap_or_else(|| approvals::clean_text(due_at))
}

// ── Validated argument structs ──────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedFindTasks {
    pub source: String,
    pub words: Vec<String>,
    pub include_done: bool,
    pub limit: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedGetTask {
    pub source: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedCreateTask {
    pub source: String,
    pub title: String,
    pub description: Option<String>,
    pub due_date: Option<String>,
    pub team_id: Option<String>,
    pub list_id: Option<String>,
    pub state_id: Option<String>,
    pub priority: Option<i64>,
    pub assignee_id: Option<String>,
    pub label_ids: Option<Vec<String>>,
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedEditTask {
    pub source: String,
    pub id: String,
    pub title: Option<String>,
    pub description: Option<Option<String>>,
    pub due_date: Option<Option<String>>,
    pub state_id: Option<String>,
    pub done: Option<bool>,
    pub priority: Option<i64>,
    pub assignee_id: Option<Option<String>>,
    pub label_ids: Option<Vec<String>>,
    pub project_id: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedDeleteTask {
    pub source: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedComment {
    pub id: String,
    pub body: String,
    pub reply_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedSyncDocs {
    pub source_id: Option<String>,
}

// ── Argument validators ─────────────────────────────────────────────────────

pub(crate) fn validate_find_tasks(args: &Value) -> Result<ValidatedFindTasks, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    check_allowed_keys(obj, &["source", "query", "includeDone", "limit"])?;
    let source = parse_source(obj)?;
    let words = match obj.get("query") {
        None => Vec::new(),
        Some(v) => {
            let raw = v
                .as_str()
                .ok_or_else(|| "query must be a string.".to_string())?;
            if raw.chars().count() > MAX_QUERY_CHARS {
                return Err("query must be at most 300 characters.".to_string());
            }
            raw.split_whitespace()
                .take(MAX_FIND_WORDS)
                .map(str::to_string)
                .collect()
        }
    };
    let include_done = match obj.get("includeDone") {
        None => false,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| "includeDone must be a boolean.".to_string())?,
    };
    let limit = match obj.get("limit") {
        None => DEFAULT_FIND_LIMIT,
        Some(v) => {
            let n = v
                .as_i64()
                .ok_or_else(|| "limit must be an integer from 1 to 50.".to_string())?;
            if !(1..=MAX_FIND_LIMIT).contains(&n) {
                return Err("limit must be an integer from 1 to 50.".to_string());
            }
            n
        }
    };
    Ok(ValidatedFindTasks {
        source,
        words,
        include_done,
        limit,
    })
}

pub(crate) fn validate_get_task(args: &Value) -> Result<ValidatedGetTask, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    check_allowed_keys(obj, &["source", "id"])?;
    Ok(ValidatedGetTask {
        source: parse_source(obj)?,
        id: parse_non_empty_id(obj, "id")?,
    })
}

pub(crate) fn validate_task_options(args: &Value) -> Result<String, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    check_allowed_keys(obj, &["source"])?;
    parse_source(obj)
}

const LINEAR_ONLY_CREATE_FIELDS: &[&str] = &[
    "teamId",
    "stateId",
    "priority",
    "assigneeId",
    "labelIds",
    "projectId",
];

const LINEAR_ONLY_EDIT_FIELDS: &[&str] =
    &["stateId", "priority", "assigneeId", "labelIds", "projectId"];

pub(crate) fn validate_create_task(args: &Value) -> Result<ValidatedCreateTask, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    check_allowed_keys(
        obj,
        &[
            "source",
            "title",
            "description",
            "dueDate",
            "teamId",
            "listId",
            "stateId",
            "priority",
            "assigneeId",
            "labelIds",
            "projectId",
        ],
    )?;
    let source = parse_source(obj)?;
    if source == "google-tasks" {
        for key in LINEAR_ONLY_CREATE_FIELDS {
            if obj.contains_key(*key) {
                return Err(format!("\"{key}\" is only supported for Linear tasks."));
            }
        }
    } else if obj.contains_key("listId") {
        return Err("\"listId\" is only supported for Google Tasks.".to_string());
    }

    let raw_title = obj
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing field \"title\".".to_string())?;
    let title = parse_title(raw_title)?;

    let description = match obj.get("description") {
        None => None,
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| "description must be a string.".to_string())?;
            Some(parse_description(s, &source)?)
        }
    };
    let due_date = match obj.get("dueDate") {
        None => None,
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| "dueDate must be a YYYY-MM-DD string.".to_string())?;
            Some(parse_day_str(s)?)
        }
    };

    let team_id = if source == "linear" {
        Some(parse_non_empty_id(obj, "teamId")?)
    } else {
        None
    };
    let list_id = if source == "google-tasks" && obj.contains_key("listId") {
        Some(parse_non_empty_id(obj, "listId")?)
    } else {
        None
    };
    let state_id = if obj.contains_key("stateId") {
        Some(parse_non_empty_id(obj, "stateId")?)
    } else {
        None
    };
    let priority = match obj.get("priority") {
        None => None,
        Some(v) => Some(parse_priority(v)?),
    };
    let assignee_id = if obj.contains_key("assigneeId") {
        Some(parse_non_empty_id(obj, "assigneeId")?)
    } else {
        None
    };
    let label_ids = match obj.get("labelIds") {
        None => None,
        Some(v) => Some(parse_label_ids(v)?),
    };
    let project_id = if obj.contains_key("projectId") {
        Some(parse_non_empty_id(obj, "projectId")?)
    } else {
        None
    };

    Ok(ValidatedCreateTask {
        source,
        title,
        description,
        due_date,
        team_id,
        list_id,
        state_id,
        priority,
        assignee_id,
        label_ids,
        project_id,
    })
}

pub(crate) fn validate_edit_task(args: &Value) -> Result<ValidatedEditTask, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    check_allowed_keys(
        obj,
        &[
            "source",
            "id",
            "title",
            "description",
            "dueDate",
            "stateId",
            "done",
            "priority",
            "assigneeId",
            "labelIds",
            "projectId",
        ],
    )?;
    let source = parse_source(obj)?;
    let id = parse_non_empty_id(obj, "id")?;

    if source == "google-tasks" {
        for key in LINEAR_ONLY_EDIT_FIELDS {
            if obj.contains_key(*key) {
                return Err(format!("\"{key}\" is only supported for Linear tasks."));
            }
        }
    }

    let title = match obj.get("title") {
        None => None,
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| "title must be a string.".to_string())?;
            Some(parse_title(s)?)
        }
    };
    let description = match obj.get("description") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| "description must be a string or null.".to_string())?;
            Some(Some(parse_description(s, &source)?))
        }
    };
    let due_date = match obj.get("dueDate") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| "dueDate must be a YYYY-MM-DD string or null.".to_string())?;
            Some(Some(parse_day_str(s)?))
        }
    };
    let state_id = if obj.contains_key("stateId") {
        Some(parse_non_empty_id(obj, "stateId")?)
    } else {
        None
    };
    let done = match obj.get("done") {
        None => None,
        Some(v) => Some(
            v.as_bool()
                .ok_or_else(|| "done must be a boolean.".to_string())?,
        ),
    };
    if state_id.is_some() && done.is_some() {
        return Err("Specify either stateId or done, not both.".to_string());
    }
    let priority = match obj.get("priority") {
        None => None,
        Some(v) => Some(parse_priority(v)?),
    };
    let assignee_id = match obj.get("assigneeId") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => Some(Some(parse_non_empty_id(obj, "assigneeId")?)),
    };
    let label_ids = match obj.get("labelIds") {
        None => None,
        Some(v) => Some(parse_label_ids(v)?),
    };
    let project_id = match obj.get("projectId") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => Some(Some(parse_non_empty_id(obj, "projectId")?)),
    };

    let has_change = title.is_some()
        || description.is_some()
        || due_date.is_some()
        || state_id.is_some()
        || done.is_some()
        || priority.is_some()
        || assignee_id.is_some()
        || label_ids.is_some()
        || project_id.is_some();
    if !has_change {
        return Err("Provide at least one change.".to_string());
    }

    Ok(ValidatedEditTask {
        source,
        id,
        title,
        description,
        due_date,
        state_id,
        done,
        priority,
        assignee_id,
        label_ids,
        project_id,
    })
}

pub(crate) fn validate_delete_task(args: &Value) -> Result<ValidatedDeleteTask, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    check_allowed_keys(obj, &["source", "id"])?;
    Ok(ValidatedDeleteTask {
        source: parse_source(obj)?,
        id: parse_non_empty_id(obj, "id")?,
    })
}

pub(crate) fn validate_comment(args: &Value) -> Result<ValidatedComment, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    check_allowed_keys(obj, &["id", "body", "replyTo"])?;
    let id = parse_non_empty_id(obj, "id")?;
    let raw_body = obj
        .get("body")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| "Missing field \"body\".".to_string())?;
    let len = raw_body.chars().count();
    if len == 0 || len > MAX_COMMENT_CHARS {
        return Err("Comment body must be 1 to 5,000 characters.".to_string());
    }
    let reply_to = if obj.contains_key("replyTo") {
        Some(parse_non_empty_id(obj, "replyTo")?)
    } else {
        None
    };
    Ok(ValidatedComment {
        id,
        body: raw_body.to_string(),
        reply_to,
    })
}

pub(crate) fn validate_reminder_id(args: &Value) -> Result<i64, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    // A stored approval also carries the reminder it was made for.
    check_allowed_keys(obj, &["id", "text", "dueAt"])?;
    let id = obj
        .get("id")
        .and_then(Value::as_i64)
        .ok_or_else(|| "Missing or invalid field \"id\".".to_string())?;
    if id < 1 {
        return Err("Invalid reminder id.".to_string());
    }
    Ok(id)
}

pub(crate) fn validate_empty_args(args: &Value) -> Result<(), String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    if !obj.is_empty() {
        return Err(INVALID_ARGS.to_string());
    }
    Ok(())
}

pub(crate) fn validate_sync_docs(args: &Value) -> Result<ValidatedSyncDocs, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    check_allowed_keys(obj, &["sourceId"])?;
    let source_id = match obj.get("sourceId") {
        None => None,
        Some(v) => {
            let s = v
                .as_str()
                .map(str::trim)
                .ok_or_else(|| "sourceId must be a string.".to_string())?;
            let len = s.chars().count();
            if len == 0 || len > MAX_SOURCE_ID_CHARS {
                return Err("Invalid sourceId.".to_string());
            }
            Some(s.to_string())
        }
    };
    Ok(ValidatedSyncDocs { source_id })
}

// ── Cache lookups ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CachedTask {
    pub source: String,
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub description: Option<String>,
    pub due_date: Option<String>,
    pub priority: i64,
    pub state_id: Option<String>,
    pub state_name: Option<String>,
    pub state_type: String,
    pub assignee_id: Option<String>,
    pub assignee_name: Option<String>,
    pub team_id: Option<String>,
    pub team_key: Option<String>,
    pub list_name: Option<String>,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub labels: Vec<(String, String)>,
    pub url: String,
}

#[derive(sqlx::FromRow)]
struct LinearLookupRow {
    id: String,
    identifier: String,
    title: String,
    description: Option<String>,
    due_date: Option<String>,
    priority: i64,
    state_id: Option<String>,
    state_name: Option<String>,
    state_type: String,
    assignee_id: Option<String>,
    assignee_name: Option<String>,
    team_id: Option<String>,
    team_key: Option<String>,
    project_id: Option<String>,
    project_name: Option<String>,
    url: String,
}

pub(crate) async fn lookup_task(
    pool: &SqlitePool,
    source: &str,
    id_or_identifier: &str,
) -> Result<Option<CachedTask>, sqlx::Error> {
    match source {
        "linear" => {
            let row: Option<LinearLookupRow> = sqlx::query_as(
                "SELECT id, identifier, title, description, due_date, COALESCE(priority, 0) AS priority,
                        state_id, state_name, COALESCE(state_type, '') AS state_type,
                        assignee_id, assignee_name, team_id, team_key, project_id, project_name, url
                 FROM issues
                 WHERE (id = ?1 OR UPPER(identifier) = UPPER(?1)) AND archived_at IS NULL
                 ORDER BY (id = ?1) DESC
                 LIMIT 1",
            )
            .bind(id_or_identifier)
            .fetch_optional(pool)
            .await?;
            let Some(r) = row else {
                return Ok(None);
            };
            let label_rows: Vec<(String, Option<String>)> = sqlx::query_as(
                "SELECT label_id, name FROM labels WHERE issue_id = ?1 ORDER BY name, label_id",
            )
            .bind(&r.id)
            .fetch_all(pool)
            .await?;
            let labels = label_rows
                .into_iter()
                .map(|(lid, name)| (lid.clone(), name.unwrap_or(lid)))
                .collect();
            Ok(Some(CachedTask {
                source: "linear".to_string(),
                id: r.id,
                identifier: r.identifier,
                title: r.title,
                description: r.description,
                due_date: r.due_date,
                priority: r.priority,
                state_id: r.state_id,
                state_name: r.state_name,
                state_type: r.state_type,
                assignee_id: r.assignee_id,
                assignee_name: r.assignee_name,
                team_id: r.team_id,
                team_key: r.team_key,
                list_name: None,
                project_id: r.project_id,
                project_name: r.project_name,
                labels,
                url: r.url,
            }))
        }
        "google-tasks" => {
            let Some(t) = gdb::get_task(pool, id_or_identifier).await? else {
                return Ok(None);
            };
            Ok(Some(CachedTask {
                source: "google-tasks".to_string(),
                id: t.id,
                identifier: t.identifier,
                title: t.title,
                description: t.description,
                due_date: t.due_date,
                priority: 0,
                state_id: t.state_id,
                state_name: t.state_name,
                state_type: t.state_type,
                assignee_id: None,
                assignee_name: None,
                team_id: t.team_id,
                team_key: t.team_key,
                list_name: Some(t.list_name),
                project_id: None,
                project_name: None,
                labels: Vec::new(),
                url: t.url,
            }))
        }
        _ => Ok(None),
    }
}

/// What an approval for a reminder stores. SQLite can give a deleted reminder's
/// id to a new one, so the id alone doesn't say which reminder was approved.
pub(crate) fn reminder_payload(rem: &ReminderRow) -> Value {
    json!({ "id": rem.id, "text": rem.text, "dueAt": rem.due_at })
}

/// The reminder an approval was made for, or "not found" if its id now belongs
/// to another one.
pub(crate) async fn approved_reminder(
    pool: &SqlitePool,
    args: &Value,
    require_open: bool,
) -> Result<ReminderRow, String> {
    let id = validate_reminder_id(args)?;
    let rem = lookup_reminder(pool, id, require_open).await?;
    if reminder_payload(&rem) != *args {
        return Err(REMINDER_NOT_FOUND_MSG.to_string());
    }
    Ok(rem)
}

/// A completed reminder, for reopening it.
pub(crate) async fn lookup_done_reminder(
    pool: &SqlitePool,
    id: i64,
) -> Result<ReminderRow, String> {
    let row = lookup_reminder(pool, id, false).await?;
    if row.done_at.is_none() {
        return Err(REMINDER_NOT_DONE_MSG.to_string());
    }
    Ok(row)
}

pub(crate) async fn lookup_reminder(
    pool: &SqlitePool,
    id: i64,
    require_open: bool,
) -> Result<ReminderRow, String> {
    let row = store::get_reminder(pool, id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| REMINDER_NOT_FOUND_MSG.to_string())?;
    if require_open && row.done_at.is_some() {
        return Err(REMINDER_NOT_FOUND_MSG.to_string());
    }
    Ok(row)
}

// ── Read tools: find_tasks, get_task, task_options ──────────────────────────

#[derive(sqlx::FromRow)]
struct FindLinearRow {
    id: String,
    identifier: String,
    title: String,
    state_name: Option<String>,
    state_type: String,
    due_date: Option<String>,
    assignee_name: Option<String>,
    project_name: Option<String>,
    url: String,
}

#[derive(sqlx::FromRow)]
struct FindGoogleRow {
    id: String,
    identifier: String,
    title: String,
    completed: bool,
    due_date: Option<String>,
    list_name: String,
    url: String,
}

pub(crate) async fn find_tasks_inner(
    pool: &SqlitePool,
    req: &ValidatedFindTasks,
) -> Result<String, String> {
    match req.source.as_str() {
        "linear" => {
            let mut clauses = vec!["archived_at IS NULL".to_string()];
            if !req.include_done {
                clauses
                    .push("COALESCE(state_type, '') NOT IN ('completed', 'canceled')".to_string());
            }
            let mut binds: Vec<String> = Vec::with_capacity(req.words.len());
            for word in &req.words {
                binds.push(format!("%{}%", escape_like(word)));
                let idx = binds.len();
                clauses.push(format!(
                    "(COALESCE(title, '') || ' ' || COALESCE(identifier, '')) LIKE ?{idx} ESCAPE '\\'"
                ));
            }
            let limit_idx = binds.len() + 1;
            let sql = format!(
                "SELECT id, identifier, title, state_name, COALESCE(state_type, '') AS state_type,
                        due_date, assignee_name, project_name, url
                 FROM issues
                 WHERE {}
                 ORDER BY updated_at DESC, identifier ASC
                 LIMIT ?{limit_idx}",
                clauses.join(" AND ")
            );
            let mut q = sqlx::query_as::<_, FindLinearRow>(&sql);
            for b in binds {
                q = q.bind(b);
            }
            let rows = q
                .bind(req.limit)
                .fetch_all(pool)
                .await
                .map_err(|_| "Internal error.".to_string())?;
            let out: Vec<Value> = rows
                .into_iter()
                .map(|r| {
                    let state = r.state_name.unwrap_or(r.state_type);
                    json!({
                        "id": r.id,
                        "identifier": r.identifier,
                        "title": r.title,
                        "state": state,
                        "dueDate": r.due_date,
                        "assignee": r.assignee_name,
                        "project": r.project_name,
                        "url": r.url,
                    })
                })
                .collect();
            serde_json::to_string(&out).map_err(|_| "Internal error.".to_string())
        }
        "google-tasks" => {
            let mut clauses: Vec<String> = Vec::new();
            if !req.include_done {
                clauses.push("t.completed = 0".to_string());
            }
            let mut binds: Vec<String> = Vec::with_capacity(req.words.len());
            for word in &req.words {
                binds.push(format!("%{}%", escape_like(word)));
                let idx = binds.len();
                clauses.push(format!(
                    "(COALESCE(t.title, '') || ' ' || ('GT-' || t.number)) LIKE ?{idx} ESCAPE '\\'"
                ));
            }
            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", clauses.join(" AND "))
            };
            let limit_idx = binds.len() + 1;
            let sql = format!(
                "SELECT t.id, 'GT-' || t.number AS identifier, t.title, t.completed,
                        t.due_date, l.title AS list_name, COALESCE(t.web_link, '') AS url
                 FROM google_tasks t
                 JOIN google_task_lists l ON l.id = t.list_id
                 {where_sql}
                 ORDER BY t.updated_at DESC, t.number ASC
                 LIMIT ?{limit_idx}"
            );
            let mut q = sqlx::query_as::<_, FindGoogleRow>(&sql);
            for b in binds {
                q = q.bind(b);
            }
            let rows = q
                .bind(req.limit)
                .fetch_all(pool)
                .await
                .map_err(|_| "Internal error.".to_string())?;
            let out: Vec<Value> = rows
                .into_iter()
                .map(|r| {
                    let state = if r.completed { "Done" } else { "To do" };
                    json!({
                        "id": r.id,
                        "identifier": r.identifier,
                        "title": r.title,
                        "state": state,
                        "dueDate": r.due_date,
                        "listName": r.list_name,
                        "project": Value::Null,
                        "url": r.url,
                    })
                })
                .collect();
            serde_json::to_string(&out).map_err(|_| "Internal error.".to_string())
        }
        _ => Err(INVALID_ARGS.to_string()),
    }
}

pub(crate) async fn get_task_json(
    state: &AppState,
    req: &ValidatedGetTask,
) -> Result<String, String> {
    let cached = lookup_task(&state.pool, &req.source, &req.id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| TASK_NOT_FOUND_MSG.to_string())?;

    if req.source == "google-tasks" {
        let out = json!({
            "source": "google-tasks",
            "id": cached.id,
            "identifier": cached.identifier,
            "title": cached.title,
            "description": cached.description.map(|d| cut_chars(&d, MAX_DESC_RESULT_CHARS)),
            "state": cached.state_name.unwrap_or(cached.state_type),
            "dueDate": cached.due_date,
            "labels": Vec::<String>::new(),
            "project": Value::Null,
            "list": cached.list_name,
            "url": cached.url,
        });
        return serde_json::to_string(&out).map_err(|_| "Internal error.".to_string());
    }

    let detail = commands::get_issue_detail_logic(
        state.credentials.clone(),
        state.linear.clone(),
        &state.pool,
        cached.id.clone(),
    )
    .await
    .map_err(|e| e.to_string())?;

    let out = match detail {
        IssueDetailResult::Live { detail } => {
            let mut comments = detail.comments;
            comments.sort_by(|a, b| b.created_at.cmp(&a.created_at));
            let comments_json: Vec<Value> = comments
                .into_iter()
                .take(MAX_COMMENTS_SHOWN)
                .map(|c| {
                    json!({
                        "id": c.id,
                        "author": c.user_name,
                        "time": c.created_at,
                        "text": cut_chars(&c.body, MAX_COMMENT_RESULT_CHARS),
                    })
                })
                .collect();
            let labels: Vec<String> = detail.labels.into_iter().filter_map(|l| l.name).collect();
            let issue = detail.issue;
            json!({
                "source": "linear",
                "id": issue.id,
                "identifier": issue.identifier,
                "title": issue.title,
                "description": issue.description.map(|d| cut_chars(&d, MAX_DESC_RESULT_CHARS)),
                "state": issue.state_name.unwrap_or(issue.state_type),
                "dueDate": issue.due_date,
                "labels": labels,
                "project": issue.project_name,
                "list": Value::Null,
                "assignee": issue.assignee_name,
                "priority": priority_label(issue.priority),
                "url": issue.url,
                "comments": comments_json,
                "commentsFromCache": false,
            })
        }
        IssueDetailResult::Cache { detail } => {
            let labels: Vec<String> = cached.labels.into_iter().map(|(_, name)| name).collect();
            json!({
                "source": "linear",
                "id": detail.id,
                "identifier": detail.identifier,
                "title": detail.title,
                "description": detail.description.map(|d| cut_chars(&d, MAX_DESC_RESULT_CHARS)),
                "state": detail.state_name.unwrap_or(detail.state_type),
                "dueDate": detail.due_date,
                "labels": labels,
                "project": detail.project_name,
                "list": Value::Null,
                "assignee": detail.assignee_name,
                "priority": priority_label(detail.priority),
                "url": detail.url,
                "comments": Vec::<Value>::new(),
                "commentsFromCache": true,
            })
        }
    };
    serde_json::to_string(&out).map_err(|_| "Internal error.".to_string())
}

// ── Options loading & team-scoped validation ────────────────────────────────

#[derive(Debug, Clone)]
pub(crate) struct OptionItem {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub(crate) struct LinearOptionsData {
    pub teams: Vec<OptionItem>,
    pub projects: Vec<OptionItem>,
    pub states: Vec<WorkflowState>,
    pub members: Vec<TeamOptionUser>,
    pub labels: Vec<TeamOptionLabel>,
    pub cycles: Vec<ParsedCycle>,
}

pub(crate) async fn load_linear_options(state: &AppState) -> Result<LinearOptionsData, String> {
    if !state.module_active(ModuleId::Linear) {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let filter_opts = idb::list_filter_options(&state.pool)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    let auth = commands::authed(state).await.map_err(|e| e.to_string())?;
    let (states, members, labels, cycles) = tokio::try_join!(
        state.linear.workflow_states(&auth),
        state.linear.users_with_teams(&auth),
        state.linear.labels_with_team(&auth),
        state.linear.cycles(&auth),
    )
    .map_err(|e| CmdError::from(e).to_string())?;
    Ok(LinearOptionsData {
        teams: filter_opts
            .teams
            .into_iter()
            .map(|t| OptionItem {
                id: t.id,
                name: t.key,
            })
            .collect(),
        projects: filter_opts
            .projects
            .into_iter()
            .map(|p| OptionItem {
                id: p.id,
                name: p.name,
            })
            .collect(),
        states,
        members,
        labels,
        cycles,
    })
}

pub(crate) async fn load_google_lists(pool: &SqlitePool) -> Result<Vec<OptionItem>, String> {
    let lists = gdb::list_options(pool)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    Ok(lists
        .into_iter()
        .map(|l| OptionItem {
            id: l.id,
            name: l.key,
        })
        .collect())
}

pub(crate) fn task_options_linear_json(opts: &LinearOptionsData) -> Value {
    let projects: Vec<Value> = opts
        .projects
        .iter()
        .take(MAX_OPTIONS_PER_GROUP)
        .map(|p| json!({ "id": p.id, "name": p.name }))
        .collect();
    let teams: Vec<Value> = opts
        .teams
        .iter()
        .take(MAX_OPTIONS_PER_GROUP)
        .map(|team| {
            let states: Vec<Value> = opts
                .states
                .iter()
                .filter(|s| s.team_id == team.id)
                .take(MAX_OPTIONS_PER_GROUP)
                .map(|s| json!({ "id": s.id, "name": s.name }))
                .collect();
            let members: Vec<Value> = opts
                .members
                .iter()
                .filter(|m| m.team_ids.is_empty() || m.team_ids.iter().any(|t| t == &team.id))
                .take(MAX_OPTIONS_PER_GROUP)
                .map(|m| json!({ "id": m.id, "name": m.name }))
                .collect();
            let labels: Vec<Value> = opts
                .labels
                .iter()
                .filter(|l| l.team_id.as_deref().is_none_or(|t| t == team.id))
                .take(MAX_OPTIONS_PER_GROUP)
                .map(|l| json!({ "id": l.id, "name": l.name.clone().unwrap_or_else(|| l.id.clone()) }))
                .collect();
            let cycles: Vec<Value> = opts
                .cycles
                .iter()
                .filter(|c| c.team_id.as_deref() == Some(team.id.as_str()))
                .take(MAX_OPTIONS_PER_GROUP)
                .map(|c| {
                    let name = c
                        .name
                        .clone()
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| format!("Cycle {}", c.number.unwrap_or(0)));
                    json!({ "id": c.id, "name": name })
                })
                .collect();
            json!({
                "id": team.id,
                "name": team.name,
                "states": states,
                "members": members,
                "labels": labels,
                "projects": projects,
                "cycles": cycles,
            })
        })
        .collect();
    json!({ "source": "linear", "teams": teams })
}

pub(crate) fn task_options_google_json(lists: &[OptionItem]) -> Value {
    let out: Vec<Value> = lists
        .iter()
        .take(MAX_OPTIONS_PER_GROUP)
        .map(|l| json!({ "id": l.id, "name": l.name }))
        .collect();
    json!({ "source": "google-tasks", "lists": out })
}

pub(crate) fn resolve_linear_done_state<'a>(
    states: &'a [WorkflowState],
    team_id: &str,
    done: bool,
) -> Result<&'a WorkflowState, String> {
    let team_states: Vec<&WorkflowState> = states.iter().filter(|s| s.team_id == team_id).collect();
    if done {
        team_states
            .into_iter()
            .find(|s| s.r#type == "completed")
            .ok_or_else(|| "No completed state found for that team.".to_string())
    } else {
        team_states
            .iter()
            .copied()
            .find(|s| s.r#type == "unstarted")
            .or_else(|| team_states.into_iter().find(|s| s.r#type == "backlog"))
            .ok_or_else(|| "No unstarted or backlog state found for that team.".to_string())
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedLinearNames {
    pub team_name: String,
    pub state_name: Option<String>,
    pub state_id: Option<String>,
    pub assignee_name: Option<String>,
    pub label_names: Vec<String>,
    pub project_name: Option<String>,
}

pub(crate) fn check_linear_team_fields(
    opts: &LinearOptionsData,
    team_id: &str,
    state_id: Option<&str>,
    done: Option<bool>,
    assignee_id: Option<&str>,
    label_ids: Option<&[String]>,
    project_id: Option<&str>,
) -> Result<ResolvedLinearNames, String> {
    let team = opts
        .teams
        .iter()
        .find(|t| t.id == team_id)
        .ok_or_else(|| "Unknown teamId.".to_string())?;
    let mut resolved = ResolvedLinearNames {
        team_name: team.name.clone(),
        ..Default::default()
    };

    if let Some(sid) = state_id {
        let st = opts
            .states
            .iter()
            .find(|s| s.id == sid)
            .ok_or_else(|| "Unknown stateId.".to_string())?;
        if st.team_id != team_id {
            return Err("That state does not belong to this team.".to_string());
        }
        resolved.state_id = Some(st.id.clone());
        resolved.state_name = Some(st.name.clone());
    } else if let Some(d) = done {
        let st = resolve_linear_done_state(&opts.states, team_id, d)?;
        resolved.state_id = Some(st.id.clone());
        resolved.state_name = Some(st.name.clone());
    }

    if let Some(uid) = assignee_id {
        let member = opts
            .members
            .iter()
            .find(|m| m.id == uid)
            .ok_or_else(|| "Unknown assigneeId.".to_string())?;
        if !member.team_ids.is_empty() && !member.team_ids.iter().any(|t| t == team_id) {
            return Err("That member does not belong to this team.".to_string());
        }
        resolved.assignee_name = Some(member.name.clone());
    }

    if let Some(lids) = label_ids {
        for lid in lids {
            let label = opts
                .labels
                .iter()
                .find(|l| l.id == *lid)
                .ok_or_else(|| "Unknown labelId.".to_string())?;
            if label.team_id.as_deref().is_some_and(|t| t != team_id) {
                return Err("That label does not belong to this team.".to_string());
            }
            resolved
                .label_names
                .push(label.name.clone().unwrap_or_else(|| label.id.clone()));
        }
    }

    if let Some(pid) = project_id {
        let proj = opts
            .projects
            .iter()
            .find(|p| p.id == pid)
            .ok_or_else(|| "Unknown projectId.".to_string())?;
        resolved.project_name = Some(proj.name.clone());
    }

    Ok(resolved)
}

pub(crate) fn check_google_list<'a>(
    lists: &'a [OptionItem],
    requested: Option<&str>,
) -> Result<&'a OptionItem, String> {
    match requested {
        Some(id) => lists
            .iter()
            .find(|l| l.id == id)
            .ok_or_else(|| "Unknown listId.".to_string()),
        None => lists.first().ok_or_else(|| NO_GOOGLE_LIST_MSG.to_string()),
    }
}

// ── Payload & summary builders ──────────────────────────────────────────────

pub(crate) fn build_create_payload_and_summary(
    req: &ValidatedCreateTask,
    linear_names: Option<&ResolvedLinearNames>,
    google_list: Option<&OptionItem>,
) -> Result<(Value, String), String> {
    let mut payload = Map::new();
    payload.insert("source".into(), json!(req.source));
    payload.insert("title".into(), json!(req.title));
    if let Some(ref d) = req.description {
        payload.insert("description".into(), json!(d));
    }
    if let Some(ref due) = req.due_date {
        payload.insert("dueDate".into(), json!(due));
    }

    let title_clean = approvals::clean_text(&req.title);
    let mut summary = match req.source.as_str() {
        "linear" => {
            let tid = req
                .team_id
                .as_ref()
                .ok_or_else(|| INVALID_ARGS.to_string())?;
            payload.insert("teamId".into(), json!(tid));
            let team_label = linear_names
                .map(|n| approvals::clean_text(&n.team_name))
                .unwrap_or_else(|| approvals::clean_text(tid));
            let mut out = format!("Create Linear task \"{title_clean}\" in team {team_label}");
            if let Some(ref sid) = req.state_id {
                payload.insert("stateId".into(), json!(sid));
                let name = linear_names
                    .and_then(|n| n.state_name.as_deref())
                    .map(approvals::clean_text)
                    .unwrap_or_else(|| approvals::clean_text(sid));
                let _ = write!(&mut out, ", state {name}");
            }
            if let Some(p) = req.priority {
                payload.insert("priority".into(), json!(p));
                let _ = write!(&mut out, ", priority {}", priority_label(p));
            }
            if let Some(ref aid) = req.assignee_id {
                payload.insert("assigneeId".into(), json!(aid));
                let name = linear_names
                    .and_then(|n| n.assignee_name.as_deref())
                    .map(approvals::clean_text)
                    .unwrap_or_else(|| approvals::clean_text(aid));
                let _ = write!(&mut out, ", assignee {name}");
            }
            if let Some(ref lids) = req.label_ids {
                payload.insert("labelIds".into(), json!(lids));
                if !lids.is_empty() {
                    let names: Vec<String> = match linear_names {
                        Some(n) if !n.label_names.is_empty() => n
                            .label_names
                            .iter()
                            .map(|s| approvals::clean_text(s))
                            .collect(),
                        _ => lids.iter().map(|s| approvals::clean_text(s)).collect(),
                    };
                    let _ = write!(&mut out, ", labels [{}]", names.join(", "));
                }
            }
            if let Some(ref pid) = req.project_id {
                payload.insert("projectId".into(), json!(pid));
                let name = linear_names
                    .and_then(|n| n.project_name.as_deref())
                    .map(approvals::clean_text)
                    .unwrap_or_else(|| approvals::clean_text(pid));
                let _ = write!(&mut out, ", project {name}");
            }
            out
        }
        "google-tasks" => {
            let list = google_list.ok_or_else(|| NO_GOOGLE_LIST_MSG.to_string())?;
            payload.insert("listId".into(), json!(list.id));
            format!(
                "Create Google Tasks task \"{title_clean}\" in list {}",
                approvals::clean_text(&list.name)
            )
        }
        _ => return Err(INVALID_ARGS.to_string()),
    };

    if let Some(ref due) = req.due_date {
        let _ = write!(&mut summary, ", due {}", format_short_day(due));
    }
    if let Some(ref d) = req.description {
        let _ = write!(&mut summary, ", description {}", text_preview(d));
    }
    Ok((Value::Object(payload), summary))
}

pub(crate) fn build_edit_payload_and_summary(
    req: &ValidatedEditTask,
    old: &CachedTask,
    linear_names: Option<&ResolvedLinearNames>,
) -> Result<(Value, String), String> {
    let mut payload = Map::new();
    payload.insert("source".into(), json!(req.source));
    payload.insert("id".into(), json!(old.id));

    let mut changes: Vec<String> = Vec::new();
    if let Some(ref new_title) = req.title {
        payload.insert("title".into(), json!(new_title));
        changes.push(format!(
            "title: \"{}\" -> \"{}\"",
            approvals::clean_text(&old.title),
            approvals::clean_text(new_title)
        ));
    }
    if let Some(ref state_id) = req.state_id {
        payload.insert("stateId".into(), json!(state_id));
        let new_name = linear_names
            .and_then(|n| n.state_name.as_deref())
            .map(approvals::clean_text)
            .unwrap_or_else(|| approvals::clean_text(state_id));
        let old_name = old
            .state_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(approvals::clean_text);
        match old_name {
            Some(o) => changes.push(format!("state: \"{o}\" -> \"{new_name}\"")),
            None => changes.push(format!("state: -> \"{new_name}\"")),
        }
    }
    if let Some(done) = req.done {
        payload.insert("done".into(), json!(done));
        let new_name = if req.source == "linear" {
            linear_names
                .and_then(|n| n.state_name.as_deref())
                .map(approvals::clean_text)
                .unwrap_or_else(|| if done { "Done" } else { "To do" }.to_string())
        } else if done {
            "Done".to_string()
        } else {
            "To do".to_string()
        };
        let old_name = old
            .state_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(approvals::clean_text);
        match old_name {
            Some(o) => changes.push(format!("state: \"{o}\" -> \"{new_name}\"")),
            None => changes.push(format!("state: -> \"{new_name}\"")),
        }
    }
    if let Some(p) = req.priority {
        payload.insert("priority".into(), json!(p));
        changes.push(format!(
            "priority: {} -> {}",
            priority_label(old.priority),
            priority_label(p)
        ));
    }
    if let Some(ref opt) = req.due_date {
        payload.insert("dueDate".into(), json!(opt));
        let old_due = old
            .due_date
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(format_short_day)
            .unwrap_or_else(|| "none".to_string());
        let new_due = opt
            .as_deref()
            .map(format_short_day)
            .unwrap_or_else(|| "cleared".to_string());
        changes.push(format!("due date: {old_due} -> {new_due}"));
    }
    if let Some(ref opt) = req.assignee_id {
        payload.insert("assigneeId".into(), json!(opt));
        let old_assignee = old
            .assignee_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(approvals::clean_text)
            .unwrap_or_else(|| "unassigned".to_string());
        let new_assignee = match opt {
            None => "unassigned".to_string(),
            Some(aid) => linear_names
                .and_then(|n| n.assignee_name.as_deref())
                .map(approvals::clean_text)
                .unwrap_or_else(|| approvals::clean_text(aid)),
        };
        changes.push(format!("assignee: {old_assignee} -> {new_assignee}"));
    }
    if let Some(ref lids) = req.label_ids {
        payload.insert("labelIds".into(), json!(lids));
        let old_labels: Vec<String> = old
            .labels
            .iter()
            .map(|(_, name)| approvals::clean_text(name))
            .collect();
        let old_str = if old_labels.is_empty() {
            "none".to_string()
        } else {
            format!("[{}]", old_labels.join(", "))
        };
        let new_str = if lids.is_empty() {
            "cleared".to_string()
        } else {
            let names: Vec<String> = match linear_names {
                Some(n) if !n.label_names.is_empty() => n
                    .label_names
                    .iter()
                    .map(|s| approvals::clean_text(s))
                    .collect(),
                _ => lids.iter().map(|s| approvals::clean_text(s)).collect(),
            };
            format!("[{}]", names.join(", "))
        };
        changes.push(format!("labels: {old_str} -> {new_str}"));
    }
    if let Some(ref opt) = req.project_id {
        payload.insert("projectId".into(), json!(opt));
        let old_proj = old
            .project_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(approvals::clean_text)
            .unwrap_or_else(|| "none".to_string());
        let new_proj = match opt {
            None => "cleared".to_string(),
            Some(pid) => linear_names
                .and_then(|n| n.project_name.as_deref())
                .map(approvals::clean_text)
                .unwrap_or_else(|| approvals::clean_text(pid)),
        };
        changes.push(format!("project: {old_proj} -> {new_proj}"));
    }
    if let Some(ref opt) = req.description {
        payload.insert("description".into(), json!(opt));
        let old_desc = old
            .description
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(text_preview)
            .unwrap_or_else(|| "none".to_string());
        let new_desc = opt
            .as_deref()
            .map(text_preview)
            .unwrap_or_else(|| "cleared".to_string());
        changes.push(format!("description: {old_desc} -> {new_desc}"));
    }

    let summary = format!(
        "Edit {} task {}: \"{}\": {}",
        source_display_name(&req.source),
        approvals::clean_text(&old.identifier),
        approvals::clean_text(&old.title),
        changes.join(", ")
    );
    Ok((Value::Object(payload), summary))
}

pub(crate) fn build_delete_summary(task: &CachedTask) -> String {
    let warning = if task.source == "google-tasks" {
        "This cannot be undone."
    } else {
        "Linear keeps it in the trash for 30 days."
    };
    format!(
        "Delete {} task {}: \"{}\". {warning}",
        source_display_name(&task.source),
        approvals::clean_text(&task.identifier),
        approvals::clean_text(&task.title)
    )
}

pub(crate) fn build_comment_summary(task: &CachedTask, body: &str, is_reply: bool) -> String {
    let verb = if is_reply {
        "Reply to comment on Linear"
    } else {
        "Comment on Linear"
    };
    format!(
        "{verb} {}: \"{}\": {}",
        approvals::clean_text(&task.identifier),
        approvals::clean_text(&task.title),
        text_preview(body)
    )
}

pub(crate) fn build_new_reminder_summary(text: &str, due_at: &str) -> String {
    format!(
        "Set reminder \"{}\" (due {})",
        approvals::clean_text(text),
        format_reminder_when(due_at)
    )
}

pub(crate) fn build_reminder_summary(action: &str, reminder: &ReminderRow) -> String {
    format!(
        "{action} reminder #{}: \"{}\" (due {})",
        reminder.id,
        approvals::clean_text(&reminder.text),
        format_reminder_when(&reminder.due_at)
    )
}

pub(crate) fn to_linear_create_input(
    req: &ValidatedCreateTask,
) -> Result<CreateIssueInput, String> {
    Ok(CreateIssueInput {
        team_id: req
            .team_id
            .clone()
            .ok_or_else(|| INVALID_ARGS.to_string())?,
        title: req.title.clone(),
        description: req.description.clone(),
        state_id: req.state_id.clone(),
        priority: req.priority,
        due_date: req.due_date.clone(),
        assignee_id: req.assignee_id.clone(),
        label_ids: req.label_ids.clone(),
        project_id: req.project_id.clone(),
        ..Default::default()
    })
}

pub(crate) fn to_linear_update_patch(
    req: &ValidatedEditTask,
    resolved_state_id: Option<String>,
) -> UpdateIssuePatch {
    UpdateIssuePatch {
        title: req.title.clone(),
        state_id: resolved_state_id.or_else(|| req.state_id.clone()),
        priority: req.priority,
        due_date: req.due_date.clone(),
        assignee_id: req.assignee_id.clone(),
        description: req.description.clone(),
        label_ids: req.label_ids.clone(),
        project_id: req.project_id.clone(),
        ..Default::default()
    }
}

pub(crate) fn to_google_create_input(
    req: &ValidatedCreateTask,
    list_id: String,
) -> commands::google_tasks::CreateTaskInput {
    commands::google_tasks::CreateTaskInput {
        list_id,
        title: req.title.clone(),
        description: req.description.clone(),
        due_date: req.due_date.clone(),
        ..Default::default()
    }
}

pub(crate) fn to_google_update_patch(req: &ValidatedEditTask) -> gtasks::TaskPatch {
    gtasks::TaskPatch {
        title: req.title.clone(),
        state_id: req
            .done
            .map(|d| if d { gtasks::DONE_ID } else { gtasks::TODO_ID }.to_string()),
        due_date: req.due_date.clone(),
        description: req.description.clone(),
    }
}

// ── Docs read/sync tools ────────────────────────────────────────────────────

pub(crate) async fn list_docs_sources_inner(
    pool: &SqlitePool,
    docs_active: bool,
    providers: ActiveProviders,
) -> Result<String, String> {
    if !docs_active {
        return Err(UNKNOWN_TOOL.to_string());
    }
    let sources = list_docs_sources_logic(pool, providers)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    let out: Vec<Value> = sources
        .into_iter()
        .map(|s| {
            json!({
                "id": s.id,
                "name": s.name,
                "kind": s.kind,
                "lastSyncedAt": s.last_synced_at,
            })
        })
        .collect();
    serde_json::to_string(&out).map_err(|_| "Internal error.".to_string())
}

fn sanitize_docs_error(err: &CmdError) -> String {
    match err {
        // Never surface arbitrary text that might carry paths or tokens.
        CmdError::Assistant(_) => "Sync failed.".to_string(),
        other => other.to_string(),
    }
}

pub(crate) async fn sync_docs_with<F, Fut>(
    pool: &SqlitePool,
    lock: &tokio::sync::Mutex<()>,
    source_id: Option<&str>,
    docs_active: bool,
    providers: ActiveProviders,
    run_one: F,
) -> Result<String, String>
where
    F: Fn(DocsSource) -> Fut,
    Fut: Future<Output = Result<IndexStats, CmdError>>,
{
    if !docs_active {
        return Err(UNKNOWN_TOOL.to_string());
    }
    let Ok(_guard) = lock.try_lock() else {
        return Err(DOCS_ALREADY_SYNCING_MSG.to_string());
    };
    let all = list_docs_sources_logic(pool, providers)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    let targets: Vec<DocsSource> = match source_id {
        Some(id) => {
            let found = all
                .into_iter()
                .find(|s| s.id == id)
                .ok_or_else(|| UNKNOWN_DOC_SOURCE_MSG.to_string())?;
            vec![found]
        }
        None => all,
    };

    let mut results = Vec::with_capacity(targets.len());
    for source in targets {
        let name = source.name.clone();
        match run_one(source).await {
            Ok(stats) => results.push(json!({
                "name": name,
                "filesChanged": stats.indexed + stats.removed,
            })),
            Err(err) => results.push(json!({
                "name": name,
                "error": sanitize_docs_error(&err),
            })),
        }
    }
    serde_json::to_string(&results).map_err(|_| "Internal error.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_state;
    use crate::db::google_tasks::{upsert_lists, upsert_task};
    use crate::db::issues::{replace_labels, upsert_issue, IssueRecord, LabelRecord};
    use crate::google::tasks::{ParsedList, ParsedTask};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn linear_rec(
        id: &str,
        identifier: &str,
        title: &str,
        state_type: &str,
        team_id: &str,
    ) -> IssueRecord {
        IssueRecord {
            id: id.into(),
            identifier: identifier.into(),
            title: title.into(),
            description: Some("Old desc".into()),
            due_date: Some("2027-01-01".into()),
            started_at: None,
            completed_at: None,
            priority: 2,
            url: format!("https://linear.app/issue/{identifier}"),
            state_id: Some("s_todo".into()),
            state_name: Some("Todo".into()),
            state_type: Some(state_type.into()),
            state_color: Some("#aaa".into()),
            assignee_id: Some("u1".into()),
            assignee_name: Some("Ada".into()),
            team_id: Some(team_id.into()),
            team_key: Some("ENG".into()),
            project_id: Some("p1".into()),
            project_name: Some("Alpha".into()),
            parent_id: None,
            estimate: None,
            cycle_name: None,
            cycle_number: None,
            milestone_name: None,
            link_count: 0,
            pr_count: 0,
            attachments_truncated: false,
            created_at: "2026-12-01T00:00:00Z".into(),
            updated_at: "2026-12-20T00:00:00Z".into(),
            archived_at: None,
            raw_json: "{}".into(),
        }
    }

    async fn seed_linear_issue(pool: &SqlitePool, rec: &IssueRecord, labels: &[(&str, &str)]) {
        let mut tx = pool.begin().await.unwrap();
        upsert_issue(&mut tx, rec).await.unwrap();
        let recs: Vec<LabelRecord> = labels
            .iter()
            .map(|(id, name)| LabelRecord {
                label_id: (*id).into(),
                name: Some((*name).into()),
                color: Some("#fff".into()),
            })
            .collect();
        replace_labels(&mut tx, &rec.id, &recs).await.unwrap();
        tx.commit().await.unwrap();
    }

    fn sample_options() -> LinearOptionsData {
        LinearOptionsData {
            teams: vec![
                OptionItem {
                    id: "t1".into(),
                    name: "ENG".into(),
                },
                OptionItem {
                    id: "t2".into(),
                    name: "OPS".into(),
                },
            ],
            projects: vec![OptionItem {
                id: "p1".into(),
                name: "Alpha".into(),
            }],
            states: vec![
                WorkflowState {
                    id: "s_t1_back".into(),
                    name: "Backlog".into(),
                    r#type: "backlog".into(),
                    color: "#888".into(),
                    team_id: "t1".into(),
                },
                WorkflowState {
                    id: "s_t1_todo".into(),
                    name: "Todo".into(),
                    r#type: "unstarted".into(),
                    color: "#aaa".into(),
                    team_id: "t1".into(),
                },
                WorkflowState {
                    id: "s_t1_done".into(),
                    name: "Done".into(),
                    r#type: "completed".into(),
                    color: "#0a0".into(),
                    team_id: "t1".into(),
                },
                WorkflowState {
                    id: "s_t2_back".into(),
                    name: "Icebox".into(),
                    r#type: "backlog".into(),
                    color: "#888".into(),
                    team_id: "t2".into(),
                },
            ],
            members: vec![
                TeamOptionUser {
                    id: "u1".into(),
                    name: "Ada".into(),
                    team_ids: vec!["t1".into()],
                },
                TeamOptionUser {
                    id: "u2".into(),
                    name: "Bob".into(),
                    team_ids: vec!["t2".into()],
                },
            ],
            labels: vec![
                TeamOptionLabel {
                    id: "l1".into(),
                    name: Some("bug".into()),
                    team_id: Some("t1".into()),
                },
                TeamOptionLabel {
                    id: "l2".into(),
                    name: Some("ops-only".into()),
                    team_id: Some("t2".into()),
                },
                TeamOptionLabel {
                    id: "l_shared".into(),
                    name: Some("shared".into()),
                    team_id: None,
                },
            ],
            cycles: vec![ParsedCycle {
                id: "c1".into(),
                number: Some(7),
                name: None,
                team_id: Some("t1".into()),
            }],
        }
    }

    #[tokio::test]
    async fn find_tasks_matches_all_words_filters_done_and_escapes_like() {
        let (_d, state) = test_state(&[ModuleId::Linear, ModuleId::GoogleTasks]).await;
        seed_linear_issue(
            &state.pool,
            &linear_rec("i1", "ENG-12", "50% quota_report fix", "unstarted", "t1"),
            &[("l1", "bug")],
        )
        .await;
        seed_linear_issue(
            &state.pool,
            &linear_rec("i2", "ENG-13", "50% quotaXreport done", "completed", "t1"),
            &[],
        )
        .await;

        let req = validate_find_tasks(&json!({
            "source": "linear",
            "query": "50% quota_report",
        }))
        .unwrap();
        let rows: Value =
            serde_json::from_str(&find_tasks_inner(&state.pool, &req).await.unwrap()).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["identifier"], "ENG-12");

        // Unescaped `_` would match quotaXreport; escaped must NOT match.
        let miss = validate_find_tasks(&json!({
            "source": "linear",
            "query": "quota_report",
            "includeDone": true,
        }))
        .unwrap();
        let miss_rows: Value =
            serde_json::from_str(&find_tasks_inner(&state.pool, &miss).await.unwrap()).unwrap();
        assert_eq!(miss_rows.as_array().unwrap().len(), 1);
        assert_eq!(miss_rows[0]["id"], "i1");

        // Backslash escape works as literal.
        seed_linear_issue(
            &state.pool,
            &linear_rec("i3", "ENG-14", r"path a\b", "unstarted", "t1"),
            &[],
        )
        .await;
        let bs = validate_find_tasks(&json!({ "source": "linear", "query": r"a\b" })).unwrap();
        let bs_rows: Value =
            serde_json::from_str(&find_tasks_inner(&state.pool, &bs).await.unwrap()).unwrap();
        assert_eq!(bs_rows.as_array().unwrap().len(), 1);
        assert_eq!(bs_rows[0]["id"], "i3");

        // Matches identifier too.
        let by_id = validate_find_tasks(&json!({ "source": "linear", "query": "eng-12" })).unwrap();
        let by_id_rows: Value =
            serde_json::from_str(&find_tasks_inner(&state.pool, &by_id).await.unwrap()).unwrap();
        assert_eq!(by_id_rows.as_array().unwrap().len(), 1);

        // Google tasks escaping + includeDone.
        upsert_lists(
            &state.pool,
            &[ParsedList {
                id: "L1".into(),
                title: "Home".into(),
            }],
        )
        .await
        .unwrap();
        for (id, title, completed) in [("g1", "Buy 100%_milk", false), ("g2", "Buy 100Xmilk", true)]
        {
            upsert_task(
                &state.pool,
                "gt_L1",
                &ParsedTask {
                    id: id.into(),
                    parent: None,
                    title: title.into(),
                    notes: None,
                    completed,
                    completed_at: None,
                    due_date: Some("2027-01-05".into()),
                    position: "0001".into(),
                    web_link: Some("https://tasks.google.com/task/1".into()),
                    updated: "2026-12-20T00:00:00Z".into(),
                },
                "now",
            )
            .await
            .unwrap();
        }
        let greq = validate_find_tasks(&json!({
            "source": "google-tasks",
            "query": "100%_milk",
            "includeDone": true,
        }))
        .unwrap();
        let grows: Value =
            serde_json::from_str(&find_tasks_inner(&state.pool, &greq).await.unwrap()).unwrap();
        assert_eq!(grows.as_array().unwrap().len(), 1);
        assert_eq!(grows[0]["listName"], "Home");

        // Invalid limits & extra fields rejected.
        assert!(validate_find_tasks(&json!({ "source": "linear", "limit": 0 })).is_err());
        assert!(validate_find_tasks(&json!({ "source": "linear", "limit": 51 })).is_err());
        assert!(validate_find_tasks(&json!({ "source": "linear", "extra": 1 })).is_err());
        assert!(validate_find_tasks(&json!({
            "source": "linear",
            "query": "x".repeat(301),
        }))
        .is_err());
    }

    #[test]
    fn validators_refuse_extra_args_linear_fields_on_google_and_require_changes() {
        // Linear-only fields refused on google-tasks create & edit.
        for field in [
            json!({ "teamId": "t1" }),
            json!({ "stateId": "s1" }),
            json!({ "priority": 1 }),
            json!({ "assigneeId": "u1" }),
            json!({ "labelIds": ["l1"] }),
            json!({ "projectId": "p1" }),
        ] {
            let mut create = json!({ "source": "google-tasks", "title": "Hi" });
            for (k, v) in field.as_object().unwrap() {
                create[k] = v.clone();
            }
            assert!(validate_create_task(&create).is_err(), "{create}");
        }
        assert!(validate_create_task(&json!({
            "source": "linear",
            "teamId": "t1",
            "listId": "gt_L1",
            "title": "Hi"
        }))
        .is_err());

        // Multiline title refused.
        assert!(validate_create_task(&json!({
            "source": "linear",
            "teamId": "t1",
            "title": "Line1\nLine2"
        }))
        .is_err());

        // Edit requires at least one change, forbids stateId + done together, accepts null clears.
        assert!(validate_edit_task(&json!({ "source": "linear", "id": "i1" })).is_err());
        assert!(validate_edit_task(&json!({
            "source": "linear",
            "id": "i1",
            "stateId": "s1",
            "done": true,
        }))
        .is_err());
        let clear = validate_edit_task(&json!({
            "source": "linear",
            "id": "i1",
            "description": null,
            "dueDate": null,
            "assigneeId": null,
            "projectId": null,
        }))
        .unwrap();
        assert_eq!(clear.description, Some(None));
        assert_eq!(clear.due_date, Some(None));
        assert_eq!(clear.assignee_id, Some(None));
        assert_eq!(clear.project_id, Some(None));

        // Extra keys refused across all validators.
        assert!(validate_create_task(
            &json!({ "source": "google-tasks", "title": "Hi", "extra": 1 })
        )
        .is_err());
        assert!(validate_edit_task(
            &json!({ "source": "google-tasks", "id": "g1", "done": true, "extra": 1 })
        )
        .is_err());
        assert!(
            validate_delete_task(&json!({ "source": "linear", "id": "i1", "extra": 1 })).is_err()
        );
        assert!(validate_comment(&json!({ "id": "i1", "body": "ok", "extra": 1 })).is_err());
        assert!(validate_reminder_id(&json!({ "id": 1, "extra": 1 })).is_err());
        assert!(validate_sync_docs(&json!({ "extra": 1 })).is_err());
    }

    #[test]
    fn cross_team_state_label_member_refused_and_done_maps_correctly() {
        let opts = sample_options();

        // State of another team refused.
        assert!(
            check_linear_team_fields(&opts, "t1", Some("s_t2_back"), None, None, None, None)
                .is_err()
        );
        // Label of another team refused.
        assert!(check_linear_team_fields(
            &opts,
            "t1",
            None,
            None,
            None,
            Some(&["l2".into()]),
            None
        )
        .is_err());
        // Member of another team refused.
        assert!(check_linear_team_fields(&opts, "t1", None, None, Some("u2"), None, None).is_err());
        // Workspace label allowed on t1.
        let ok = check_linear_team_fields(
            &opts,
            "t1",
            Some("s_t1_todo"),
            None,
            Some("u1"),
            Some(&["l1".into(), "l_shared".into()]),
            Some("p1"),
        )
        .unwrap();
        assert_eq!(ok.team_name, "ENG");
        assert_eq!(ok.state_name.as_deref(), Some("Todo"));
        assert_eq!(ok.assignee_name.as_deref(), Some("Ada"));
        assert_eq!(ok.label_names, vec!["bug", "shared"]);
        assert_eq!(ok.project_name.as_deref(), Some("Alpha"));

        // done=true picks first completed state.
        assert_eq!(
            resolve_linear_done_state(&opts.states, "t1", true)
                .unwrap()
                .id,
            "s_t1_done"
        );
        // done=false picks first unstarted state (t1), or falls back to backlog (t2).
        assert_eq!(
            resolve_linear_done_state(&opts.states, "t1", false)
                .unwrap()
                .id,
            "s_t1_todo"
        );
        assert_eq!(
            resolve_linear_done_state(&opts.states, "t2", false)
                .unwrap()
                .id,
            "s_t2_back"
        );
        // t2 has no completed state.
        assert!(resolve_linear_done_state(&opts.states, "t2", true).is_err());
    }

    #[tokio::test]
    async fn summaries_use_names_old_to_new_preview_lengths_and_delete_warnings() {
        let (_d, state) = test_state(&[ModuleId::Linear, ModuleId::GoogleTasks]).await;
        let opts = sample_options();
        seed_linear_issue(
            &state.pool,
            &linear_rec("i1", "ENG-12", "Fix\n\u{202E}bug", "unstarted", "t1"),
            &[("l1", "bug")],
        )
        .await;
        let cached = lookup_task(&state.pool, "linear", "eng-12")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cached.id, "i1");

        let edit_req = validate_edit_task(&json!({
            "source": "linear",
            "id": "ENG-12",
            "title": "Fixed bug",
            "description": null,
            "dueDate": null,
            "done": true,
            "priority": 1,
            "assigneeId": null,
            "labelIds": ["l1", "l_shared"],
            "projectId": null,
        }))
        .unwrap();
        let names = check_linear_team_fields(
            &opts,
            "t1",
            None,
            edit_req.done,
            None,
            edit_req.label_ids.as_deref(),
            None,
        )
        .unwrap();
        let (_payload, summary) =
            build_edit_payload_and_summary(&edit_req, &cached, Some(&names)).unwrap();
        assert!(summary.contains("ENG-12"), "{summary}");
        assert!(summary.contains("Fix bug"), "{summary}");
        assert!(
            !summary.contains('\n') && !summary.contains('\u{202E}'),
            "{summary}"
        );
        assert!(summary.contains("state: \"Todo\" -> \"Done\""), "{summary}");
        assert!(summary.contains("priority: High -> Urgent"), "{summary}");
        assert!(
            summary.contains("due date: Fri 1 Jan 2027 -> cleared"),
            "{summary}"
        );
        assert!(summary.contains("assignee: Ada -> unassigned"), "{summary}");
        assert!(
            summary.contains("labels: [bug] -> [bug, shared]"),
            "{summary}"
        );
        assert!(summary.contains("project: Alpha -> cleared"), "{summary}");
        assert!(
            summary.contains("description: \"Old desc\" (8 chars) -> cleared"),
            "{summary}"
        );

        let del_linear = build_delete_summary(&cached);
        assert!(
            del_linear.contains("Delete Linear task ENG-12"),
            "{del_linear}"
        );
        assert!(
            del_linear.contains("Linear keeps it in the trash for 30 days."),
            "{del_linear}"
        );

        let gtask = CachedTask {
            source: "google-tasks".into(),
            id: "gt_1".into(),
            identifier: "GT-1".into(),
            title: "Buy milk".into(),
            description: None,
            due_date: None,
            priority: 0,
            state_id: Some("gt_todo".into()),
            state_name: Some("To do".into()),
            state_type: "unstarted".into(),
            assignee_id: None,
            assignee_name: None,
            team_id: Some("gt_L1".into()),
            team_key: Some("Home".into()),
            list_name: Some("Home".into()),
            project_id: None,
            project_name: None,
            labels: Vec::new(),
            url: String::new(),
        };
        let del_google = build_delete_summary(&gtask);
        assert!(
            del_google.contains("Delete Google Tasks task GT-1"),
            "{del_google}"
        );
        assert!(
            del_google.contains("This cannot be undone."),
            "{del_google}"
        );

        let comment = build_comment_summary(&cached, "Hello\nworld!", true);
        assert!(
            comment.contains("Reply to comment on Linear ENG-12"),
            "{comment}"
        );
        assert!(comment.contains("\"Hello world!\" (12 chars)"), "{comment}");
    }

    #[tokio::test]
    async fn sync_docs_refuses_concurrent_run_module_off_and_hides_paths_in_errors() {
        let (_d, state) = test_state(&[ModuleId::Docs, ModuleId::Github]).await;
        sqlx::query(
            "INSERT INTO docs_sources (id, kind, name, owner, repo, branch, position, created_at)
             VALUES ('o/r@main', 'github', 'Core Docs', 'o', 'r', 'main', 0, 'now')",
        )
        .execute(&state.pool)
        .await
        .unwrap();

        let lock = tokio::sync::Mutex::new(());
        let held = lock.lock().await;
        let err = sync_docs_with(
            &state.pool,
            &lock,
            None,
            true,
            ActiveProviders::ALL,
            |_| async { panic!("must not run while locked") },
        )
        .await
        .unwrap_err();
        assert_eq!(err, DOCS_ALREADY_SYNCING_MSG);
        drop(held);

        // Module off refused.
        assert_eq!(
            sync_docs_with(
                &state.pool,
                &lock,
                None,
                false,
                ActiveProviders::ALL,
                |_| async { panic!("must not run when docs is off") },
            )
            .await
            .unwrap_err(),
            UNKNOWN_TOOL
        );

        // Runs once and reports filesChanged.
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let res: Value = serde_json::from_str(
            &sync_docs_with(
                &state.pool,
                &lock,
                Some("o/r@main"),
                true,
                ActiveProviders::ALL,
                move |_| {
                    c.fetch_add(1, Ordering::SeqCst);
                    async {
                        Ok(IndexStats {
                            indexed: 3,
                            skipped: 5,
                            removed: 1,
                        })
                    }
                },
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(res, json!([{ "name": "Core Docs", "filesChanged": 4 }]));

        // Error text never leaks raw paths or assistant strings.
        let err_res: Value = serde_json::from_str(
            &sync_docs_with(
                &state.pool,
                &lock,
                Some("o/r@main"),
                true,
                ActiveProviders::ALL,
                |_| async { Err(CmdError::Assistant("/secret/path token=xyz".into())) },
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            err_res,
            json!([{ "name": "Core Docs", "error": "Sync failed." }])
        );
    }
}
