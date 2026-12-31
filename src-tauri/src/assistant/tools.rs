//! Tools exposed to the local assistant in OpenAI function-calling format.
//! Read, Chat, Mail, and reminder tools run at once; Write tools and
//! `propose_memory` create pending approvals and never execute here.

use std::future::Future;

use serde_json::{json, Value};
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, Duration, OffsetDateTime};

use super::{approvals, engine, projects, pull_request, sessions, store, triage, week};
use crate::commands::AppState;
use crate::db::{google as google_db, jira as jdb};
use crate::google::{self, calendar};
use crate::jira::{self, JiraError, JiraRequest};
use crate::mcp;
use crate::mcp::tools::Gate;
use crate::modules::ModuleId;

const MAX_ARGS_BYTES: usize = 64 * 1024;
const MAX_RESULT_CHARS: usize = 24_000;
const MAX_ATTENTION_ITEMS: usize = 50;
const MAX_REMINDER_CHARS: usize = 300;
const MAX_REMINDER_DAYS: i64 = 365 * 2;
pub(crate) const MAX_EVENT_TITLE_CHARS: usize = 200;
pub(crate) const MAX_EVENT_LOCATION_CHARS: usize = 300;
pub(crate) const MAX_EVENT_DESC_CHARS: usize = 5_000;
pub(crate) const MAX_EVENT_DAYS: i64 = 14;
pub(crate) const MAX_EVENT_ATTENDEES: usize = 20;
pub(crate) const MAX_EVENT_AHEAD_DAYS: i64 = 365 * 2;
pub(crate) const MAX_JIRA_COMMENT_CHARS: usize = 5_000;
const MAX_JIRA_STATUS_CHARS: usize = 200;
const MAX_TASK_ID_CHARS: usize = 200;
pub(crate) const INVALID_ARGS: &str = "Invalid arguments.";
pub(crate) const PAST_DATE_MSG: &str = "The new date is in the past.";
const UNKNOWN_TOOL: &str = "Unknown tool, or it is not available right now.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedJiraMove {
    pub key: String,
    pub transition_id: String,
    pub to_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedCalendarEvent {
    pub account_id: String,
    pub calendar_id: String,
    pub title: String,
    /// Timed: UTC RFC 3339. All-day: `YYYY-MM-DD`.
    pub start: String,
    /// Timed: UTC RFC 3339. All-day: exclusive `YYYY-MM-DD`.
    pub end: String,
    pub all_day: bool,
    pub location: Option<String>,
    pub description: Option<String>,
    pub attendees: Vec<String>,
    pub meet: bool,
}

pub enum Outcome {
    Result(String),
    Waiting { summary: String },
}

fn function_def(name: &str, description: &str, parameters: Value) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": parameters,
        }
    })
}

pub(crate) fn reschedule_source_module(source: &str) -> Option<ModuleId> {
    match source {
        "linear" => Some(ModuleId::Linear),
        "google-tasks" => Some(ModuleId::GoogleTasks),
        "local-tasks" => Some(ModuleId::LocalTasks),
        _ => None,
    }
}

fn week_active(state: &AppState) -> bool {
    [
        ModuleId::Linear,
        ModuleId::Jira,
        ModuleId::GoogleTasks,
        ModuleId::LocalTasks,
        ModuleId::GoogleCalendar,
    ]
    .iter()
    .any(|m| state.module_active(*m))
}

fn reschedule_active(state: &AppState) -> bool {
    [
        ModuleId::Linear,
        ModuleId::GoogleTasks,
        ModuleId::LocalTasks,
    ]
    .iter()
    .any(|m| state.module_active(*m))
}

/// The OpenAI `"tools"` array: every enabled MCP tool across all gates
/// except `generate_report`, plus the assistant's own reminder, memory, and
/// (when enabled) calendar tools.
pub fn definitions_with(state: &AppState, calendar_write: bool) -> Vec<Value> {
    let mut out: Vec<Value> = mcp::tools::TOOLS
        .iter()
        .filter(|t| t.name != "generate_report" && t.owners.iter().any(|m| state.module_active(*m)))
        .map(|t| function_def(t.name, t.description, (t.schema)()))
        .collect();

    if week_active(state) {
        out.push(function_def(
            "get_week",
            "The owner's week: overdue tasks and each day's open tasks and calendar events. offset 0 is this week, 1 next week.",
            json!({
                "type": "object",
                "properties": {
                    "offset": { "type": "integer", "minimum": -8, "maximum": 8 }
                },
                "required": [],
                "additionalProperties": false
            }),
        ));
    }
    if reschedule_active(state) {
        out.push(function_def(
            "reschedule_task",
            "Propose moving a task to another due date. Use source and id from get_week. Jira is read-only. Requires the owner's approval.",
            json!({
                "type": "object",
                "properties": {
                    "source": { "type": "string", "enum": ["linear", "google-tasks", "local-tasks"] },
                    "id": { "type": "string", "minLength": 1, "maxLength": MAX_TASK_ID_CHARS },
                    "dueDate": { "type": "string", "description": "New due date, YYYY-MM-DD (Asia/Dhaka)." }
                },
                "required": ["source", "id", "dueDate"],
                "additionalProperties": false
            }),
        ));
    }

    out.push(function_def(
        "list_attention",
        "List the ranked items that need the owner's attention (at most 50).",
        json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": false
        }),
    ));
    out.push(function_def(
        "list_reminders",
        "List pending (not yet completed) reminders, soonest first.",
        json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": false
        }),
    ));
    out.push(function_def(
        "set_reminder",
        "Create a reminder for the owner. text is 1 to 300 characters. dueAt is an RFC 3339 timestamp with a timezone offset, in the future and at most 2 years ahead.",
        json!({
            "type": "object",
            "properties": {
                "text": { "type": "string", "minLength": 1, "maxLength": MAX_REMINDER_CHARS },
                "dueAt": {
                    "type": "string",
                    "description": "RFC 3339 timestamp with offset (e.g. 2026-12-31T10:00:00+06:00)."
                }
            },
            "required": ["text", "dueAt"],
            "additionalProperties": false
        }),
    ));
    out.push(function_def(
        "propose_memory",
        "Propose a short fact or preference to remember about the owner. Requires the owner's approval before it is saved.",
        json!({
            "type": "object",
            "properties": {
                "text": { "type": "string" }
            },
            "required": ["text"],
            "additionalProperties": false
        }),
    ));
    out.push(function_def(
        "list_projects",
        "List the projects the owner allowed the assistant to open (id and name only).",
        json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": false
        }),
    ));
    out.push(function_def(
        "list_coding_sessions",
        "List recent coding sessions started by the assistant (project, tool, status, start time, current branch, and number of changed files).",
        json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": false
        }),
    ));
    out.push(function_def(
        "start_coding_session",
        "Propose starting an interactive coding session in an allowlisted project folder (tool: \"claude\" or \"antigravity\", prompt: 1 to 4,000 characters, no control characters except line breaks, must not start with \"-\"). Requires the owner's approval before anything starts.",
        json!({
            "type": "object",
            "properties": {
                "projectId": { "type": "integer", "minimum": 1 },
                "tool": { "type": "string", "enum": ["claude", "antigravity"] },
                "prompt": { "type": "string", "minLength": 1, "maxLength": sessions::MAX_PROMPT_CHARS }
            },
            "required": ["projectId", "tool", "prompt"],
            "additionalProperties": false
        }),
    ));
    out.push(function_def(
        "open_pull_request",
        "Propose pushing the current branch by exact HEAD commit and opening a GitHub pull request or GitLab merge request. Never pushes to a default or protected branch, and never force-pushes. title is 1 to 200 characters on one line; body is up to 20,000 characters; base defaults to the remote's default branch. Requires the owner's approval before anything is pushed or created.",
        json!({
            "type": "object",
            "properties": {
                "projectId": { "type": "integer", "minimum": 1 },
                "title": { "type": "string", "minLength": 1, "maxLength": pull_request::MAX_TITLE_CHARS },
                "body": { "type": "string", "maxLength": pull_request::MAX_BODY_CHARS },
                "base": { "type": "string", "minLength": 1 },
                "draft": { "type": "boolean" }
            },
            "required": ["projectId", "title", "body"],
            "additionalProperties": false
        }),
    ));

    if state.module_active(ModuleId::GoogleCalendar) && calendar_write {
        out.push(function_def(
            "list_calendars",
            "List selected Google Calendars that allow creating events (accountId, email, calendarId, name).",
            json!({
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false
            }),
        ));
        out.push(function_def(
            "create_calendar_event",
            "Propose creating a Google Calendar event. Requires the owner's approval before anything is sent. For timed events, start and end are RFC 3339 timestamps with offsets. For all-day events, start and end are YYYY-MM-DD dates with an exclusive end date.",
            json!({
                "type": "object",
                "properties": {
                    "accountId": { "type": "string" },
                    "calendarId": { "type": "string" },
                    "title": { "type": "string", "minLength": 1, "maxLength": MAX_EVENT_TITLE_CHARS },
                    "start": { "type": "string" },
                    "end": { "type": "string" },
                    "allDay": { "type": "boolean" },
                    "location": { "type": "string", "maxLength": MAX_EVENT_LOCATION_CHARS },
                    "description": { "type": "string", "maxLength": MAX_EVENT_DESC_CHARS },
                    "attendees": {
                        "type": "array",
                        "maxItems": MAX_EVENT_ATTENDEES,
                        "items": { "type": "string", "format": "email" }
                    },
                    "meet": { "type": "boolean", "description": "Attach a new Google Meet link." }
                },
                "required": ["accountId", "calendarId", "title", "start", "end", "allDay"],
                "additionalProperties": false
            }),
        ));
    }

    out
}

fn jira_tool_definitions() -> Vec<Value> {
    vec![
        function_def(
            "list_jira_transitions",
            "List available status transitions for a cached Jira ticket (id, name, toStatus).",
            json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Jira ticket key (e.g. PROJ-123)." }
                },
                "required": ["key"],
                "additionalProperties": false
            }),
        ),
        function_def(
            "add_jira_comment",
            "Propose adding a plain-text comment (1 to 5,000 characters) to a cached Jira ticket. Requires the owner's approval before anything is sent.",
            json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Jira ticket key (e.g. PROJ-123)." },
                    "text": { "type": "string", "minLength": 1, "maxLength": MAX_JIRA_COMMENT_CHARS }
                },
                "required": ["key", "text"],
                "additionalProperties": false
            }),
        ),
        function_def(
            "move_jira_issue",
            "Propose moving a cached Jira ticket to a new status using a transition from list_jira_transitions. Requires the owner's approval before anything is sent.",
            json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "Jira ticket key (e.g. PROJ-123)." },
                    "transitionId": { "type": "string" },
                    "toStatus": { "type": "string" }
                },
                "required": ["key", "transitionId", "toStatus"],
                "additionalProperties": false
            }),
        ),
    ]
}

pub async fn definitions(state: &AppState) -> Vec<Value> {
    let calendar_write = engine::load_settings(&state.pool)
        .await
        .is_ok_and(|s| s.calendar_write);
    let mut out = definitions_with(state, calendar_write);
    if crate::commands::jira::jira_connected(state).await {
        out.extend(jira_tool_definitions());
    }
    out
}

fn parse_arguments(raw: &str) -> Result<Value, String> {
    if raw.len() > MAX_ARGS_BYTES {
        return Err(INVALID_ARGS.to_string());
    }
    let value: Value = serde_json::from_str(raw).map_err(|_| INVALID_ARGS.to_string())?;
    if !value.is_object() {
        return Err(INVALID_ARGS.to_string());
    }
    Ok(value)
}

fn cut_result(mut text: String) -> String {
    if let Some((cut, _)) = text.char_indices().nth(MAX_RESULT_CHARS) {
        text.truncate(cut);
        text.push_str("\n[cut]");
    }
    text
}

pub fn check_reminder(
    text: &str,
    due_raw: &str,
    now: OffsetDateTime,
) -> Result<(String, String), String> {
    let text = text.trim();
    let len = text.chars().count();
    if len == 0 || len > MAX_REMINDER_CHARS {
        return Err("Reminder text must be 1 to 300 characters.".to_string());
    }
    let due = OffsetDateTime::parse(due_raw, &Rfc3339)
        .map_err(|_| "dueAt must be an RFC 3339 timestamp with a timezone offset.".to_string())?;
    if due <= now {
        return Err("dueAt must be in the future.".to_string());
    }
    if due > now + Duration::days(MAX_REMINDER_DAYS) {
        return Err("dueAt must be at most 2 years ahead.".to_string());
    }
    Ok((text.to_string(), calendar::format_instant(due)))
}

fn validate_reminder(args: &Value, now: OffsetDateTime) -> Result<(String, String), String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "text" | "dueAt") {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }
    let text = obj
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    let due_raw = obj
        .get("dueAt")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    check_reminder(text, due_raw, now)
}

fn is_valid_email(s: &str) -> bool {
    if s.is_empty() || s.len() > 254 {
        return false;
    }
    if s.chars().any(|c| {
        c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | ',' | ';' | '"' | '\\' | ':')
    }) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if domain.contains('@')
        || local.is_empty()
        || local.len() > 64
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
    {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for label in &labels {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return false;
        }
    }
    let tld = labels[labels.len() - 1];
    tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic())
}

fn parse_day(s: &str) -> Option<Date> {
    (s.len() == 10)
        .then(|| Date::parse(s, &Iso8601::DATE).ok())
        .flatten()
}

pub(crate) fn validate_reschedule(
    args: &Value,
    now: OffsetDateTime,
) -> Result<(String, String, Date), String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    if obj.len() != 3 {
        return Err(INVALID_ARGS.to_string());
    }
    for key in obj.keys() {
        if !matches!(key.as_str(), "source" | "id" | "dueDate") {
            return Err(INVALID_ARGS.to_string());
        }
    }
    let source = obj
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    if reschedule_source_module(source).is_none() {
        return Err(INVALID_ARGS.to_string());
    }
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    let id_len = id.chars().count();
    if id_len == 0 || id_len > MAX_TASK_ID_CHARS {
        return Err(INVALID_ARGS.to_string());
    }
    let due_raw = obj
        .get("dueDate")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    let day = parse_day(due_raw).ok_or_else(|| "dueDate must be a YYYY-MM-DD date.".to_string())?;
    let today = now.to_offset(approvals::dhaka_offset()).date();
    if day < today {
        return Err(PAST_DATE_MSG.to_string());
    }
    Ok((source.to_string(), id.to_string(), day))
}

pub(crate) fn validate_create_calendar_event(
    args: &Value,
    now: OffsetDateTime,
) -> Result<ValidatedCalendarEvent, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "accountId"
                | "calendarId"
                | "title"
                | "start"
                | "end"
                | "allDay"
                | "location"
                | "description"
                | "attendees"
                | "meet"
        ) {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }

    let account_id = obj
        .get("accountId")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    if !google::valid_account_id(account_id) {
        return Err("Invalid accountId.".to_string());
    }

    let calendar_id = obj
        .get("calendarId")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    if calendar_id.is_empty() {
        return Err("calendarId is required.".to_string());
    }

    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    let title_len = title.chars().count();
    if title_len == 0 || title_len > MAX_EVENT_TITLE_CHARS {
        return Err("Event title must be 1 to 200 characters.".to_string());
    }

    let all_day = obj
        .get("allDay")
        .and_then(Value::as_bool)
        .ok_or_else(|| INVALID_ARGS.to_string())?;

    let start_raw = obj
        .get("start")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    let end_raw = obj
        .get("end")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS.to_string())?;

    let (start, end) = if all_day {
        let s =
            parse_day(start_raw).ok_or_else(|| "start must be a YYYY-MM-DD date.".to_string())?;
        let e = parse_day(end_raw).ok_or_else(|| "end must be a YYYY-MM-DD date.".to_string())?;
        if e <= s {
            return Err("end must be after start.".to_string());
        }
        if e - s > Duration::days(MAX_EVENT_DAYS) {
            return Err("Event cannot be longer than 14 days.".to_string());
        }
        let today = now.to_offset(approvals::dhaka_offset()).date();
        if s <= today {
            return Err("start must be in the future.".to_string());
        }
        if s > today + Duration::days(MAX_EVENT_AHEAD_DAYS) {
            return Err("start must be within 2 years.".to_string());
        }
        (s.to_string(), e.to_string())
    } else {
        let s = OffsetDateTime::parse(start_raw, &Rfc3339).map_err(|_| {
            "start must be an RFC 3339 timestamp with a timezone offset.".to_string()
        })?;
        let e = OffsetDateTime::parse(end_raw, &Rfc3339)
            .map_err(|_| "end must be an RFC 3339 timestamp with a timezone offset.".to_string())?;
        if e <= s {
            return Err("end must be after start.".to_string());
        }
        if e - s > Duration::days(MAX_EVENT_DAYS) {
            return Err("Event cannot be longer than 14 days.".to_string());
        }
        if s <= now {
            return Err("start must be in the future.".to_string());
        }
        if s > now + Duration::days(MAX_EVENT_AHEAD_DAYS) {
            return Err("start must be within 2 years.".to_string());
        }
        (calendar::format_instant(s), calendar::format_instant(e))
    };

    let location = match obj.get("location") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let raw = v.as_str().ok_or_else(|| INVALID_ARGS.to_string())?;
            if raw.chars().count() > MAX_EVENT_LOCATION_CHARS {
                return Err("Location must be at most 300 characters.".to_string());
            }
            let s = raw.trim();
            (!s.is_empty()).then(|| s.to_string())
        }
    };

    let description = match obj.get("description") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let raw = v.as_str().ok_or_else(|| INVALID_ARGS.to_string())?;
            if raw.chars().count() > MAX_EVENT_DESC_CHARS {
                return Err("Description must be at most 5,000 characters.".to_string());
            }
            let trimmed = raw.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
    };

    let attendees = match obj.get("attendees") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => {
            let list = v.as_array().ok_or_else(|| INVALID_ARGS.to_string())?;
            if list.len() > MAX_EVENT_ATTENDEES {
                return Err("At most 20 attendees are allowed.".to_string());
            }
            let mut out: Vec<String> = Vec::with_capacity(list.len());
            for item in list {
                let email = item
                    .as_str()
                    .map(str::trim)
                    .ok_or_else(|| INVALID_ARGS.to_string())?;
                if !is_valid_email(email) {
                    return Err("Each attendee must be a valid email address.".to_string());
                }
                if !out
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(email))
                {
                    out.push(email.to_string());
                }
            }
            out
        }
    };

    let meet = match obj.get("meet") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or_else(|| INVALID_ARGS.to_string())?,
    };

    Ok(ValidatedCalendarEvent {
        account_id: account_id.to_string(),
        calendar_id: calendar_id.to_string(),
        title: title.to_string(),
        start,
        end,
        all_day,
        location,
        description,
        attendees,
        meet,
    })
}

pub(crate) fn validate_jira_key(args: &Value) -> Result<String, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    for key in obj.keys() {
        if key != "key" {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }
    parse_jira_key(obj)
}

fn parse_jira_key(obj: &serde_json::Map<String, Value>) -> Result<String, String> {
    let key = obj
        .get("key")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_uppercase())
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    if !jira::issues::valid_issue_key(&key) {
        return Err("Invalid Jira ticket key.".to_string());
    }
    Ok(key)
}

pub(crate) fn validate_jira_comment(args: &Value) -> Result<(String, String), String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "key" | "text") {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }
    let key = parse_jira_key(obj)?;
    let text = obj
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    let len = text.chars().count();
    if len == 0 || len > MAX_JIRA_COMMENT_CHARS {
        return Err("Comment text must be 1 to 5,000 characters.".to_string());
    }
    Ok((key, text.to_string()))
}

pub(crate) fn validate_move_jira_issue(args: &Value) -> Result<ValidatedJiraMove, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "key" | "transitionId" | "toStatus") {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }
    let key = parse_jira_key(obj)?;
    let transition_id = obj
        .get("transitionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    if !jira::issues::valid_transition_id(transition_id) {
        return Err("Invalid transitionId.".to_string());
    }
    let to_status = obj
        .get("toStatus")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| INVALID_ARGS.to_string())?;
    let status_len = to_status.chars().count();
    if status_len == 0 || status_len > MAX_JIRA_STATUS_CHARS {
        return Err("toStatus is required.".to_string());
    }
    Ok(ValidatedJiraMove {
        key,
        transition_id: transition_id.to_string(),
        to_status: to_status.to_string(),
    })
}

pub(crate) async fn list_jira_transitions_inner<F, Fut>(
    pool: &SqlitePool,
    args: &Value,
    jira_enabled: bool,
    fetch: F,
) -> Result<String, String>
where
    F: FnOnce(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
{
    if !jira_enabled {
        return Err(UNKNOWN_TOOL.to_string());
    }
    let key = validate_jira_key(args)?;
    jdb::cached_ticket_for_key(pool, &key)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| approvals::JIRA_UNKNOWN_KEY_MSG.to_string())?;
    let raw = fetch(JiraRequest::get(format!(
        "/rest/api/3/issue/{key}/transitions"
    )))
    .await
    .map_err(approvals::map_jira_get_err)?;
    let transitions = jira::issues::parse_transitions(&raw).map_err(approvals::map_jira_get_err)?;
    serde_json::to_string(&transitions).map_err(|_| "Internal error.".to_string())
}

pub(crate) async fn list_writable_calendars(pool: &SqlitePool) -> Result<String, String> {
    let rows = google_db::list_calendars(pool)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    let out: Vec<Value> = rows
        .into_iter()
        .filter(|c| c.selected && matches!(c.access_role.as_deref(), Some("owner" | "writer")))
        .map(|c| {
            json!({
                "accountId": c.account_id,
                "email": c.account_email,
                "calendarId": c.id,
                "name": c.name,
            })
        })
        .collect();
    serde_json::to_string(&out).map_err(|_| "Internal error.".to_string())
}

pub(crate) async fn list_projects_inner(pool: &SqlitePool, args: &Value) -> Result<String, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    if !obj.is_empty() {
        return Err(INVALID_ARGS.to_string());
    }
    let rows = projects::list_refs(pool)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    serde_json::to_string(&rows).map_err(|_| "Internal error.".to_string())
}

pub(crate) async fn list_coding_sessions_inner(
    pool: &SqlitePool,
    args: &Value,
) -> Result<String, String> {
    let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
    if !obj.is_empty() {
        return Err(INVALID_ARGS.to_string());
    }
    let rows = sessions::list_sessions(pool).await?;
    serde_json::to_string(&rows).map_err(|_| "Internal error.".to_string())
}

pub async fn call(app: &AppHandle, name: &str, arguments: &str) -> Result<Outcome, String> {
    let args = parse_arguments(arguments)?;
    let state = app.state::<AppState>();
    let now = OffsetDateTime::now_utc();
    let now_str = calendar::format_instant(now);

    match name {
        "get_week" => {
            if !week_active(&state) {
                return Err(UNKNOWN_TOOL.to_string());
            }
            let json = week::week_json(&state, &args, now).await?;
            Ok(Outcome::Result(cut_result(json)))
        }
        "reschedule_task" => {
            if !reschedule_active(&state) {
                return Err(UNKNOWN_TOOL.to_string());
            }
            let (source, _id, _day) = validate_reschedule(&args, now)?;
            let Some(module) = reschedule_source_module(&source) else {
                return Err(INVALID_ARGS.to_string());
            };
            if !state.module_active(module) {
                return Err(approvals::MODULE_OFF_MSG.to_string());
            }
            let (_approval_id, summary) =
                approvals::propose(&state.pool, name, &args, &now_str).await?;
            let _ = app.emit(approvals::APPROVALS_CHANGED_EVENT, ());
            Ok(Outcome::Waiting { summary })
        }
        "list_attention" => {
            let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
            if !obj.is_empty() {
                return Err(INVALID_ARGS.to_string());
            }
            let ranked = triage::current_ranked(&state, now).await?;
            let entries: Vec<Value> = ranked
                .into_iter()
                .take(MAX_ATTENTION_ITEMS)
                .map(|r| {
                    json!({
                        "key": r.item.key,
                        "source": r.item.source,
                        "context": r.item.context,
                        "title": r.item.title,
                        "detail": r.item.detail,
                        "priority": r.priority,
                        "reason": r.reason,
                    })
                })
                .collect();
            let json =
                serde_json::to_string(&entries).map_err(|_| "Internal error.".to_string())?;
            Ok(Outcome::Result(cut_result(json)))
        }
        "list_reminders" => {
            let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
            if !obj.is_empty() {
                return Err(INVALID_ARGS.to_string());
            }
            let rows = store::list_reminders(&state.pool)
                .await
                .map_err(|_| "Internal error.".to_string())?;
            let json = serde_json::to_string(&rows).map_err(|_| "Internal error.".to_string())?;
            Ok(Outcome::Result(cut_result(json)))
        }
        "list_projects" => {
            let json = list_projects_inner(&state.pool, &args).await?;
            Ok(Outcome::Result(cut_result(json)))
        }
        "list_coding_sessions" => {
            let json = list_coding_sessions_inner(&state.pool, &args).await?;
            Ok(Outcome::Result(cut_result(json)))
        }
        "start_coding_session" => {
            let (_approval_id, summary) =
                approvals::propose(&state.pool, name, &args, &now_str).await?;
            let _ = app.emit(approvals::APPROVALS_CHANGED_EVENT, ());
            Ok(Outcome::Waiting { summary })
        }
        "open_pull_request" => {
            let payload = pull_request::prepare_payload(&state.pool, &args).await?;
            let payload_val =
                serde_json::to_value(&payload).map_err(|_| "Internal error.".to_string())?;
            let (_approval_id, summary) =
                approvals::propose(&state.pool, name, &payload_val, &now_str).await?;
            let _ = app.emit(approvals::APPROVALS_CHANGED_EVENT, ());
            Ok(Outcome::Waiting { summary })
        }
        "set_reminder" => {
            let (text, due_utc) = validate_reminder(&args, now)?;
            let id = store::add_reminder(&state.pool, &text, &due_utc, &now_str)
                .await
                .map_err(|_| "Internal error.".to_string())?;
            Ok(Outcome::Result(cut_result(
                json!({ "id": id, "text": text, "dueAt": due_utc }).to_string(),
            )))
        }
        "propose_memory" => {
            let (_approval_id, summary) =
                approvals::propose(&state.pool, name, &args, &now_str).await?;
            let _ = app.emit(approvals::APPROVALS_CHANGED_EVENT, ());
            Ok(Outcome::Waiting { summary })
        }
        "list_calendars" => {
            if !state.module_active(ModuleId::GoogleCalendar) {
                return Err(UNKNOWN_TOOL.to_string());
            }
            let calendar_write = engine::load_settings(&state.pool)
                .await
                .is_ok_and(|s| s.calendar_write);
            if !calendar_write {
                return Err(UNKNOWN_TOOL.to_string());
            }
            let obj = args.as_object().ok_or_else(|| INVALID_ARGS.to_string())?;
            if !obj.is_empty() {
                return Err(INVALID_ARGS.to_string());
            }
            let json = list_writable_calendars(&state.pool).await?;
            Ok(Outcome::Result(cut_result(json)))
        }
        "create_calendar_event" => {
            if !state.module_active(ModuleId::GoogleCalendar) {
                return Err(UNKNOWN_TOOL.to_string());
            }
            let calendar_write = engine::load_settings(&state.pool)
                .await
                .is_ok_and(|s| s.calendar_write);
            if !calendar_write {
                return Err(UNKNOWN_TOOL.to_string());
            }
            let (_approval_id, summary) =
                approvals::propose(&state.pool, name, &args, &now_str).await?;
            let _ = app.emit(approvals::APPROVALS_CHANGED_EVENT, ());
            Ok(Outcome::Waiting { summary })
        }
        "list_jira_transitions" => {
            if !crate::commands::jira::jira_connected(&state).await {
                return Err(UNKNOWN_TOOL.to_string());
            }
            let conn =
                crate::commands::jira::load_conn(state.jira.credentials.clone(), &state.pool)
                    .await
                    .map_err(|_| UNKNOWN_TOOL.to_string())?;
            let client = state.jira.client.clone();
            let app_call = app.clone();
            let json = list_jira_transitions_inner(&state.pool, &args, true, |req| async move {
                let res = client.call(&conn, req).await;
                if let Err(JiraError::RateLimited(secs)) = &res {
                    crate::commands::jira::arm_rate_limit(
                        *secs,
                        &app_call.state::<AppState>().jira.rate_limited_until,
                    );
                }
                res
            })
            .await?;
            Ok(Outcome::Result(cut_result(json)))
        }
        "add_jira_comment" | "move_jira_issue" => {
            if !crate::commands::jira::jira_connected(&state).await {
                return Err(UNKNOWN_TOOL.to_string());
            }
            let (_approval_id, summary) =
                approvals::propose(&state.pool, name, &args, &now_str).await?;
            let _ = app.emit(approvals::APPROVALS_CHANGED_EVENT, ());
            Ok(Outcome::Waiting { summary })
        }
        "generate_report" => Err(UNKNOWN_TOOL.to_string()),
        _ => {
            let tool = mcp::tools::find(&state, name).ok_or_else(|| UNKNOWN_TOOL.to_string())?;
            match tool.gate {
                Gate::Read | Gate::Chat | Gate::Mail => {
                    let text = mcp::tools::execute(app, name, args).await?;
                    Ok(Outcome::Result(cut_result(text)))
                }
                Gate::Write => {
                    let (_approval_id, summary) =
                        approvals::propose(&state.pool, name, &args, &now_str).await?;
                    let _ = app.emit(approvals::APPROVALS_CHANGED_EVENT, ());
                    Ok(Outcome::Waiting { summary })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_state;
    use crate::modules::ModuleId;

    #[test]
    fn parse_arguments_requires_object_within_64kb() {
        assert_eq!(parse_arguments("{}").unwrap(), json!({}));
        assert_eq!(parse_arguments("[]").unwrap_err(), INVALID_ARGS);
        assert_eq!(parse_arguments("\"hi\"").unwrap_err(), INVALID_ARGS);
        assert_eq!(parse_arguments("42").unwrap_err(), INVALID_ARGS);
        assert_eq!(parse_arguments("null").unwrap_err(), INVALID_ARGS);
        assert_eq!(parse_arguments("").unwrap_err(), INVALID_ARGS);
        assert_eq!(parse_arguments("{bad").unwrap_err(), INVALID_ARGS);

        let big = format!(r#"{{"x":"{}"}}"#, "a".repeat(MAX_ARGS_BYTES));
        assert_eq!(parse_arguments(&big).unwrap_err(), INVALID_ARGS);
    }

    #[test]
    fn cut_result_cuts_on_char_boundary_with_note() {
        assert_eq!(cut_result("short".into()), "short");
        let long = "é".repeat(MAX_RESULT_CHARS + 10);
        let cut = cut_result(long);
        assert!(cut.ends_with("\n[cut]"));
        let body = cut.strip_suffix("\n[cut]").unwrap();
        assert_eq!(body.chars().count(), MAX_RESULT_CHARS);
    }

    #[test]
    fn reminder_validation_enforces_text_offset_future_and_two_year_limits() {
        let now = calendar::parse_instant("2026-12-30T10:00:00Z").unwrap();

        let (text, due_utc) = validate_reminder(
            &json!({ "text": "  Call Sam  ", "dueAt": "2026-12-30T17:00:00+06:00" }),
            now,
        )
        .unwrap();
        assert_eq!(text, "Call Sam");
        assert_eq!(due_utc, "2026-12-30T11:00:00Z");

        assert!(
            validate_reminder(&json!({ "text": "", "dueAt": "2026-12-30T11:00:00Z" }), now)
                .is_err()
        );
        assert!(validate_reminder(
            &json!({ "text": "   ", "dueAt": "2026-12-30T11:00:00Z" }),
            now
        )
        .is_err());
        assert!(validate_reminder(
            &json!({ "text": "a".repeat(301), "dueAt": "2026-12-30T11:00:00Z" }),
            now
        )
        .is_err());
        assert!(validate_reminder(
            &json!({ "text": "a".repeat(300), "dueAt": "2026-12-30T11:00:00Z" }),
            now
        )
        .is_ok());

        // Missing timezone offset.
        assert!(validate_reminder(
            &json!({ "text": "Ping", "dueAt": "2026-12-30T12:00:00" }),
            now
        )
        .is_err());
        // Now or in the past.
        assert!(validate_reminder(
            &json!({ "text": "Ping", "dueAt": "2026-12-30T10:00:00Z" }),
            now
        )
        .is_err());
        assert!(validate_reminder(
            &json!({ "text": "Ping", "dueAt": "2026-12-30T09:59:59Z" }),
            now
        )
        .is_err());
        // More than 2 years ahead.
        assert!(validate_reminder(
            &json!({ "text": "Ping", "dueAt": "2028-12-30T10:00:00Z" }),
            now
        )
        .is_err());
        // Exactly 2 * 365 days ahead is allowed.
        assert!(validate_reminder(
            &json!({ "text": "Ping", "dueAt": "2028-12-29T10:00:00Z" }),
            now
        )
        .is_ok());
        // Unknown field.
        assert!(validate_reminder(
            &json!({ "text": "Ping", "dueAt": "2026-12-30T11:00:00Z", "extra": 1 }),
            now
        )
        .is_err());
    }

    #[tokio::test]
    async fn definitions_include_all_gates_skip_generate_report_and_add_assistant_tools() {
        let (_d, state) = test_state(&[
            ModuleId::LocalTasks,
            ModuleId::Reports,
            ModuleId::GoogleChat,
            ModuleId::Gmail,
        ])
        .await;
        let defs = definitions(&state).await;
        let names: Vec<&str> = defs
            .iter()
            .map(|d| d["function"]["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"list_local_tasks"));
        assert!(names.contains(&"delete_local_task"));
        assert!(names.contains(&"list_chat_mentions"));
        assert!(names.contains(&"list_mail"));
        assert!(names.contains(&"get_report"));
        assert!(!names.contains(&"generate_report"));
        assert!(names.contains(&"list_attention"));
        assert!(names.contains(&"list_reminders"));
        assert!(names.contains(&"set_reminder"));
        assert!(names.contains(&"propose_memory"));
        assert!(names.contains(&"list_projects"));
        assert!(names.contains(&"list_coding_sessions"));
        assert!(names.contains(&"start_coding_session"));
        assert!(names.contains(&"open_pull_request"));
        assert!(mcp::tools::TOOLS.iter().all(|t| !matches!(
            t.name,
            "start_coding_session" | "list_coding_sessions" | "open_pull_request"
        )));
        assert!(!names.contains(&"list_calendars"));
        assert!(!names.contains(&"create_calendar_event"));
        assert!(!names.contains(&"list_jira_tickets"));
    }

    #[tokio::test]
    async fn list_projects_returns_only_id_and_name_and_rejects_arguments() {
        let (_d, state) = test_state(&[ModuleId::Llm]).await;
        sqlx::query(
            "INSERT INTO assistant_projects (name, path, created_at)
             VALUES ('demo', '/secret/path/to/demo', '2026-12-30T09:00:00Z')",
        )
        .execute(&state.pool)
        .await
        .unwrap();

        let err = list_projects_inner(&state.pool, &json!({ "path": "/etc" }))
            .await
            .unwrap_err();
        assert_eq!(err, INVALID_ARGS);

        let raw = list_projects_inner(&state.pool, &json!({})).await.unwrap();
        assert!(!raw.contains("/secret/path/to/demo"));
        assert!(!raw.contains("path"));
        assert!(!raw.contains("createdAt"));

        let parsed: Value = serde_json::from_str(&raw).unwrap();
        let items = parsed.as_array().unwrap();
        assert_eq!(items.len(), 1);
        let obj = items[0].as_object().unwrap();
        assert_eq!(obj.len(), 2);
        assert!(obj["id"].is_i64());
        assert_eq!(obj["name"], json!("demo"));
    }

    #[tokio::test]
    async fn list_coding_sessions_rejects_args_and_hides_path_and_pid() {
        let (_d, state) = test_state(&[ModuleId::Llm]).await;
        sqlx::query(
            "INSERT INTO assistant_projects (id, name, path, created_at)
             VALUES (1, 'demo', '/secret/path/to/demo', '2026-12-30T09:00:00Z')",
        )
        .execute(&state.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_sessions (project_id, project_name, tool, prompt, pid, status, started_at)
             VALUES (1, 'demo', 'claude', 'secret prompt text', 99999, 'running', '2026-12-30T10:00:00Z')",
        )
        .execute(&state.pool)
        .await
        .unwrap();

        let err = list_coding_sessions_inner(&state.pool, &json!({ "projectId": 1 }))
            .await
            .unwrap_err();
        assert_eq!(err, INVALID_ARGS);

        let raw = list_coding_sessions_inner(&state.pool, &json!({}))
            .await
            .unwrap();
        assert!(!raw.contains("/secret/path/to/demo"));
        assert!(!raw.contains("99999"));
        assert!(!raw.contains("secret prompt text"));

        let parsed: Value = serde_json::from_str(&raw).unwrap();
        let obj = parsed.as_array().unwrap()[0].as_object().unwrap();
        assert_eq!(obj["projectName"], json!("demo"));
        assert_eq!(obj["tool"], json!("claude"));
        assert_eq!(obj["status"], json!("running"));
        assert!(!obj.contains_key("path"));
        assert!(!obj.contains_key("pid"));
        assert!(!obj.contains_key("prompt"));
    }

    #[tokio::test]
    async fn definitions_offer_create_calendar_event_only_with_module_and_setting() {
        let tool_names = |defs: Vec<Value>| -> Vec<String> {
            defs.into_iter()
                .map(|d| d["function"]["name"].as_str().unwrap().to_string())
                .collect()
        };

        // Module off, setting on.
        let (_d1, s_off) = test_state(&[ModuleId::Llm]).await;
        engine::save_settings(
            &s_off.pool,
            &engine::Settings {
                calendar_write: true,
                ..engine::Settings::default()
            },
        )
        .await
        .unwrap();
        let names = tool_names(definitions(&s_off).await);
        assert!(!names.contains(&"list_calendars".to_string()));
        assert!(!names.contains(&"create_calendar_event".to_string()));

        // Module on, setting off.
        let (_d2, s_cal) = test_state(&[ModuleId::Llm, ModuleId::GoogleCalendar]).await;
        let names = tool_names(definitions(&s_cal).await);
        assert!(!names.contains(&"list_calendars".to_string()));
        assert!(!names.contains(&"create_calendar_event".to_string()));

        // Both on.
        engine::save_settings(
            &s_cal.pool,
            &engine::Settings {
                calendar_write: true,
                ..engine::Settings::default()
            },
        )
        .await
        .unwrap();
        let names = tool_names(definitions(&s_cal).await);
        assert!(names.contains(&"list_calendars".to_string()));
        assert!(names.contains(&"create_calendar_event".to_string()));

        // MCP server never gets either tool.
        assert!(mcp::tools::TOOLS
            .iter()
            .all(|t| t.name != "create_calendar_event" && t.name != "list_calendars"));
    }

    #[test]
    fn create_calendar_event_validation_checks_every_limit() {
        // 2026-12-30 16:00 Asia/Dhaka = 10:00 UTC.
        let now = calendar::parse_instant("2026-12-30T10:00:00Z").unwrap();
        let base = |over: Value| {
            let mut v = json!({
                "accountId": "acct1",
                "calendarId": "primary",
                "title": "Design review",
                "start": "2026-12-31T10:00:00+06:00",
                "end": "2026-12-31T11:00:00+06:00",
                "allDay": false,
            });
            if let Some(patch) = over.as_object() {
                for (k, val) in patch {
                    v.as_object_mut().unwrap().insert(k.clone(), val.clone());
                }
            }
            v
        };

        // Valid minimal timed event.
        let ok = validate_create_calendar_event(&base(json!({})), now).unwrap();
        assert_eq!(ok.start, "2026-12-31T04:00:00Z");
        assert_eq!(ok.end, "2026-12-31T05:00:00Z");
        assert!(!ok.meet);
        assert!(ok.attendees.is_empty());

        // Title: 0, whitespace, 201 rejected; 200 accepted.
        assert!(validate_create_calendar_event(&base(json!({ "title": "" })), now).is_err());
        assert!(validate_create_calendar_event(&base(json!({ "title": "   " })), now).is_err());
        assert!(
            validate_create_calendar_event(&base(json!({ "title": "x".repeat(201) })), now)
                .is_err()
        );
        assert!(
            validate_create_calendar_event(&base(json!({ "title": "x".repeat(200) })), now).is_ok()
        );

        // End after start.
        assert!(validate_create_calendar_event(
            &base(json!({
                "start": "2026-12-31T11:00:00+06:00",
                "end": "2026-12-31T11:00:00+06:00",
            })),
            now
        )
        .is_err());
        assert!(validate_create_calendar_event(
            &base(json!({
                "start": "2026-12-31T12:00:00+06:00",
                "end": "2026-12-31T11:00:00+06:00",
            })),
            now
        )
        .is_err());

        // Duration <= 14 days.
        assert!(validate_create_calendar_event(
            &base(json!({
                "start": "2026-12-31T10:00:00Z",
                "end": "2027-01-14T10:00:00Z",
            })),
            now
        )
        .is_ok());
        assert!(validate_create_calendar_event(
            &base(json!({
                "start": "2026-12-31T10:00:00Z",
                "end": "2027-01-14T10:00:01Z",
            })),
            now
        )
        .is_err());

        // Start in future and within 2 years.
        assert!(validate_create_calendar_event(
            &base(json!({
                "start": "2026-12-30T10:00:00Z",
                "end": "2026-12-30T11:00:00Z",
            })),
            now
        )
        .is_err());
        assert!(validate_create_calendar_event(
            &base(json!({
                "start": "2028-12-29T10:00:00Z",
                "end": "2028-12-29T11:00:00Z",
            })),
            now
        )
        .is_ok());
        assert!(validate_create_calendar_event(
            &base(json!({
                "start": "2028-12-29T10:00:01Z",
                "end": "2028-12-29T11:00:00Z",
            })),
            now
        )
        .is_err());

        // All-day bounds: end > start, <= 14 days, strictly future date, within 2 years.
        let ad = |s: &str, e: &str| {
            base(json!({
                "allDay": true,
                "start": s,
                "end": e,
            }))
        };
        assert!(validate_create_calendar_event(&ad("2026-12-31", "2027-01-01"), now).is_ok());
        assert!(validate_create_calendar_event(&ad("2026-12-31", "2027-01-14"), now).is_ok());
        assert!(validate_create_calendar_event(&ad("2026-12-31", "2027-01-15"), now).is_err());
        assert!(validate_create_calendar_event(&ad("2026-12-30", "2026-12-31"), now).is_err());
        assert!(validate_create_calendar_event(&ad("2026-12-31", "2026-12-31"), now).is_err());
        assert!(validate_create_calendar_event(&ad("2028-12-30", "2028-12-31"), now).is_err());

        // Attendees: 20 valid ok, 21 rejected, bad emails rejected, dedup preserves order.
        let twenty: Vec<String> = (0..20).map(|i| format!("u{i}@example.com")).collect();
        assert!(validate_create_calendar_event(&base(json!({ "attendees": twenty })), now).is_ok());
        let mut twenty_one = twenty;
        twenty_one.push("u20@example.com".into());
        assert!(
            validate_create_calendar_event(&base(json!({ "attendees": twenty_one })), now).is_err()
        );
        for bad in [
            "",
            "not-an-email",
            "a@localhost",
            "a@@example.com",
            "a@.example.com",
            "a@example.com.",
            "a@example..com",
            "A <a@example.com>",
            "a@example.c",
        ] {
            assert!(
                validate_create_calendar_event(&base(json!({ "attendees": [bad] })), now).is_err(),
                "expected bad email {bad:?} to be rejected"
            );
        }
        let dedup = validate_create_calendar_event(
            &base(json!({ "attendees": ["Alice@Example.com", "bob@example.com", "alice@example.com"] })),
            now,
        )
        .unwrap();
        assert_eq!(
            dedup.attendees,
            vec!["Alice@Example.com", "bob@example.com"]
        );

        // Description <= 5,000 chars.
        assert!(validate_create_calendar_event(
            &base(json!({ "description": "d".repeat(5_000) })),
            now
        )
        .is_ok());
        assert!(validate_create_calendar_event(
            &base(json!({ "description": "d".repeat(5_001) })),
            now
        )
        .is_err());

        // Location <= 300 chars.
        assert!(
            validate_create_calendar_event(&base(json!({ "location": "l".repeat(300) })), now)
                .is_ok()
        );
        assert_eq!(
            validate_create_calendar_event(&base(json!({ "location": "l".repeat(301) })), now)
                .unwrap_err(),
            "Location must be at most 300 characters."
        );

        // timezone is not accepted as an argument.
        assert!(
            validate_create_calendar_event(&base(json!({ "timezone": "Europe/Berlin" })), now)
                .is_err()
        );
        assert!(
            validate_create_calendar_event(&base(json!({ "timezone": "Asia/Dhaka" })), now)
                .is_err()
        );

        // Unknown field and bad accountId.
        assert!(validate_create_calendar_event(&base(json!({ "extra": 1 })), now).is_err());
        assert!(
            validate_create_calendar_event(&base(json!({ "accountId": "Bad/Id" })), now).is_err()
        );
    }

    #[tokio::test]
    async fn list_calendars_returns_only_selected_writable_calendars() {
        let (_d, state) = test_state(&[ModuleId::Llm, ModuleId::GoogleCalendar]).await;
        google_db::upsert_account(&state.pool, "a1", Some("alice@corp.example"), &[], "t")
            .await
            .unwrap();
        google_db::upsert_calendars(
            &state.pool,
            "a1",
            &[
                calendar::ParsedCalendar {
                    id: "owner-cal".into(),
                    name: "Work".into(),
                    color: None,
                    primary: true,
                    access_role: Some("owner".into()),
                },
                calendar::ParsedCalendar {
                    id: "writer-cal".into(),
                    name: "Team".into(),
                    color: None,
                    primary: false,
                    access_role: Some("writer".into()),
                },
                calendar::ParsedCalendar {
                    id: "reader-cal".into(),
                    name: "Holidays".into(),
                    color: None,
                    primary: false,
                    access_role: Some("reader".into()),
                },
                calendar::ParsedCalendar {
                    id: "unselected-writer".into(),
                    name: "Hidden".into(),
                    color: None,
                    primary: false,
                    access_role: Some("writer".into()),
                },
            ],
        )
        .await
        .unwrap();
        google_db::set_selected(
            &state.pool,
            "a1",
            &["owner-cal".into(), "writer-cal".into(), "reader-cal".into()],
        )
        .await
        .unwrap();

        let got: Value =
            serde_json::from_str(&list_writable_calendars(&state.pool).await.unwrap()).unwrap();
        assert_eq!(
            got,
            json!([
                {
                    "accountId": "a1",
                    "email": "alice@corp.example",
                    "calendarId": "owner-cal",
                    "name": "Work"
                },
                {
                    "accountId": "a1",
                    "email": "alice@corp.example",
                    "calendarId": "writer-cal",
                    "name": "Team"
                }
            ])
        );
    }

    async fn connect_jira(state: &AppState) {
        state
            .secret_store
            .set(crate::commands::jira::JIRA_TOKEN_ACCOUNT, "tok")
            .unwrap();
        crate::db::save_setting(&state.pool, jdb::SITE_KEY, "https://acme.atlassian.net")
            .await
            .unwrap();
        crate::db::save_setting(&state.pool, jdb::EMAIL_KEY, "ada@corp.example")
            .await
            .unwrap();
        crate::db::save_setting(&state.pool, jdb::ACCOUNT_NAME_KEY, "Ada")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn definitions_offer_jira_tools_only_when_module_on_and_connected() {
        let tool_names = |defs: Vec<Value>| -> Vec<String> {
            defs.into_iter()
                .map(|d| d["function"]["name"].as_str().unwrap().to_string())
                .collect()
        };

        // Module off, credentials connected.
        let (_d1, s_off) = test_state(&[ModuleId::Llm]).await;
        connect_jira(&s_off).await;
        let names = tool_names(definitions(&s_off).await);
        assert!(!names.contains(&"list_jira_transitions".to_string()));
        assert!(!names.contains(&"add_jira_comment".to_string()));
        assert!(!names.contains(&"move_jira_issue".to_string()));

        // Module on, not configured.
        let (_d2, s_jira) = test_state(&[ModuleId::Llm, ModuleId::Jira]).await;
        let names = tool_names(definitions(&s_jira).await);
        assert!(!names.contains(&"list_jira_transitions".to_string()));
        assert!(!names.contains(&"add_jira_comment".to_string()));
        assert!(!names.contains(&"move_jira_issue".to_string()));

        // Module on, configured but unverified.
        s_jira
            .secret_store
            .set(crate::commands::jira::JIRA_TOKEN_ACCOUNT, "tok")
            .unwrap();
        crate::db::save_setting(&s_jira.pool, jdb::SITE_KEY, "https://acme.atlassian.net")
            .await
            .unwrap();
        crate::db::save_setting(&s_jira.pool, jdb::EMAIL_KEY, "ada@corp.example")
            .await
            .unwrap();
        let names = tool_names(definitions(&s_jira).await);
        assert!(!names.contains(&"list_jira_transitions".to_string()));
        assert!(!names.contains(&"add_jira_comment".to_string()));
        assert!(!names.contains(&"move_jira_issue".to_string()));

        // Module on and connected.
        crate::db::save_setting(&s_jira.pool, jdb::ACCOUNT_NAME_KEY, "Ada")
            .await
            .unwrap();
        let names = tool_names(definitions(&s_jira).await);
        assert!(names.contains(&"list_jira_transitions".to_string()));
        assert!(names.contains(&"add_jira_comment".to_string()));
        assert!(names.contains(&"move_jira_issue".to_string()));

        // MCP server never gets any of these tools.
        assert!(mcp::tools::TOOLS.iter().all(|t| !matches!(
            t.name,
            "list_jira_transitions" | "add_jira_comment" | "move_jira_issue"
        )));
    }

    #[test]
    fn jira_tool_validation_enforces_strict_keys_comment_bounds_and_transition_fields() {
        assert_eq!(
            validate_jira_key(&json!({ "key": " proj-42 " })).unwrap(),
            "PROJ-42"
        );
        assert!(validate_jira_key(&json!({ "key": "PROJ-1/../x" })).is_err());
        assert!(validate_jira_key(&json!({ "key": "PROJ-1", "extra": 1 })).is_err());

        let (key, text) =
            validate_jira_comment(&json!({ "key": "proj-1", "text": "  Hello @bob  " })).unwrap();
        assert_eq!(key, "PROJ-1");
        assert_eq!(text, "Hello @bob");
        assert!(validate_jira_comment(&json!({ "key": "PROJ-1", "text": "" })).is_err());
        assert!(validate_jira_comment(&json!({ "key": "PROJ-1", "text": "   " })).is_err());
        assert!(
            validate_jira_comment(&json!({ "key": "PROJ-1", "text": "a".repeat(5_000) })).is_ok()
        );
        assert!(
            validate_jira_comment(&json!({ "key": "PROJ-1", "text": "a".repeat(5_001) })).is_err()
        );
        assert!(
            validate_jira_comment(&json!({ "key": "PROJ-1", "text": "hi", "extra": 1 })).is_err()
        );

        let mv = validate_move_jira_issue(&json!({
            "key": "proj-7",
            "transitionId": "21",
            "toStatus": "In Progress"
        }))
        .unwrap();
        assert_eq!(
            mv,
            ValidatedJiraMove {
                key: "PROJ-7".into(),
                transition_id: "21".into(),
                to_status: "In Progress".into(),
            }
        );
        assert!(validate_move_jira_issue(&json!({
            "key": "PROJ-7",
            "transitionId": "21/bad",
            "toStatus": "Done"
        }))
        .is_err());
        assert!(validate_move_jira_issue(&json!({
            "key": "PROJ-7",
            "transitionId": "21",
            "toStatus": "  "
        }))
        .is_err());
        assert!(validate_move_jira_issue(&json!({
            "key": "PROJ-7",
            "transitionId": "21",
            "toStatus": "Done",
            "extra": true
        }))
        .is_err());
    }

    #[tokio::test]
    async fn list_jira_transitions_uses_get_only_refuses_module_off_and_unknown_key() {
        let (_d, state) = test_state(&[ModuleId::Llm, ModuleId::Jira]).await;
        sqlx::query(
            "INSERT INTO jira_issues (id, identifier, title, state_name, url, created_at, updated_at)
             VALUES ('jr_1', 'PROJ-1', 'Fix login', 'To Do', 'https://acme.atlassian.net/browse/PROJ-1', 't', 't')",
        )
        .execute(&state.pool)
        .await
        .unwrap();

        // Module off refused without calling fetch.
        assert_eq!(
            list_jira_transitions_inner(
                &state.pool,
                &json!({ "key": "PROJ-1" }),
                false,
                |_| async { panic!("must not call Jira when disabled") }
            )
            .await
            .unwrap_err(),
            UNKNOWN_TOOL
        );

        // Unknown key refused without calling fetch.
        assert_eq!(
            list_jira_transitions_inner(
                &state.pool,
                &json!({ "key": "PROJ-999" }),
                true,
                |_| async { panic!("must not call Jira for uncached key") }
            )
            .await
            .unwrap_err(),
            approvals::JIRA_UNKNOWN_KEY_MSG
        );

        // Sends GET to transitions path and returns id, name, toStatus.
        let got = list_jira_transitions_inner(
            &state.pool,
            &json!({ "key": "proj-1" }),
            true,
            |req| async move {
                assert_eq!(req.method, jira::Method::Get);
                assert_eq!(req.path, "/rest/api/3/issue/PROJ-1/transitions");
                assert!(req.body.is_none());
                Ok(json!({
                    "transitions": [
                        { "id": "21", "name": "Start", "to": { "name": "In Progress" } },
                        { "id": "31", "name": "Resolve", "to": { "name": "Done" } }
                    ]
                }))
            },
        )
        .await
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&got).unwrap(),
            json!([
                { "id": "21", "name": "Start", "toStatus": "In Progress" },
                { "id": "31", "name": "Resolve", "toStatus": "Done" }
            ])
        );
    }

    #[tokio::test]
    async fn definitions_gate_get_week_and_reschedule_task_by_module() {
        let tool_names = |defs: Vec<Value>| -> Vec<String> {
            defs.into_iter()
                .map(|d| d["function"]["name"].as_str().unwrap().to_string())
                .collect()
        };

        let (_d1, s_none) = test_state(&[ModuleId::Llm]).await;
        let names = tool_names(definitions(&s_none).await);
        assert!(!names.contains(&"get_week".to_string()));
        assert!(!names.contains(&"reschedule_task".to_string()));

        let (_d2, s_cal) = test_state(&[ModuleId::Llm, ModuleId::GoogleCalendar]).await;
        let names = tool_names(definitions(&s_cal).await);
        assert!(names.contains(&"get_week".to_string()));
        assert!(!names.contains(&"reschedule_task".to_string()));

        let (_d3, s_jira) = test_state(&[ModuleId::Llm, ModuleId::Jira]).await;
        let names = tool_names(definitions(&s_jira).await);
        assert!(names.contains(&"get_week".to_string()));
        assert!(!names.contains(&"reschedule_task".to_string()));

        let (_d4, s_lin) = test_state(&[ModuleId::Llm, ModuleId::Linear]).await;
        let names = tool_names(definitions(&s_lin).await);
        assert!(names.contains(&"get_week".to_string()));
        assert!(names.contains(&"reschedule_task".to_string()));

        assert!(mcp::tools::TOOLS
            .iter()
            .all(|t| !matches!(t.name, "get_week" | "reschedule_task")));
    }

    #[test]
    fn validate_reschedule_checks_keys_source_id_date_and_past_in_dhaka() {
        // 2026-12-30 22:00 UTC is 2026-12-31 04:00 in Dhaka.
        let now = calendar::parse_instant("2026-12-30T22:00:00Z").unwrap();

        let (source, id, day) = validate_reschedule(
            &json!({ "source": "local-tasks", "id": "t1", "dueDate": "2026-12-31" }),
            now,
        )
        .unwrap();
        assert_eq!(source, "local-tasks");
        assert_eq!(id, "t1");
        assert_eq!(day.to_string(), "2026-12-31");

        // Yesterday in Dhaka (even though still 2026-12-30 in UTC).
        assert_eq!(
            validate_reschedule(
                &json!({ "source": "linear", "id": "i1", "dueDate": "2026-12-30" }),
                now,
            )
            .unwrap_err(),
            PAST_DATE_MSG
        );

        // Jira is read-only.
        assert_eq!(
            validate_reschedule(
                &json!({ "source": "jira", "id": "jr_1", "dueDate": "2027-01-02" }),
                now,
            )
            .unwrap_err(),
            INVALID_ARGS
        );

        // Bad keys, empty/too-long id, bad calendar dates.
        for bad in [
            json!({ "source": "linear", "id": "i1" }),
            json!({ "source": "linear", "id": "i1", "dueDate": "2027-01-02", "extra": 1 }),
            json!({ "source": "linear", "id": "   ", "dueDate": "2027-01-02" }),
            json!({ "source": "linear", "id": "x".repeat(201), "dueDate": "2027-01-02" }),
            json!({ "source": "google-tasks", "id": "gt_1", "dueDate": "2027-02-29" }),
            json!({ "source": "google-tasks", "id": "gt_1", "dueDate": "2027-13-01" }),
        ] {
            assert!(validate_reschedule(&bad, now).is_err(), "{bad}");
        }
        assert!(validate_reschedule(
            &json!({ "source": "linear", "id": "x".repeat(200), "dueDate": "2027-01-02" }),
            now,
        )
        .is_ok());
    }
}
