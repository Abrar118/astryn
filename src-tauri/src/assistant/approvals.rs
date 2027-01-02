//! Approvals for assistant actions that change data or save memories.
//! Summaries are built in Rust from the stored arguments, never from model
//! prose, and `approve` runs the stored payload at most once after checking
//! digest, age, and module availability.

use std::fmt::Write;
use std::future::Future;
use std::sync::atomic::AtomicU64;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, Duration, OffsetDateTime, UtcOffset};

use super::store::{self, ApprovalRow};
use super::{engine, knowledge, pull_request, sessions, skills, tasks, tools};
use crate::agent_tools;
use crate::agent_tools::tools::Gate;
use crate::commands::AppState;
use crate::db::{gitlab as gitlab_db, google as google_db, jira as jdb};
use crate::google::{calendar, scopes, GoogleError};
use crate::jira::{self, adf, JiraError, JiraRequest};
use crate::modules::ModuleId;

pub const APPROVALS_CHANGED_EVENT: &str = "assistant-approvals-changed";
const MAX_SUMMARY_TEXT_CHARS: usize = 200;
const MAX_MEMORY_CHARS: usize = 300;
const MAX_OVERLAPS_SHOWN: usize = 5;
const MAX_APPROVAL_AGE: Duration = Duration::hours(24);
const MAX_APPROVAL_RESULT_CHARS: usize = 2_000;
pub(crate) const WRONG_DIGEST_MSG: &str = "This changed. Look at it again.";
pub(crate) const TOO_OLD_MSG: &str = "This request is too old. Ask again.";
pub(crate) const ALREADY_HANDLED_MSG: &str = "Already handled.";
pub(crate) const NOT_FOUND_MSG: &str = "Approval request not found.";
pub(crate) const MODULE_OFF_MSG: &str = "That module is turned off.";
pub(crate) const RECONNECT_CALENDAR_MSG: &str = "Reconnect this account for Calendar in Settings.";
pub(crate) const ACCOUNT_GONE_MSG: &str =
    "That Google account is no longer connected for Calendar.";
pub(crate) const CALENDAR_GONE_MSG: &str = "That calendar is no longer available.";
pub(crate) const CALENDAR_UNSELECTED_MSG: &str = "That calendar is not selected in Settings.";
pub(crate) const CALENDAR_READONLY_MSG: &str = "That calendar is read-only.";
pub(crate) const MAY_HAVE_BEEN_CREATED_MSG: &str =
    "May have been created. Check your calendar before asking again.";
pub(crate) const JIRA_BAD_REQUEST_MSG: &str =
    "Jira rejected the request: required fields may be missing.";
pub(crate) const JIRA_FORBIDDEN_MSG: &str = "You don't have permission for this in Jira.";
pub(crate) const JIRA_NOT_FOUND_MSG: &str = "That Jira ticket was not found.";
pub(crate) const JIRA_UNREACHABLE_MSG: &str = "Could not reach Jira.";
pub(crate) const JIRA_MAY_HAVE_BEEN_SENT_MSG: &str = "May have been sent. Check the ticket.";
pub(crate) const JIRA_TICKET_CHANGED_MSG: &str = "The ticket changed. Ask again.";
pub(crate) const JIRA_UNKNOWN_KEY_MSG: &str = "No synced Jira ticket has that key.";
pub(crate) const JIRA_NOT_CONNECTED_MSG: &str = "Jira is not connected.";
pub(crate) const TASK_NOT_FOUND_MSG: &str = "That task is not in Astryn's cache.";
const MEMORY_FULL_MSG: &str = "Memory is full (50 items). Remove one in Settings first.";

/// Hex SHA-256 of `kind`, `"\n"`, and `payload`.
pub fn digest(kind: &str, payload: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(kind.as_bytes());
    hasher.update(b"\n");
    hasher.update(payload.as_bytes());
    let bytes = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn is_bidi(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Put text on one line, drop control and bidi-override characters, and cut at
/// `max` characters with an ellipsis.
pub(crate) fn clean_text_max(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending_space = false;
    for c in s.chars() {
        if is_bidi(c) {
            continue;
        }
        if c.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if c.is_control() {
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(c);
    }
    if max > 0 && out.chars().count() > max {
        let cut = out
            .char_indices()
            .nth(max - 1)
            .map(|(i, _)| i)
            .unwrap_or(out.len());
        out.truncate(cut);
        out.push('…');
    }
    out
}

/// Put text on one line, drop control and bidi-override characters, and cut at
/// 200 characters with an ellipsis.
pub(crate) fn clean_text(s: &str) -> String {
    clean_text_max(s, MAX_SUMMARY_TEXT_CHARS)
}

fn cut_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].to_string(),
        None => s.to_string(),
    }
}

fn req_str(obj: &Map<String, Value>, key: &str) -> Result<String, String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(clean_text)
        .ok_or_else(|| format!("Missing field \"{key}\"."))
}

fn format_value(v: &Value) -> String {
    match v {
        Value::Null => "cleared".to_string(),
        Value::String(s) => format!("\"{}\"", clean_text(s)),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(format_value).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(_) => clean_text(&v.to_string()),
    }
}

fn summarize_create_local_task(obj: &Map<String, Value>) -> Result<String, String> {
    let title = req_str(obj, "title")?;
    let list_id = req_str(obj, "listId")?;
    let mut out = format!("Create local task \"{title}\" in list {list_id}");
    if let Some(due) = obj.get("dueDate").and_then(Value::as_str) {
        let _ = write!(&mut out, ", due {}", clean_text(due));
    }
    if let Some(start) = obj.get("startDate").and_then(Value::as_str) {
        let _ = write!(&mut out, ", starting {}", clean_text(start));
    }
    if let Some(status) = obj.get("statusId").and_then(Value::as_str) {
        let _ = write!(&mut out, ", status {}", clean_text(status));
    }
    if let Some(priority) = obj.get("priority").and_then(Value::as_i64) {
        let _ = write!(&mut out, ", priority {priority}");
    }
    if let Some(assigned) = obj.get("assignedToMe").and_then(Value::as_bool) {
        if assigned {
            out.push_str(", assigned to me");
        } else {
            out.push_str(", unassigned");
        }
    }
    if let Some(estimate) = obj.get("estimate").and_then(Value::as_f64) {
        let _ = write!(&mut out, ", estimate {estimate}");
    }
    if let Some(parent) = obj.get("parentId").and_then(Value::as_str) {
        let _ = write!(&mut out, ", parent {}", clean_text(parent));
    }
    if let Some(sprint) = obj.get("sprintId").and_then(Value::as_str) {
        let _ = write!(&mut out, ", sprint {}", clean_text(sprint));
    }
    if let Some(labels) = obj.get("labelIds").and_then(Value::as_array) {
        if !labels.is_empty() {
            let names: Vec<String> = labels.iter().map(format_value).collect();
            let _ = write!(&mut out, ", labels [{}]", names.join(", "));
        }
    }
    if let Some(desc) = obj.get("description").and_then(Value::as_str) {
        let _ = write!(&mut out, ", description \"{}\"", clean_text(desc));
    }
    Ok(out)
}

fn summarize_update_local_task(obj: &Map<String, Value>) -> Result<String, String> {
    let id = req_str(obj, "id")?;
    let patch = obj
        .get("patch")
        .and_then(Value::as_object)
        .ok_or_else(|| "Missing field \"patch\".".to_string())?;
    if patch.is_empty() {
        return Ok(format!("Update local task {id} (no changes)"));
    }
    let changes: Vec<String> = patch
        .iter()
        .map(|(k, v)| format!("{}: {}", clean_text(k), format_value(v)))
        .collect();
    Ok(format!("Update local task {id}: {}", changes.join(", ")))
}

fn summarize_update_checklist(obj: &Map<String, Value>) -> Result<String, String> {
    let id = req_str(obj, "id")?;
    let mut parts = Vec::new();
    if let Some(body) = obj.get("body").and_then(Value::as_str) {
        parts.push(format!("text \"{}\"", clean_text(body)));
    }
    if let Some(done) = obj.get("done").and_then(Value::as_bool) {
        parts.push(if done {
            "mark done".to_string()
        } else {
            "mark not done".to_string()
        });
    }
    if parts.is_empty() {
        Ok(format!("Update checklist item {id} (no changes)"))
    } else {
        Ok(format!("Update checklist item {id}: {}", parts.join(", ")))
    }
}

/// Deterministic Google Calendar event id made from the approval id and the
/// first 20 hex characters of its digest. Contains only `a`–`v` and `0`–`9`.
pub fn calendar_event_id(approval_id: i64, digest_hex: &str) -> String {
    let prefix: String = digest_hex
        .chars()
        .take(20)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    format!("a{}d{prefix}", approval_id.max(0))
}

fn format_event_when(start_raw: &str, end_raw: &str, all_day: bool) -> String {
    if all_day {
        if let (Ok(s), Ok(e)) = (
            Date::parse(start_raw, &Iso8601::DATE),
            Date::parse(end_raw, &Iso8601::DATE),
        ) {
            let last = e.previous_day().unwrap_or(s);
            return if last == s {
                format!("{}, {s} (all day)", s.weekday())
            } else {
                format!(
                    "{}, {s} to {}, {last} (all day)",
                    s.weekday(),
                    last.weekday()
                )
            };
        }
        return format!(
            "{} to {} (all day)",
            clean_text(start_raw),
            clean_text(end_raw)
        );
    }
    if let (Some(start_dt), Some(end_dt)) = (
        calendar::parse_instant(start_raw),
        calendar::parse_instant(end_raw),
    ) {
        let off = dhaka_offset();
        let s = start_dt.to_offset(off);
        let e = end_dt.to_offset(off);
        if s.date() == e.date() {
            return format!(
                "{}, {:04}-{:02}-{:02} {:02}:{:02}–{:02}:{:02} (Dhaka time)",
                s.weekday(),
                s.year(),
                u8::from(s.month()),
                s.day(),
                s.hour(),
                s.minute(),
                e.hour(),
                e.minute()
            );
        }
        return format!(
            "{}, {:04}-{:02}-{:02} {:02}:{:02} to {}, {:04}-{:02}-{:02} {:02}:{:02} (Dhaka time)",
            s.weekday(),
            s.year(),
            u8::from(s.month()),
            s.day(),
            s.hour(),
            s.minute(),
            e.weekday(),
            e.year(),
            u8::from(e.month()),
            e.day(),
            e.hour(),
            e.minute()
        );
    }
    format!(
        "{} to {} (Dhaka time)",
        clean_text(start_raw),
        clean_text(end_raw)
    )
}

fn summarize_create_calendar_event(obj: &Map<String, Value>) -> Result<String, String> {
    let title = req_str(obj, "title")?;
    let start = obj
        .get("start")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing field \"start\".".to_string())?;
    let end = obj
        .get("end")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing field \"end\".".to_string())?;
    let all_day = obj.get("allDay").and_then(Value::as_bool).unwrap_or(false);
    let when = format_event_when(start, end, all_day);

    let mut out = format!("Create calendar event \"{title}\" on {when}");
    if let Some(loc) = obj
        .get("location")
        .and_then(Value::as_str)
        .map(clean_text)
        .filter(|s| !s.is_empty())
    {
        let _ = write!(&mut out, ", at {loc}");
    }
    if obj.get("meet").and_then(Value::as_bool) == Some(true) {
        out.push_str(", with Google Meet");
    }
    if let Some(list) = obj.get("attendees").and_then(Value::as_array) {
        let emails: Vec<String> = list
            .iter()
            .filter_map(Value::as_str)
            .map(clean_text)
            .filter(|s| !s.is_empty())
            .collect();
        if !emails.is_empty() {
            let _ = write!(&mut out, "; Google will email: {}", emails.join(", "));
        }
    }
    Ok(out)
}

fn summarize_open_pull_request(obj: &Map<String, Value>) -> Result<String, String> {
    let raw_title = obj
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing field \"title\".".to_string())?;
    let title = clean_text(&pull_request::scrub_credentials(raw_title));
    let raw_repo = obj
        .get("repoSpec")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing field \"repoSpec\".".to_string())?;
    let repo_spec = clean_text(&pull_request::scrub_credentials(raw_repo));
    let branch = req_str(obj, "branch")?;
    let base = req_str(obj, "base")?;
    let head = req_str(obj, "head")?;
    let short_head = cut_chars(&head, 8);
    let draft = obj.get("draft").and_then(Value::as_bool).unwrap_or(false);
    let host_kind = obj
        .get("hostKind")
        .and_then(Value::as_str)
        .unwrap_or("github");
    let noun = if host_kind == "gitlab" {
        "merge request"
    } else {
        "pull request"
    };
    let kind_label = if draft {
        format!("draft {noun}")
    } else {
        noun.to_string()
    };
    let commit_count = obj.get("commitCount").and_then(Value::as_u64).unwrap_or(0);
    let commit_label = if commit_count == 1 {
        "1 commit".to_string()
    } else {
        format!("{commit_count} commits")
    };
    let mut out = format!(
        "Open {kind_label} \"{title}\" on {repo_spec}: {branch} -> {base} ({commit_label}, {short_head})"
    );
    if obj.get("hasUncommittedChanges").and_then(Value::as_bool) == Some(true) {
        out.push_str("; warning: uncommitted changes are not included");
    }
    Ok(out)
}

fn short_weekday(w: time::Weekday) -> &'static str {
    match w {
        time::Weekday::Monday => "Mon",
        time::Weekday::Tuesday => "Tue",
        time::Weekday::Wednesday => "Wed",
        time::Weekday::Thursday => "Thu",
        time::Weekday::Friday => "Fri",
        time::Weekday::Saturday => "Sat",
        time::Weekday::Sunday => "Sun",
    }
}

fn short_month(m: time::Month) -> &'static str {
    match m {
        time::Month::January => "Jan",
        time::Month::February => "Feb",
        time::Month::March => "Mar",
        time::Month::April => "Apr",
        time::Month::May => "May",
        time::Month::June => "Jun",
        time::Month::July => "Jul",
        time::Month::August => "Aug",
        time::Month::September => "Sep",
        time::Month::October => "Oct",
        time::Month::November => "Nov",
        time::Month::December => "Dec",
    }
}

pub(crate) fn format_short_date(d: Date) -> String {
    format!(
        "{} {} {} {}",
        short_weekday(d.weekday()),
        d.day(),
        short_month(d.month()),
        d.year()
    )
}

fn summarize_reschedule_task(obj: &Map<String, Value>) -> Result<String, String> {
    let due_raw = obj
        .get("dueDate")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing field \"dueDate\".".to_string())?;
    let label = Date::parse(due_raw, &Iso8601::DATE)
        .ok()
        .filter(|_| due_raw.len() == 10)
        .map(format_short_date)
        .unwrap_or_else(|| clean_text(due_raw));
    Ok(format!("Move task to {label}"))
}

#[derive(Debug, Clone)]
struct RescheduleTarget {
    identifier: String,
    title: String,
    due_date: Option<String>,
    state_type: String,
}

async fn lookup_reschedule_target(
    pool: &SqlitePool,
    source: &str,
    id: &str,
) -> Result<Option<RescheduleTarget>, sqlx::Error> {
    let row: Option<(String, String, Option<String>, String)> = match source {
        "linear" => {
            sqlx::query_as(
                "SELECT identifier, title, due_date, COALESCE(state_type, '')
                 FROM issues
                 WHERE id = ?1 AND archived_at IS NULL",
            )
            .bind(id)
            .fetch_optional(pool)
            .await?
        }
        "google-tasks" => {
            sqlx::query_as(
                "SELECT 'GT-' || number, title, due_date,
                        CASE completed WHEN 1 THEN 'completed' ELSE 'unstarted' END
                 FROM google_tasks
                 WHERE id = ?1",
            )
            .bind(id)
            .fetch_optional(pool)
            .await?
        }
        "local-tasks" => {
            sqlx::query_as(
                "SELECT l.key || '-' || t.number, t.title, t.due_date,
                        COALESCE(s.category, 'unstarted')
                 FROM lt_tasks t
                 JOIN lt_lists l ON l.id = t.list_id
                 LEFT JOIN lt_statuses s ON s.id = t.status_id
                 WHERE t.id = ?1",
            )
            .bind(id)
            .fetch_optional(pool)
            .await?
        }
        _ => return Ok(None),
    };
    Ok(row.map(
        |(identifier, title, due_date, state_type)| RescheduleTarget {
            identifier,
            title,
            due_date,
            state_type,
        },
    ))
}

/// Build a plain-text summary directly from `args`. Any Write tool without a
/// dedicated arm returns `Err` so it cannot be proposed.
pub fn summarize(kind: &str, args: &Value) -> Result<String, String> {
    let obj = args
        .as_object()
        .ok_or_else(|| "Invalid arguments.".to_string())?;
    match kind {
        "create_local_task" => summarize_create_local_task(obj),
        "update_local_task" => summarize_update_local_task(obj),
        "delete_local_task" => Ok(format!("Delete local task {}", req_str(obj, "id")?)),
        "add_local_checklist_item" => Ok(format!(
            "Add checklist item \"{}\" to local task {}",
            req_str(obj, "body")?,
            req_str(obj, "taskId")?
        )),
        "update_local_checklist_item" => summarize_update_checklist(obj),
        "add_local_comment" => Ok(format!(
            "Add comment \"{}\" to local task {}",
            req_str(obj, "body")?,
            req_str(obj, "taskId")?
        )),
        "propose_memory" => Ok(format!("Remember: \"{}\"", req_str(obj, "text")?)),
        "create_calendar_event" => summarize_create_calendar_event(obj),
        "add_jira_comment" => Ok(format!(
            "Comment on Jira {}: \"{}\"",
            req_str(obj, "key")?.to_ascii_uppercase(),
            req_str(obj, "text")?
        )),
        "move_jira_issue" => Ok(format!(
            "Move Jira {} to \"{}\"",
            req_str(obj, "key")?.to_ascii_uppercase(),
            req_str(obj, "toStatus")?
        )),
        "reschedule_task" => summarize_reschedule_task(obj),
        "create_task" => {
            let req = tasks::validate_create_task(args)?;
            let fallback_list = req.list_id.as_deref().map(|id| tasks::OptionItem {
                id: id.to_string(),
                name: id.to_string(),
            });
            let (_, summary) =
                tasks::build_create_payload_and_summary(&req, None, fallback_list.as_ref())?;
            Ok(summary)
        }
        "edit_task" => {
            let req = tasks::validate_edit_task(args)?;
            let placeholder = tasks::CachedTask {
                source: req.source.clone(),
                id: req.id.clone(),
                identifier: req.id.clone(),
                title: req.id.clone(),
                description: None,
                due_date: None,
                priority: 0,
                state_id: None,
                state_name: None,
                state_type: String::new(),
                assignee_id: None,
                assignee_name: None,
                team_id: None,
                team_key: None,
                list_name: None,
                project_id: None,
                project_name: None,
                labels: Vec::new(),
                url: String::new(),
            };
            let (_, summary) = tasks::build_edit_payload_and_summary(&req, &placeholder, None)?;
            Ok(summary)
        }
        "delete_task_item" => {
            let req = tasks::validate_delete_task(args)?;
            let placeholder = tasks::CachedTask {
                source: req.source.clone(),
                id: req.id.clone(),
                identifier: req.id.clone(),
                title: req.id.clone(),
                description: None,
                due_date: None,
                priority: 0,
                state_id: None,
                state_name: None,
                state_type: String::new(),
                assignee_id: None,
                assignee_name: None,
                team_id: None,
                team_key: None,
                list_name: None,
                project_id: None,
                project_name: None,
                labels: Vec::new(),
                url: String::new(),
            };
            Ok(tasks::build_delete_summary(&placeholder))
        }
        "comment_on_linear_issue" => {
            let req = tasks::validate_comment(args)?;
            let verb = if req.reply_to.is_some() {
                "Reply to comment on Linear"
            } else {
                "Comment on Linear"
            };
            Ok(format!(
                "{verb} {}: {}",
                clean_text(&req.id),
                tasks::text_preview(&req.body)
            ))
        }
        "send_mail" | "reply_mail" => {
            let mail = outgoing(args)?;
            let mut out = format!(
                "{} from {} to {}",
                if kind == "send_mail" {
                    "Send email"
                } else {
                    "Reply"
                },
                mail.from,
                mail.to.join(", ")
            );
            if !mail.cc.is_empty() {
                let _ = write!(&mut out, ", cc {}", mail.cc.join(", "));
            }
            let _ = write!(&mut out, ": {}", clean_text(&mail.subject));
            Ok(out)
        }
        "archive_mail" => Ok(archive(args)?.summary()),
        "create_jira_ticket" => Ok(jira_ticket(args)?.summary_line()),
        "move_jira_to_board" => Ok(jira_move(args)?.summary_line()),
        "update_calendar_event" | "delete_calendar_event" => {
            Ok(event_action(kind, args)?.summary())
        }
        "send_chat_message" => {
            let message = chat_message(args)?;
            Ok(format!(
                "Send to {} in Google Chat: {}",
                message.conversation,
                tasks::text_preview(&message.text)
            ))
        }
        "add_container_package" => Ok(format!(
            "Add the Python package {}=={} to the tools container",
            req_str(obj, "name")?,
            req_str(obj, "version")?
        )),
        "set_reminder" => Ok(format!("Set reminder \"{}\"", req_str(obj, "text")?)),
        "complete_reminder" => {
            let id = tasks::validate_reminder_id(args)?;
            Ok(format!("Complete reminder #{id}"))
        }
        "reopen_reminder" => {
            let id = tasks::validate_reminder_id(args)?;
            Ok(format!("Reopen reminder #{id}"))
        }
        "delete_reminder" => {
            let id = tasks::validate_reminder_id(args)?;
            Ok(format!("Delete reminder #{id}"))
        }
        "start_coding_session" => {
            let tool = req_str(obj, "tool")?;
            let project_id = obj
                .get("projectId")
                .and_then(Value::as_i64)
                .ok_or_else(|| "Missing field \"projectId\".".to_string())?;
            let prompt = req_str(obj, "prompt")?;
            Ok(format!(
                "Start {tool} session in project {project_id}: \"{prompt}\""
            ))
        }
        "open_pull_request" => summarize_open_pull_request(obj),
        "save_knowledge_page" => {
            let path = req_str(obj, "path")?;
            let is_new = matches!(obj.get("before"), None | Some(Value::Null));
            if is_new {
                Ok(format!("Create knowledge page \"{path}\""))
            } else {
                Ok(format!("Change knowledge page \"{path}\""))
            }
        }
        "save_skill" => {
            let path = req_str(obj, "path")?;
            let name = skills::check_skill_path(&path)?;
            let is_new = matches!(obj.get("before"), None | Some(Value::Null));
            if is_new {
                Ok(format!(
                    "Create skill \"{name}\". The assistant will follow it as your instructions."
                ))
            } else {
                Ok(format!(
                    "Change skill \"{name}\". The assistant will follow it as your instructions."
                ))
            }
        }
        _ => Err(format!("Cannot summarize action \"{kind}\".")),
    }
}

pub(crate) fn dhaka_offset() -> UtcOffset {
    UtcOffset::from_hms(6, 0, 0).expect("valid offset")
}

fn event_bounds(ev: &tools::ValidatedCalendarEvent) -> Option<(OffsetDateTime, OffsetDateTime)> {
    if ev.all_day {
        let s = Date::parse(&ev.start, &Iso8601::DATE).ok()?;
        let e = Date::parse(&ev.end, &Iso8601::DATE).ok()?;
        let off = dhaka_offset();
        Some((
            s.midnight().assume_offset(off),
            e.midnight().assume_offset(off),
        ))
    } else {
        Some((
            calendar::parse_instant(&ev.start)?,
            calendar::parse_instant(&ev.end)?,
        ))
    }
}

fn cached_event_bounds(row: &google_db::EventRow) -> Option<(OffsetDateTime, OffsetDateTime)> {
    if row.all_day {
        let s = Date::parse(&row.start_at, &Iso8601::DATE).ok()?;
        let e = Date::parse(&row.end_at, &Iso8601::DATE).ok()?;
        let off = dhaka_offset();
        Some((
            s.midnight().assume_offset(off),
            e.midnight().assume_offset(off),
        ))
    } else {
        Some((
            calendar::parse_instant(&row.start_at)?,
            calendar::parse_instant(&row.end_at)?,
        ))
    }
}

async fn find_overlaps(
    pool: &SqlitePool,
    ev: &tools::ValidatedCalendarEvent,
) -> Result<Vec<String>, sqlx::Error> {
    let Some((new_start, new_end)) = event_bounds(ev) else {
        return Ok(Vec::new());
    };
    let q_start = calendar::dhaka_day(new_start - Duration::days(1));
    let q_end = calendar::dhaka_day(new_end + Duration::days(2));
    let rows = google_db::list_events(pool, &q_start, &q_end).await?;
    let mut out = Vec::new();
    for row in rows {
        let overlaps = if ev.all_day && row.all_day {
            match (
                Date::parse(&ev.start, &Iso8601::DATE),
                Date::parse(&ev.end, &Iso8601::DATE),
                Date::parse(&row.start_at, &Iso8601::DATE),
                Date::parse(&row.end_at, &Iso8601::DATE),
            ) {
                (Ok(ns), Ok(ne), Ok(es), Ok(ee)) => ns < ee && es < ne,
                _ => false,
            }
        } else if let Some((es, ee)) = cached_event_bounds(&row) {
            new_start < ee && es < new_end
        } else {
            false
        };
        if !overlaps {
            continue;
        }
        let label = if row.all_day {
            if let (Ok(s), Ok(e)) = (
                Date::parse(&row.start_at, &Iso8601::DATE),
                Date::parse(&row.end_at, &Iso8601::DATE),
            ) {
                let last = e.previous_day().unwrap_or(s);
                if last == s {
                    format!("{} ({s}, all day)", clean_text(&row.title))
                } else {
                    format!("{} ({s} to {last}, all day)", clean_text(&row.title))
                }
            } else {
                format!("{} (all day)", clean_text(&row.title))
            }
        } else if let (Some(es), Some(ee)) = (
            calendar::parse_instant(&row.start_at),
            calendar::parse_instant(&row.end_at),
        ) {
            let off = dhaka_offset();
            let s = es.to_offset(off);
            let e = ee.to_offset(off);
            format!(
                "{} ({:02}:{:02}–{:02}:{:02})",
                clean_text(&row.title),
                s.hour(),
                s.minute(),
                e.hour(),
                e.minute()
            )
        } else {
            clean_text(&row.title)
        };
        out.push(label);
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct CheckedCalendar {
    scopes: Vec<String>,
}

async fn check_writable_calendar(
    pool: &SqlitePool,
    account_id: &str,
    calendar_id: &str,
) -> Result<CheckedCalendar, String> {
    let acct = google_db::load_account(pool, account_id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .filter(|a| a.services.contains(&ModuleId::GoogleCalendar))
        .ok_or_else(|| ACCOUNT_GONE_MSG.to_string())?;
    let row: Option<(bool, Option<String>)> = sqlx::query_as(
        "SELECT selected, access_role FROM google_calendars
         WHERE account_id = ?1 AND id = ?2",
    )
    .bind(account_id)
    .bind(calendar_id)
    .fetch_optional(pool)
    .await
    .map_err(|_| "Internal error.".to_string())?;
    let Some((selected, access_role)) = row else {
        return Err(CALENDAR_GONE_MSG.to_string());
    };
    if !selected {
        return Err(CALENDAR_UNSELECTED_MSG.to_string());
    }
    if !matches!(access_role.as_deref(), Some("owner" | "writer")) {
        return Err(CALENDAR_READONLY_MSG.to_string());
    }
    Ok(CheckedCalendar {
        scopes: acct.scopes,
    })
}

fn validate_proposal(kind: &str, args: &Value, now: OffsetDateTime) -> Result<(), String> {
    if kind == "propose_memory" {
        let obj = args
            .as_object()
            .ok_or_else(|| "Invalid arguments.".to_string())?;
        for key in obj.keys() {
            if key != "text" {
                return Err(format!("Unknown field \"{key}\" in arguments."));
            }
        }
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .ok_or_else(|| "Missing field \"text\".".to_string())?;
        if text.is_empty() {
            return Err("Memory text cannot be empty.".to_string());
        }
        if text.chars().count() > MAX_MEMORY_CHARS {
            return Err("Memory text must be at most 300 characters.".to_string());
        }
        return Ok(());
    }
    if kind == "create_calendar_event" {
        tools::validate_create_calendar_event(args, now)?;
        return Ok(());
    }
    if kind == "add_jira_comment" {
        tools::validate_jira_comment(args)?;
        return Ok(());
    }
    if kind == "move_jira_issue" {
        tools::validate_move_jira_issue(args)?;
        return Ok(());
    }
    if kind == "start_coding_session" {
        sessions::validate_start_args(args)?;
        return Ok(());
    }
    if kind == "open_pull_request" {
        pull_request::validate_payload(args)?;
        return Ok(());
    }
    if kind == "save_knowledge_page" {
        knowledge::validate_payload(args)?;
        return Ok(());
    }
    if kind == "save_skill" {
        skills::validate_payload(args)?;
        return Ok(());
    }
    if kind == "reschedule_task" {
        tools::validate_reschedule(args, now)?;
        return Ok(());
    }
    if kind == "create_task" {
        tasks::validate_create_task(args)?;
        return Ok(());
    }
    if kind == "edit_task" {
        tasks::validate_edit_task(args)?;
        return Ok(());
    }
    if kind == "delete_task_item" {
        tasks::validate_delete_task(args)?;
        return Ok(());
    }
    if kind == "comment_on_linear_issue" {
        tasks::validate_comment(args)?;
        return Ok(());
    }
    if matches!(kind, "send_mail" | "reply_mail") {
        let mail = outgoing(args)?;
        mail.check()?;
        if (kind == "reply_mail") != mail.thread_id.is_some() {
            return Err("Invalid arguments.".to_string());
        }
        return Ok(());
    }
    if kind == "archive_mail" {
        return archive(args)?.check();
    }
    if matches!(kind, "update_calendar_event" | "delete_calendar_event") {
        return event_action(kind, args).map(|_| ());
    }
    if kind == "send_chat_message" {
        return chat_message(args)?.check();
    }
    if kind == "create_jira_ticket" {
        return jira_ticket(args)?.check();
    }
    if kind == "move_jira_to_board" {
        return jira_move(args)?.check();
    }
    if kind == "add_container_package" {
        let package: crate::files::container::Package =
            serde_json::from_value(args.clone()).map_err(|_| "Invalid arguments.".to_string())?;
        if args.as_object().is_none_or(|o| o.len() != 2) {
            return Err("Invalid arguments.".to_string());
        }
        crate::files::container::check_package(&package.name, &package.version)?;
        return Ok(());
    }
    if kind == "set_reminder" {
        tools::validate_reminder(args, now)?;
        return Ok(());
    }
    if matches!(
        kind,
        "complete_reminder" | "reopen_reminder" | "delete_reminder"
    ) {
        tasks::validate_reminder_id(args)?;
        return Ok(());
    }
    let tool = agent_tools::tools::TOOLS
        .iter()
        .find(|t| t.name == kind)
        .ok_or_else(|| "Unknown tool.".to_string())?;
    if tool.gate != Gate::Write {
        return Err("That tool does not require approval.".to_string());
    }
    agent_tools::tools::check_args(kind, args)
}

async fn find_pending(
    pool: &SqlitePool,
    kind: &str,
    payload: &str,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as::<_, (i64, String)>(
        "SELECT id, summary FROM assistant_approvals
         WHERE status = 'pending' AND kind = ?1 AND payload = ?2
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(kind)
    .bind(payload)
    .fetch_optional(pool)
    .await
}

/// What the id in `args` stands for, so the owner does not approve a bare id.
async fn target_name(
    pool: &SqlitePool,
    kind: &str,
    args: &Value,
) -> Result<Option<String>, sqlx::Error> {
    if kind == "create_calendar_event" {
        let Some(account_id) = args.get("accountId").and_then(Value::as_str) else {
            return Ok(None);
        };
        let Some(calendar_id) = args.get("calendarId").and_then(Value::as_str) else {
            return Ok(None);
        };
        return sqlx::query_scalar(
            "SELECT 'calendar ' || c.name || COALESCE(', ' || NULLIF(a.email, ''), '')
             FROM google_calendars c
             LEFT JOIN google_accounts a ON a.id = c.account_id
             WHERE c.account_id = ?1 AND c.id = ?2",
        )
        .bind(account_id)
        .bind(calendar_id)
        .fetch_optional(pool)
        .await;
    }
    if matches!(kind, "add_jira_comment" | "move_jira_issue") {
        let Some(key) = args.get("key").and_then(Value::as_str) else {
            return Ok(None);
        };
        let Some(ticket) = jdb::cached_ticket_for_key(pool, key.trim()).await? else {
            return Ok(None);
        };
        return Ok(Some(match (kind, ticket.state_name.as_deref()) {
            ("move_jira_issue", Some(status)) => format!("{}, currently {status}", ticket.title),
            (_, Some(status)) => format!("{}, status {status}", ticket.title),
            (_, None) => ticket.title,
        }));
    }
    if kind == "reschedule_task" {
        let Some(source) = args.get("source").and_then(Value::as_str) else {
            return Ok(None);
        };
        let Some(id) = args.get("id").and_then(Value::as_str).map(str::trim) else {
            return Ok(None);
        };
        let Some(target) = lookup_reschedule_target(pool, source, id).await? else {
            return Ok(None);
        };
        let due = target
            .due_date
            .as_deref()
            .filter(|d| !d.is_empty())
            .map(|d| {
                Date::parse(d, &Iso8601::DATE)
                    .ok()
                    .filter(|_| d.len() == 10)
                    .map(format_short_date)
                    .unwrap_or_else(|| d.to_string())
            });
        return Ok(Some(match due {
            Some(d) => format!("{}: {}, currently due {d}", target.identifier, target.title),
            None => format!(
                "{}: {}, currently no due date",
                target.identifier, target.title
            ),
        }));
    }
    if matches!(kind, "start_coding_session" | "open_pull_request") {
        let Some(project_id) = args.get("projectId").and_then(Value::as_i64) else {
            return Ok(None);
        };
        return sqlx::query_scalar(
            "SELECT 'project ' || name FROM assistant_projects WHERE id = ?1",
        )
        .bind(project_id)
        .fetch_optional(pool)
        .await;
    }
    let (field, sql) = match kind {
        "create_local_task" => (
            "listId",
            "SELECT 'list ' || name FROM lt_lists WHERE id = ?1",
        ),
        "update_local_task" | "delete_local_task" => (
            "id",
            "SELECT l.key || '-' || t.number || ': ' || t.title
             FROM lt_tasks t JOIN lt_lists l ON l.id = t.list_id WHERE t.id = ?1",
        ),
        "add_local_checklist_item" | "add_local_comment" => (
            "taskId",
            "SELECT l.key || '-' || t.number || ': ' || t.title
             FROM lt_tasks t JOIN lt_lists l ON l.id = t.list_id WHERE t.id = ?1",
        ),
        "update_local_checklist_item" => {
            ("id", "SELECT body FROM lt_checklist_items WHERE id = ?1")
        }
        _ => return Ok(None),
    };
    let Some(id) = args.get(field).and_then(Value::as_str) else {
        return Ok(None);
    };
    sqlx::query_scalar(sql).bind(id).fetch_optional(pool).await
}

/// Store a validated approval row and summary, reusing an identical pending row.
pub(crate) async fn store_pending(
    pool: &SqlitePool,
    kind: &str,
    args: &Value,
    summary: String,
    now: &str,
) -> Result<(i64, String), String> {
    let payload = serde_json::to_string(args).map_err(|_| "Invalid arguments.".to_string())?;
    if let Some(existing) = find_pending(pool, kind, &payload)
        .await
        .map_err(|_| "Internal error.".to_string())?
    {
        return Ok(existing);
    }
    let id = store::add_approval(pool, kind, &payload, &summary, now)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    Ok((id, summary))
}

/// Validate, summarize, and store a pending approval. Reuses an existing
/// pending row when `kind` and canonical JSON `payload` match.
pub async fn propose(
    pool: &SqlitePool,
    kind: &str,
    args: &Value,
    now: &str,
) -> Result<(i64, String), String> {
    let now_dt = calendar::parse_instant(now).unwrap_or_else(OffsetDateTime::now_utc);
    validate_proposal(kind, args, now_dt)?;
    if kind == "delete_task_item" {
        let req = tasks::validate_delete_task(args)?;
        let target = tasks::lookup_task(pool, &req.source, &req.id)
            .await
            .map_err(|_| "Internal error.".to_string())?
            .ok_or_else(|| TASK_NOT_FOUND_MSG.to_string())?;
        let payload = json!({ "source": target.source, "id": target.id });
        let summary = tasks::build_delete_summary(&target);
        return store_pending(pool, kind, &payload, summary, now).await;
    }
    if kind == "complete_reminder" {
        let id = tasks::validate_reminder_id(args)?;
        let rem = tasks::lookup_reminder(pool, id, true).await?;
        let payload = tasks::reminder_payload(&rem);
        let summary = tasks::build_reminder_summary("Complete", &rem);
        return store_pending(pool, kind, &payload, summary, now).await;
    }
    if matches!(
        kind,
        "add_container_package"
            | "send_mail"
            | "reply_mail"
            | "archive_mail"
            | "update_calendar_event"
            | "delete_calendar_event"
            | "send_chat_message"
            | "create_jira_ticket"
            | "move_jira_to_board"
    ) {
        let summary = summarize(kind, args)?;
        return store_pending(pool, kind, args, summary, now).await;
    }
    if kind == "set_reminder" {
        let (text, due_utc) = tools::validate_reminder(args, now_dt)?;
        let summary = tasks::build_new_reminder_summary(&text, &due_utc);
        let payload = json!({ "text": text, "dueAt": due_utc });
        return store_pending(pool, kind, &payload, summary, now).await;
    }
    if kind == "reopen_reminder" {
        let id = tasks::validate_reminder_id(args)?;
        let rem = tasks::lookup_done_reminder(pool, id).await?;
        let payload = tasks::reminder_payload(&rem);
        let summary = tasks::build_reminder_summary("Reopen", &rem);
        return store_pending(pool, kind, &payload, summary, now).await;
    }
    if kind == "delete_reminder" {
        let id = tasks::validate_reminder_id(args)?;
        let rem = tasks::lookup_reminder(pool, id, false).await?;
        let payload = tasks::reminder_payload(&rem);
        let summary = tasks::build_reminder_summary("Delete", &rem);
        return store_pending(pool, kind, &payload, summary, now).await;
    }
    if kind == "comment_on_linear_issue" {
        let req = tasks::validate_comment(args)?;
        let target = tasks::lookup_task(pool, "linear", &req.id)
            .await
            .map_err(|_| "Internal error.".to_string())?
            .ok_or_else(|| TASK_NOT_FOUND_MSG.to_string())?;
        let mut payload = Map::new();
        payload.insert("id".into(), json!(target.id));
        payload.insert("body".into(), json!(req.body));
        if let Some(ref reply_to) = req.reply_to {
            payload.insert("replyTo".into(), json!(reply_to));
        }
        let summary = tasks::build_comment_summary(&target, &req.body, req.reply_to.is_some());
        return store_pending(pool, kind, &Value::Object(payload), summary, now).await;
    }
    if kind == "create_task" {
        let req = tasks::validate_create_task(args)?;
        let google_list = if req.source == "google-tasks" {
            let lists = tasks::load_google_lists(pool).await?;
            Some(tasks::check_google_list(&lists, req.list_id.as_deref())?.clone())
        } else {
            None
        };
        let (payload, summary) =
            tasks::build_create_payload_and_summary(&req, None, google_list.as_ref())?;
        return store_pending(pool, kind, &payload, summary, now).await;
    }
    if kind == "edit_task" {
        let req = tasks::validate_edit_task(args)?;
        let old = tasks::lookup_task(pool, &req.source, &req.id)
            .await
            .map_err(|_| "Internal error.".to_string())?
            .ok_or_else(|| TASK_NOT_FOUND_MSG.to_string())?;
        let (payload, summary) = tasks::build_edit_payload_and_summary(&req, &old, None)?;
        return store_pending(pool, kind, &payload, summary, now).await;
    }
    let parsed_cal = if kind == "create_calendar_event" {
        let ev = tools::validate_create_calendar_event(args, now_dt)?;
        check_writable_calendar(pool, &ev.account_id, &ev.calendar_id).await?;
        Some(ev)
    } else {
        None
    };
    match kind {
        "add_jira_comment" => {
            let (key, _) = tools::validate_jira_comment(args)?;
            jdb::cached_ticket_for_key(pool, &key)
                .await
                .map_err(|_| "Internal error.".to_string())?
                .ok_or_else(|| JIRA_UNKNOWN_KEY_MSG.to_string())?;
        }
        "move_jira_issue" => {
            let mv = tools::validate_move_jira_issue(args)?;
            jdb::cached_ticket_for_key(pool, &mv.key)
                .await
                .map_err(|_| "Internal error.".to_string())?
                .ok_or_else(|| JIRA_UNKNOWN_KEY_MSG.to_string())?;
        }
        "reschedule_task" => {
            let (source, id, _day) = tools::validate_reschedule(args, now_dt)?;
            let target = lookup_reschedule_target(pool, &source, &id)
                .await
                .map_err(|_| "Internal error.".to_string())?
                .ok_or_else(|| TASK_NOT_FOUND_MSG.to_string())?;
            if matches!(target.state_type.as_str(), "completed" | "canceled") {
                return Err(TASK_NOT_FOUND_MSG.to_string());
            }
        }
        "start_coding_session" => {
            let start = sessions::validate_start_args(args)?;
            sessions::load_project(pool, start.project_id)
                .await
                .map_err(|_| "Internal error.".to_string())?
                .ok_or_else(|| sessions::UNKNOWN_PROJECT_MSG.to_string())?;
        }
        "open_pull_request" => {
            let pr = pull_request::validate_payload(args)?;
            sessions::load_project(pool, pr.project_id)
                .await
                .map_err(|_| "Internal error.".to_string())?
                .ok_or_else(|| sessions::UNKNOWN_PROJECT_MSG.to_string())?;
            let configured_gitlab_host = gitlab_db::load_host(pool)
                .await
                .map_err(|_| "Internal error.".to_string())?;
            let parsed =
                pull_request::parse_remote_url(&pr.remote, configured_gitlab_host.as_deref())?;
            if parsed.host_kind != pr.host_kind
                || parsed.repo_spec != pr.repo_spec
                || parsed.sanitized_url != pr.remote
            {
                return Err(pull_request::BAD_REMOTE_MSG.to_string());
            }
        }
        _ => {}
    }
    let mut summary = summarize(kind, args)?;
    if let Some(name) = target_name(pool, kind, args)
        .await
        .map_err(|_| "Internal error.".to_string())?
    {
        let _ = write!(&mut summary, " ({})", clean_text(&name));
    }
    if let Some(ref ev) = parsed_cal {
        let overlaps = find_overlaps(pool, ev)
            .await
            .map_err(|_| "Internal error.".to_string())?;
        if !overlaps.is_empty() {
            let shown: Vec<&str> = overlaps
                .iter()
                .take(MAX_OVERLAPS_SHOWN)
                .map(String::as_str)
                .collect();
            let extra = overlaps.len().saturating_sub(MAX_OVERLAPS_SHOWN);
            if extra > 0 {
                let _ = write!(
                    &mut summary,
                    "; overlaps: {}, +{extra} more",
                    shown.join(", ")
                );
            } else {
                let _ = write!(&mut summary, "; overlaps: {}", shown.join(", "));
            }
        }
    }
    let payload = serde_json::to_string(args).map_err(|_| "Invalid arguments.".to_string())?;
    if let Some(existing) = find_pending(pool, kind, &payload)
        .await
        .map_err(|_| "Internal error.".to_string())?
    {
        return Ok(existing);
    }
    let id = store::add_approval(pool, kind, &payload, &summary, now)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    Ok((id, summary))
}

pub(crate) async fn approve_inner<M, F, Fut>(
    pool: &SqlitePool,
    id: i64,
    expected_digest: &str,
    now: OffsetDateTime,
    module_enabled: M,
    run: F,
) -> Result<ApprovalRow, String>
where
    M: FnOnce(&str) -> bool,
    F: FnOnce(String, Value) -> Fut,
    Fut: Future<Output = Result<String, String>>,
{
    let row = store::get_approval(pool, id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| NOT_FOUND_MSG.to_string())?;

    if digest(&row.kind, &row.payload) != expected_digest {
        return Err(WRONG_DIGEST_MSG.to_string());
    }

    let now_str = calendar::format_instant(now);
    let created =
        OffsetDateTime::parse(&row.created_at, &Rfc3339).map_err(|_| TOO_OLD_MSG.to_string())?;
    if now - created > MAX_APPROVAL_AGE {
        let _ = store::reject_approval(pool, id, &now_str).await;
        return Err(TOO_OLD_MSG.to_string());
    }

    if !module_enabled(&row.kind) {
        return Err(MODULE_OFF_MSG.to_string());
    }

    let claimed = store::claim_approval(pool, id, &now_str)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    if !claimed {
        return Err(ALREADY_HANDLED_MSG.to_string());
    }

    let parsed = serde_json::from_str::<Value>(&row.payload)
        .map_err(|_| "Stored approval payload is invalid.".to_string());
    let outcome = match parsed {
        Ok(value) => run(row.kind.clone(), value).await,
        Err(msg) => Err(msg),
    };

    let (ok, raw_result) = match outcome {
        Ok(text) => (true, text),
        Err(err) => (false, err),
    };
    let result_text = cut_chars(&raw_result, MAX_APPROVAL_RESULT_CHARS);
    store::finish_approval(pool, id, ok, &result_text)
        .await
        .map_err(|_| "Internal error.".to_string())?;

    store::get_approval(pool, id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| "Internal error.".to_string())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_create_calendar_event<F, Fut>(
    pool: &SqlitePool,
    approval_id: i64,
    approval_digest: &str,
    args: &Value,
    now: OffsetDateTime,
    calendar_write_enabled: bool,
    api_base: &str,
    send: F,
) -> Result<String, String>
where
    F: FnOnce(String, String, Value) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    if !calendar_write_enabled {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let ev = tools::validate_create_calendar_event(args, now)?;
    let cal = check_writable_calendar(pool, &ev.account_id, &ev.calendar_id).await?;
    if !cal.scopes.iter().any(|s| s == scopes::CALENDAR_EVENTS) {
        return Err(RECONNECT_CALENDAR_MSG.to_string());
    }
    let event_id = calendar_event_id(approval_id, approval_digest);
    let url =
        calendar::create_event_url(api_base, &ev.calendar_id, !ev.attendees.is_empty(), ev.meet);
    let body = calendar::create_event_body(&calendar::NewEvent {
        id: &event_id,
        title: &ev.title,
        start: &ev.start,
        end: &ev.end,
        all_day: ev.all_day,
        location: ev.location.as_deref(),
        description: ev.description.as_deref(),
        attendees: &ev.attendees,
        meet: ev.meet,
    });
    match send(ev.account_id, url, body).await {
        Ok(_) => Ok(format!(
            "Created calendar event \"{}\" (id {event_id}).",
            clean_text(&ev.title)
        )),
        Err(GoogleError::Api(409)) => Ok(format!(
            "Calendar event \"{}\" already existed (id {event_id}).",
            clean_text(&ev.title)
        )),
        Err(GoogleError::Forbidden) => Err(RECONNECT_CALENDAR_MSG.to_string()),
        Err(GoogleError::Network | GoogleError::Server | GoogleError::Malformed) => {
            Err(MAY_HAVE_BEEN_CREATED_MSG.to_string())
        }
        Err(e) => Err(crate::commands::google::map_google_err(e).to_string()),
    }
}

pub(crate) fn map_jira_get_err(e: JiraError) -> String {
    match e {
        JiraError::BadRequest => JIRA_BAD_REQUEST_MSG.to_string(),
        JiraError::Forbidden => JIRA_FORBIDDEN_MSG.to_string(),
        JiraError::NotFound => JIRA_NOT_FOUND_MSG.to_string(),
        JiraError::Auth => crate::commands::CmdError::JiraAuth.to_string(),
        JiraError::RateLimited(_) => crate::commands::CmdError::RateLimited.to_string(),
        JiraError::Network | JiraError::Server => JIRA_UNREACHABLE_MSG.to_string(),
        JiraError::Api | JiraError::Malformed => crate::commands::CmdError::JiraApi.to_string(),
    }
}

pub(crate) fn map_jira_post_err(e: JiraError) -> String {
    match e {
        JiraError::BadRequest => JIRA_BAD_REQUEST_MSG.to_string(),
        JiraError::Forbidden => JIRA_FORBIDDEN_MSG.to_string(),
        JiraError::NotFound => JIRA_NOT_FOUND_MSG.to_string(),
        JiraError::Auth => crate::commands::CmdError::JiraAuth.to_string(),
        JiraError::RateLimited(_) => crate::commands::CmdError::RateLimited.to_string(),
        JiraError::Network | JiraError::Server | JiraError::Malformed => {
            JIRA_MAY_HAVE_BEEN_SENT_MSG.to_string()
        }
        JiraError::Api => crate::commands::CmdError::JiraApi.to_string(),
    }
}

pub(crate) async fn run_add_jira_comment<F, Fut>(
    pool: &SqlitePool,
    args: &Value,
    jira_enabled: bool,
    send: F,
) -> Result<String, String>
where
    F: FnOnce(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
{
    if !jira_enabled {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let (key, text) = tools::validate_jira_comment(args)?;
    jdb::cached_ticket_for_key(pool, &key)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| JIRA_UNKNOWN_KEY_MSG.to_string())?;
    let body = json!({ "body": adf::plain_text_to_adf(&text) });
    send(JiraRequest::post(
        format!("/rest/api/3/issue/{key}/comment"),
        body,
    ))
    .await
    .map_err(map_jira_post_err)?;
    Ok(format!("Commented on Jira {key}."))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_move_jira_issue<F, Fut>(
    pool: &SqlitePool,
    site: &str,
    generation: &AtomicU64,
    rate_limited_until: &AtomicU64,
    args: &Value,
    jira_enabled: bool,
    send: F,
) -> Result<String, String>
where
    F: Fn(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
{
    if !jira_enabled {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let mv = tools::validate_move_jira_issue(args)?;
    let ticket = jdb::cached_ticket_for_key(pool, &mv.key)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| JIRA_UNKNOWN_KEY_MSG.to_string())?;
    let raw_transitions = send(JiraRequest::get(format!(
        "/rest/api/3/issue/{}/transitions",
        mv.key
    )))
    .await
    .map_err(map_jira_get_err)?;
    let transitions =
        jira::issues::parse_transitions(&raw_transitions).map_err(map_jira_get_err)?;
    let still_valid = transitions
        .iter()
        .any(|t| t.id == mv.transition_id && t.to_status == mv.to_status);
    if !still_valid {
        return Err(JIRA_TICKET_CHANGED_MSG.to_string());
    }
    let body = json!({ "transition": { "id": mv.transition_id } });
    send(JiraRequest::post(
        format!("/rest/api/3/issue/{}/transitions", mv.key),
        body,
    ))
    .await
    .map_err(map_jira_post_err)?;
    // The move already succeeded in Jira; a failed cache refresh must not report failure.
    let _ = crate::commands::jira::get_jira_issue_detail_logic(
        pool,
        site,
        generation,
        rate_limited_until,
        &ticket.id,
        &send,
    )
    .await;
    Ok(format!(
        "Moved Jira {} to \"{}\".",
        mv.key,
        clean_text(&mv.to_status)
    ))
}

pub(crate) async fn run_reschedule_task<M, F, Fut>(
    pool: &SqlitePool,
    args: &Value,
    now: OffsetDateTime,
    source_active: M,
    apply: F,
) -> Result<String, String>
where
    M: FnOnce(ModuleId) -> bool,
    F: FnOnce(String, String, String) -> Fut,
    Fut: Future<Output = Result<String, String>>,
{
    let (source, id, day) = tools::validate_reschedule(args, now)?;
    let module =
        tools::reschedule_source_module(&source).ok_or_else(|| "Invalid arguments.".to_string())?;
    if !source_active(module) {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let target = lookup_reschedule_target(pool, &source, &id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| TASK_NOT_FOUND_MSG.to_string())?;
    if matches!(target.state_type.as_str(), "completed" | "canceled") {
        return Err(TASK_NOT_FOUND_MSG.to_string());
    }
    let date_str = day.to_string();
    let identifier = apply(source, id, date_str.clone()).await?;
    Ok(format!("Moved {} to {date_str}.", clean_text(&identifier)))
}

fn task_module_from_payload(payload: &str) -> Option<ModuleId> {
    let val: Value = serde_json::from_str(payload).ok()?;
    let source = val.get("source")?.as_str()?;
    tasks::task_source_module(source)
}

pub(crate) async fn run_create_task<M, LO, LOF, GL, GLF, AL, ALF, AG, AGF>(
    args: &Value,
    source_active: M,
    load_linear_opts: LO,
    load_google_lists: GL,
    apply_linear: AL,
    apply_google: AG,
) -> Result<String, String>
where
    M: FnOnce(ModuleId) -> bool,
    LO: FnOnce() -> LOF,
    LOF: Future<Output = Result<tasks::LinearOptionsData, String>>,
    GL: FnOnce() -> GLF,
    GLF: Future<Output = Result<Vec<tasks::OptionItem>, String>>,
    AL: FnOnce(crate::linear::issues::CreateIssueInput) -> ALF,
    ALF: Future<Output = Result<String, String>>,
    AG: FnOnce(crate::commands::google_tasks::CreateTaskInput) -> AGF,
    AGF: Future<Output = Result<String, String>>,
{
    let req = tasks::validate_create_task(args)?;
    let module =
        tasks::task_source_module(&req.source).ok_or_else(|| "Invalid arguments.".to_string())?;
    if !source_active(module) {
        return Err(MODULE_OFF_MSG.to_string());
    }
    match req.source.as_str() {
        "linear" => {
            let team_id = req
                .team_id
                .as_deref()
                .ok_or_else(|| "Missing field \"teamId\".".to_string())?;
            let opts = load_linear_opts().await?;
            tasks::check_linear_team_fields(
                &opts,
                team_id,
                req.state_id.as_deref(),
                None,
                req.assignee_id.as_deref(),
                req.label_ids.as_deref(),
                req.project_id.as_deref(),
            )?;
            let input = tasks::to_linear_create_input(&req)?;
            let identifier = apply_linear(input).await?;
            Ok(format!("Created Linear task {}.", clean_text(&identifier)))
        }
        "google-tasks" => {
            let lists = load_google_lists().await?;
            let list = tasks::check_google_list(&lists, req.list_id.as_deref())?;
            let input = tasks::to_google_create_input(&req, list.id.clone());
            let identifier = apply_google(input).await?;
            Ok(format!(
                "Created Google Tasks task {}.",
                clean_text(&identifier)
            ))
        }
        _ => Err("Invalid arguments.".to_string()),
    }
}

pub(crate) async fn run_edit_task<M, LO, LOF, AL, ALF, AG, AGF>(
    pool: &SqlitePool,
    args: &Value,
    source_active: M,
    load_linear_opts: LO,
    apply_linear: AL,
    apply_google: AG,
) -> Result<String, String>
where
    M: FnOnce(ModuleId) -> bool,
    LO: FnOnce() -> LOF,
    LOF: Future<Output = Result<tasks::LinearOptionsData, String>>,
    AL: FnOnce(String, crate::linear::issues::UpdateIssuePatch) -> ALF,
    ALF: Future<Output = Result<String, String>>,
    AG: FnOnce(String, crate::google::tasks::TaskPatch) -> AGF,
    AGF: Future<Output = Result<String, String>>,
{
    let req = tasks::validate_edit_task(args)?;
    let module =
        tasks::task_source_module(&req.source).ok_or_else(|| "Invalid arguments.".to_string())?;
    if !source_active(module) {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let cached = tasks::lookup_task(pool, &req.source, &req.id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| TASK_NOT_FOUND_MSG.to_string())?;
    match req.source.as_str() {
        "linear" => {
            let team_id = cached
                .team_id
                .as_deref()
                .ok_or_else(|| TASK_NOT_FOUND_MSG.to_string())?;
            let needs_opts = req.state_id.is_some()
                || req.done.is_some()
                || matches!(req.assignee_id, Some(Some(_)))
                || req.label_ids.as_ref().is_some_and(|l| !l.is_empty())
                || matches!(req.project_id, Some(Some(_)));
            let resolved_state_id = if needs_opts {
                let opts = load_linear_opts().await?;
                let names = tasks::check_linear_team_fields(
                    &opts,
                    team_id,
                    req.state_id.as_deref(),
                    req.done,
                    req.assignee_id.as_ref().and_then(|o| o.as_deref()),
                    req.label_ids.as_deref(),
                    req.project_id.as_ref().and_then(|o| o.as_deref()),
                )?;
                names.state_id
            } else {
                None
            };
            let patch = tasks::to_linear_update_patch(&req, resolved_state_id);
            let identifier = apply_linear(cached.id, patch).await?;
            Ok(format!("Updated Linear task {}.", clean_text(&identifier)))
        }
        "google-tasks" => {
            let patch = tasks::to_google_update_patch(&req);
            let identifier = apply_google(cached.id, patch).await?;
            Ok(format!(
                "Updated Google Tasks task {}.",
                clean_text(&identifier)
            ))
        }
        _ => Err("Invalid arguments.".to_string()),
    }
}

pub(crate) async fn run_delete_task_item<M, F, Fut>(
    pool: &SqlitePool,
    args: &Value,
    source_active: M,
    apply: F,
) -> Result<String, String>
where
    M: FnOnce(ModuleId) -> bool,
    F: FnOnce(String, String) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let req = tasks::validate_delete_task(args)?;
    let module =
        tasks::task_source_module(&req.source).ok_or_else(|| "Invalid arguments.".to_string())?;
    if !source_active(module) {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let cached = tasks::lookup_task(pool, &req.source, &req.id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| TASK_NOT_FOUND_MSG.to_string())?;
    apply(cached.source.clone(), cached.id).await?;
    Ok(format!(
        "Deleted {} task {}.",
        tasks::source_display_name(&cached.source),
        clean_text(&cached.identifier)
    ))
}

pub(crate) async fn run_comment_on_linear_issue<F, Fut>(
    pool: &SqlitePool,
    args: &Value,
    linear_active: bool,
    apply: F,
) -> Result<String, String>
where
    F: FnOnce(String, String, Option<String>) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    if !linear_active {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let req = tasks::validate_comment(args)?;
    let cached = tasks::lookup_task(pool, "linear", &req.id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| TASK_NOT_FOUND_MSG.to_string())?;
    apply(cached.id, req.body, req.reply_to).await?;
    Ok(format!(
        "Commented on Linear task {}.",
        clean_text(&cached.identifier)
    ))
}

pub(crate) async fn run_complete_reminder<F, Fut>(
    pool: &SqlitePool,
    args: &Value,
    llm_active: bool,
    apply: F,
) -> Result<String, String>
where
    F: FnOnce(i64) -> Fut,
    Fut: Future<Output = Result<bool, String>>,
{
    if !llm_active {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let rem = tasks::approved_reminder(pool, args, true).await?;
    if !apply(rem.id).await? {
        return Err(tasks::REMINDER_NOT_FOUND_MSG.to_string());
    }
    Ok(format!(
        "Completed reminder #{}: \"{}\".",
        rem.id,
        clean_text(&rem.text)
    ))
}

fn outgoing(args: &Value) -> Result<crate::google::gmail_send::Outgoing, String> {
    serde_json::from_value(args.clone()).map_err(|_| "Invalid arguments.".to_string())
}

fn jira_ticket(args: &Value) -> Result<crate::jira::create::Ticket, String> {
    serde_json::from_value(args.clone()).map_err(|_| "Invalid arguments.".to_string())
}

fn jira_move(args: &Value) -> Result<crate::jira::create::Move, String> {
    serde_json::from_value(args.clone()).map_err(|_| "Invalid arguments.".to_string())
}

/// Creates the approved ticket. One that lands in the backlog gets a second
/// card, which moves it onto the board only if the owner approves that too.
pub(crate) async fn run_create_jira_ticket<F, Fut>(
    pool: &SqlitePool,
    ticket: &crate::jira::create::Ticket,
    now: &str,
    send: F,
) -> Result<String, String>
where
    F: Fn(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
{
    let mut created = crate::jira::create::create(ticket, send).await?;
    if let (true, Some(board_id)) = (created.in_backlog, ticket.board_id) {
        let next = json!({ "key": created.key, "boardId": board_id, "board": ticket.board });
        // The ticket exists either way, so a card that can't be saved is no failure.
        if Box::pin(propose(pool, "move_jira_to_board", &next, now))
            .await
            .is_ok()
        {
            created
                .message
                .push_str(" A card to move it onto the board is waiting for you.");
        }
    }
    Ok(created.message)
}

fn chat_message(args: &Value) -> Result<crate::google::chat_send::Message, String> {
    serde_json::from_value(args.clone()).map_err(|_| "Invalid arguments.".to_string())
}

/// A calendar change and a delete must not be approved as each other.
fn event_action(kind: &str, args: &Value) -> Result<crate::google::calendar_edit::Action, String> {
    let action: crate::google::calendar_edit::Action =
        serde_json::from_value(args.clone()).map_err(|_| "Invalid arguments.".to_string())?;
    if action.changes.is_some() != (kind == "update_calendar_event") {
        return Err("Invalid arguments.".to_string());
    }
    Ok(action)
}

fn archive(args: &Value) -> Result<crate::assistant::mail_actions::Archive, String> {
    serde_json::from_value(args.clone()).map_err(|_| "Invalid arguments.".to_string())
}

pub(crate) const MAY_HAVE_BEEN_SENT_MSG: &str = "May have been sent. Check Sent mail.";
const RECONNECT_GMAIL_MSG: &str =
    "Sign in to that Google account again in Settings to let Astryn send mail.";

/// Sends the approved email once. An unclear failure is never tried again.
pub(crate) async fn run_send_mail<F, Fut>(
    pool: &SqlitePool,
    args: &Value,
    enabled: bool,
    send: F,
) -> Result<String, String>
where
    F: FnOnce(String, String, Value) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    if !enabled {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let mail = outgoing(args)?;
    let body = mail.send_body()?;
    let account = crate::db::google::load_account(pool, &mail.account_id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .filter(|a| a.services.contains(&ModuleId::Gmail))
        .ok_or_else(|| "That Gmail account isn't connected any more.".to_string())?;
    if !account.scopes.iter().any(|s| s == scopes::GMAIL_MODIFY) {
        return Err(RECONNECT_GMAIL_MSG.to_string());
    }
    if !account
        .email
        .is_some_and(|e| e.eq_ignore_ascii_case(&mail.from))
    {
        return Err("The sending account changed. Ask again.".to_string());
    }
    let url = crate::google::gmail_send::send_url();
    match send(mail.account_id.clone(), url, body).await {
        Ok(_) => Ok(format!("Sent to {}.", mail.to.join(", "))),
        Err(GoogleError::Forbidden) => Err(RECONNECT_GMAIL_MSG.to_string()),
        Err(GoogleError::Network | GoogleError::Server | GoogleError::Malformed) => {
            Err(MAY_HAVE_BEEN_SENT_MSG.to_string())
        }
        Err(e) => Err(crate::commands::google::map_google_err(e).to_string()),
    }
}

/// Adds an approved reminder. One whose time passed while it waited alerts at
/// once: the owner approved that text and time.
pub(crate) async fn run_set_reminder(
    pool: &SqlitePool,
    args: &Value,
    llm_active: bool,
    now: &str,
) -> Result<String, String> {
    if !llm_active {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let text = args.get("text").and_then(Value::as_str);
    let due_at = args.get("dueAt").and_then(Value::as_str);
    let (Some(text), Some(due_at)) = (text, due_at) else {
        return Err("Invalid arguments.".to_string());
    };
    let id = store::add_reminder(pool, text, due_at, now)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    Ok(format!("Set reminder #{id}: \"{}\".", clean_text(text)))
}

pub(crate) async fn run_reopen_reminder(
    pool: &SqlitePool,
    args: &Value,
    llm_active: bool,
    now: &str,
) -> Result<String, String> {
    if !llm_active {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let rem = tasks::approved_reminder(pool, args, false).await?;
    if !store::reopen_reminder(pool, rem.id, now)
        .await
        .map_err(|_| "Internal error.".to_string())?
    {
        return Err(tasks::REMINDER_NOT_DONE_MSG.to_string());
    }
    Ok(format!(
        "Reopened reminder #{}: \"{}\".",
        rem.id,
        clean_text(&rem.text)
    ))
}

pub(crate) async fn run_delete_reminder<F, Fut>(
    pool: &SqlitePool,
    args: &Value,
    llm_active: bool,
    apply: F,
) -> Result<String, String>
where
    F: FnOnce(i64) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    if !llm_active {
        return Err(MODULE_OFF_MSG.to_string());
    }
    let rem = tasks::approved_reminder(pool, args, false).await?;
    apply(rem.id).await?;
    Ok(format!(
        "Deleted reminder #{}: \"{}\".",
        rem.id,
        clean_text(&rem.text)
    ))
}

pub async fn approve(
    app: &AppHandle,
    id: i64,
    expected_digest: &str,
) -> Result<ApprovalRow, String> {
    let state = app.state::<AppState>();
    let now = OffsetDateTime::now_utc();
    let app_for_run = app.clone();
    let app_for_sync = app.clone();
    let pool_for_mem = state.pool.clone();
    let pool_for_cal = state.pool.clone();
    let pool_for_jira = state.pool.clone();
    let pool_for_session = state.pool.clone();
    let pool_for_pr = state.pool.clone();
    let pool_for_reschedule = state.pool.clone();
    let pool_for_tasks = state.pool.clone();
    let pool_for_knowledge = state.pool.clone();
    let pool_for_skills = state.pool.clone();
    let now_for_reminder = calendar::format_instant(now);
    let now_for_mem = calendar::format_instant(now);
    let calendar_write_on = engine::load_settings(&state.pool)
        .await
        .is_ok_and(|s| s.calendar_write);
    let cal_enabled = state.module_active(ModuleId::GoogleCalendar) && calendar_write_on;
    let jira_ready = crate::commands::jira::jira_connected(&state).await;
    let linear_on = state.module_active(ModuleId::Linear);
    let google_tasks_on = state.module_active(ModuleId::GoogleTasks);
    let llm_on = state.module_active(ModuleId::Llm);
    let files_on = state.module_active(ModuleId::Files);
    let gmail_on = tools::gmail_write_active(&state).await;
    let chat_on = tools::chat_write_active(&state).await;
    let peeked_task_module = store::get_approval(&state.pool, id)
        .await
        .ok()
        .flatten()
        .filter(|r| {
            matches!(
                r.kind.as_str(),
                "create_task" | "edit_task" | "delete_task_item"
            )
        })
        .and_then(|r| task_module_from_payload(&r.payload));
    let digest_for_run = expected_digest.to_string();
    let res = approve_inner(
        &state.pool,
        id,
        expected_digest,
        now,
        |kind| match kind {
            "propose_memory" => true,
            "start_coding_session" => true,
            "open_pull_request" => true,
            "reschedule_task" => true,
            "save_knowledge_page" => true,
            "save_skill" => true,
            "create_calendar_event" => cal_enabled,
            "add_jira_comment" | "move_jira_issue" => jira_ready,
            "create_task" | "edit_task" | "delete_task_item" => match peeked_task_module {
                Some(ModuleId::Linear) => linear_on,
                Some(ModuleId::GoogleTasks) => google_tasks_on,
                _ => false,
            },
            "comment_on_linear_issue" => linear_on,
            "set_reminder" | "complete_reminder" | "reopen_reminder" | "delete_reminder" => llm_on,
            "add_container_package" => files_on,
            "send_mail" | "reply_mail" | "archive_mail" => gmail_on,
            "update_calendar_event" | "delete_calendar_event" => cal_enabled,
            "send_chat_message" => chat_on,
            "create_jira_ticket" | "move_jira_to_board" => jira_ready,
            _ => agent_tools::tools::find(&state, kind).is_some(),
        },
        |kind, value| async move {
            if kind == "propose_memory" {
                let text = value
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Invalid arguments.".to_string())?;
                match store::add_memory(&pool_for_mem, text, &now_for_mem)
                    .await
                    .map_err(|_| "Internal error.".to_string())?
                {
                    Some(mem_id) => Ok(format!("Saved memory #{mem_id}.")),
                    None => Err(MEMORY_FULL_MSG.to_string()),
                }
            } else if kind == "create_calendar_event" {
                let msg = run_create_calendar_event(
                    &pool_for_cal,
                    id,
                    &digest_for_run,
                    &value,
                    now,
                    calendar_write_on,
                    calendar::API,
                    |account_id, url, body| async move {
                        let handle = app_for_run.state::<AppState>().google.account(&account_id);
                        handle
                            .send_json(reqwest::Method::POST, &url, Some(&body))
                            .await
                    },
                )
                .await?;
                tauri::async_runtime::spawn(async move {
                    let st = app_for_sync.state::<AppState>();
                    let _ = crate::commands::google::sync_google_calendar_live(&st).await;
                });
                Ok(msg)
            } else if kind == "add_jira_comment" {
                let st = app_for_run.state::<AppState>();
                let conn =
                    crate::commands::jira::load_conn(st.jira.credentials.clone(), &pool_for_jira)
                        .await
                        .map_err(|_| JIRA_NOT_CONNECTED_MSG.to_string())?;
                let client = st.jira.client.clone();
                let app_call = app_for_run.clone();
                run_add_jira_comment(&pool_for_jira, &value, jira_ready, |req| async move {
                    let res = client.call(&conn, req).await;
                    if let Err(JiraError::RateLimited(secs)) = &res {
                        crate::commands::jira::arm_rate_limit(
                            *secs,
                            &app_call.state::<AppState>().jira.rate_limited_until,
                        );
                    }
                    res
                })
                .await
            } else if kind == "move_jira_issue" {
                let st = app_for_run.state::<AppState>();
                let conn =
                    crate::commands::jira::load_conn(st.jira.credentials.clone(), &pool_for_jira)
                        .await
                        .map_err(|_| JIRA_NOT_CONNECTED_MSG.to_string())?;
                let site = conn.site.clone();
                let client = st.jira.client.clone();
                let app_call = app_for_run.clone();
                run_move_jira_issue(
                    &pool_for_jira,
                    &site,
                    &st.jira.generation,
                    &st.jira.rate_limited_until,
                    &value,
                    jira_ready,
                    move |req| {
                        let client = client.clone();
                        let conn = conn.clone();
                        let app_call = app_call.clone();
                        async move {
                            let res = client.call(&conn, req).await;
                            if let Err(JiraError::RateLimited(secs)) = &res {
                                crate::commands::jira::arm_rate_limit(
                                    *secs,
                                    &app_call.state::<AppState>().jira.rate_limited_until,
                                );
                            }
                            res
                        }
                    },
                )
                .await
            } else if kind == "start_coding_session" {
                let app_on_end = app_for_run.clone();
                let launcher = std::sync::Arc::new(sessions::SystemLauncher);
                let msg = sessions::run_start_coding_session(
                    &pool_for_session,
                    &value,
                    now,
                    launcher,
                    Some(Box::new(move || {
                        let _ = app_on_end.emit(sessions::SESSIONS_CHANGED_EVENT, ());
                    })),
                )
                .await?;
                let _ = app_for_run.emit(sessions::SESSIONS_CHANGED_EVENT, ());
                Ok(msg)
            } else if kind == "open_pull_request" {
                let gitlab = {
                    let st = app_for_run.state::<AppState>();
                    let is_gitlab = value.get("hostKind").and_then(Value::as_str) == Some("gitlab");
                    let connection = if is_gitlab && st.module_active(ModuleId::Gitlab) {
                        let _g = st.gitlab.lock.lock().await;
                        match crate::commands::gitlab::load_connection(
                            st.secret_store.clone(),
                            &pool_for_pr,
                        )
                        .await
                        {
                            Ok(conn) => Some(conn),
                            Err(crate::commands::CmdError::GitlabNotConfigured) => None,
                            Err(e) => return Err(e.to_string()),
                        }
                    } else {
                        None
                    };
                    pull_request::SystemGitlabMrClient::new(connection, st.gitlab.client.clone())
                };
                pull_request::run_open_pull_request(&pool_for_pr, &value, &gitlab).await
            } else if kind == "reschedule_task" {
                let app_for_emit = app_for_run.clone();
                let app_for_apply = app_for_run.clone();
                let active_flags = {
                    let st = app_for_run.state::<AppState>();
                    (
                        st.module_active(ModuleId::Linear),
                        st.module_active(ModuleId::GoogleTasks),
                        st.module_active(ModuleId::LocalTasks),
                    )
                };
                let msg = run_reschedule_task(
                    &pool_for_reschedule,
                    &value,
                    now,
                    |m| match m {
                        ModuleId::Linear => active_flags.0,
                        ModuleId::GoogleTasks => active_flags.1,
                        ModuleId::LocalTasks => active_flags.2,
                        _ => false,
                    },
                    |source, task_id, date_str| async move {
                        let patch_val = json!({ "dueDate": date_str });
                        match source.as_str() {
                            "linear" => {
                                let patch: crate::linear::issues::UpdateIssuePatch =
                                    serde_json::from_value(patch_val)
                                        .map_err(|_| "Internal error.".to_string())?;
                                let updated = crate::commands::update_issue(
                                    app_for_apply.state(),
                                    task_id,
                                    patch,
                                )
                                .await
                                .map_err(|e| e.to_string())?;
                                Ok(updated.identifier)
                            }
                            "google-tasks" => {
                                let patch: crate::google::tasks::TaskPatch =
                                    serde_json::from_value(patch_val)
                                        .map_err(|_| "Internal error.".to_string())?;
                                let updated = crate::commands::google_tasks::update_google_task(
                                    app_for_apply.state(),
                                    task_id,
                                    patch,
                                )
                                .await
                                .map_err(|e| e.to_string())?;
                                Ok(updated.identifier)
                            }
                            "local-tasks" => {
                                let patch: crate::local_tasks::db::TaskPatch =
                                    serde_json::from_value(patch_val)
                                        .map_err(|_| "Internal error.".to_string())?;
                                let updated = crate::commands::local_tasks::update_local_task(
                                    app_for_apply.state(),
                                    task_id,
                                    patch,
                                )
                                .await
                                .map_err(|e| e.to_string())?;
                                Ok(updated.identifier)
                            }
                            _ => Err("Invalid arguments.".to_string()),
                        }
                    },
                )
                .await?;
                let _ = app_for_emit.emit("agent-data-changed", ());
                Ok(msg)
            } else if kind == "create_task" {
                let app_for_emit = app_for_run.clone();
                let app_for_opts = app_for_run.clone();
                let app_for_linear = app_for_run.clone();
                let app_for_google = app_for_run.clone();
                let pool_for_google = pool_for_tasks.clone();
                let msg = run_create_task(
                    &value,
                    |m| match m {
                        ModuleId::Linear => linear_on,
                        ModuleId::GoogleTasks => google_tasks_on,
                        _ => false,
                    },
                    move || async move {
                        let st = app_for_opts.state::<AppState>();
                        tasks::load_linear_options(&st).await
                    },
                    move || async move { tasks::load_google_lists(&pool_for_google).await },
                    move |input| async move {
                        let created = crate::commands::create_issue(app_for_linear.state(), input)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(created.identifier)
                    },
                    move |input| async move {
                        let created = crate::commands::google_tasks::create_google_task(
                            app_for_google.state(),
                            input,
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                        Ok(created.identifier)
                    },
                )
                .await?;
                let _ = app_for_emit.emit("agent-data-changed", ());
                Ok(msg)
            } else if kind == "edit_task" {
                let app_for_emit = app_for_run.clone();
                let app_for_opts = app_for_run.clone();
                let app_for_linear = app_for_run.clone();
                let app_for_google = app_for_run.clone();
                let msg = run_edit_task(
                    &pool_for_tasks,
                    &value,
                    |m| match m {
                        ModuleId::Linear => linear_on,
                        ModuleId::GoogleTasks => google_tasks_on,
                        _ => false,
                    },
                    move || async move {
                        let st = app_for_opts.state::<AppState>();
                        tasks::load_linear_options(&st).await
                    },
                    move |task_id, patch| async move {
                        let updated =
                            crate::commands::update_issue(app_for_linear.state(), task_id, patch)
                                .await
                                .map_err(|e| e.to_string())?;
                        Ok(updated.identifier)
                    },
                    move |task_id, patch| async move {
                        let updated = crate::commands::google_tasks::update_google_task(
                            app_for_google.state(),
                            task_id,
                            patch,
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                        Ok(updated.identifier)
                    },
                )
                .await?;
                let _ = app_for_emit.emit("agent-data-changed", ());
                Ok(msg)
            } else if kind == "delete_task_item" {
                let app_for_emit = app_for_run.clone();
                let app_for_apply = app_for_run.clone();
                let msg = run_delete_task_item(
                    &pool_for_tasks,
                    &value,
                    |m| match m {
                        ModuleId::Linear => linear_on,
                        ModuleId::GoogleTasks => google_tasks_on,
                        _ => false,
                    },
                    move |source, task_id| async move {
                        match source.as_str() {
                            "linear" => {
                                crate::commands::delete_issue(app_for_apply.state(), task_id)
                                    .await
                                    .map_err(|e| e.to_string())
                            }
                            "google-tasks" => crate::commands::google_tasks::delete_google_task(
                                app_for_apply.state(),
                                task_id,
                            )
                            .await
                            .map_err(|e| e.to_string()),
                            _ => Err("Invalid arguments.".to_string()),
                        }
                    },
                )
                .await?;
                let _ = app_for_emit.emit("agent-data-changed", ());
                Ok(msg)
            } else if kind == "comment_on_linear_issue" {
                let app_for_emit = app_for_run.clone();
                let app_for_apply = app_for_run.clone();
                let msg = run_comment_on_linear_issue(
                    &pool_for_tasks,
                    &value,
                    linear_on,
                    move |issue_id, body, reply_to| async move {
                        if let Some(ref target_comment_id) = reply_to {
                            let st = app_for_apply.state::<AppState>();
                            match crate::commands::get_issue_detail_logic(
                                st.credentials.clone(),
                                st.linear.clone(),
                                &st.pool,
                                issue_id.clone(),
                            )
                            .await
                            {
                                Ok(crate::commands::IssueDetailResult::Live { detail }) => {
                                    if !detail.comments.iter().any(|c| c.id == *target_comment_id) {
                                        return Err(tasks::REPLY_NOT_FOUND_MSG.to_string());
                                    }
                                }
                                Ok(crate::commands::IssueDetailResult::Cache { .. }) | Err(_) => {
                                    return Err(tasks::REPLY_CHECK_FAILED_MSG.to_string());
                                }
                            }
                        }
                        crate::commands::create_comment(
                            app_for_apply.state(),
                            issue_id,
                            body,
                            reply_to,
                        )
                        .await
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                    },
                )
                .await?;
                let _ = app_for_emit.emit("agent-data-changed", ());
                Ok(msg)
            } else if kind == "complete_reminder" {
                let app_for_emit = app_for_run.clone();
                let app_for_apply = app_for_run.clone();
                let msg = run_complete_reminder(
                    &pool_for_tasks,
                    &value,
                    llm_on,
                    move |rem_id| async move {
                        let st = app_for_apply.state::<AppState>();
                        crate::commands::assistant::complete_assistant_reminder_logic(&st, rem_id)
                            .await
                            .map_err(|e| e.to_string())
                    },
                )
                .await?;
                let _ = app_for_emit.emit("agent-data-changed", ());
                Ok(msg)
            } else if kind == "send_mail" || kind == "reply_mail" {
                let app_call = app_for_run.clone();
                run_send_mail(
                    &pool_for_mem,
                    &value,
                    gmail_on,
                    |account_id, url, body| async move {
                        app_call
                            .state::<AppState>()
                            .google
                            .account(&account_id)
                            .send_json(reqwest::Method::POST, &url, Some(&body))
                            .await
                    },
                )
                .await
            } else if kind == "update_calendar_event" || kind == "delete_calendar_event" {
                if !cal_enabled {
                    return Err(MODULE_OFF_MSG.to_string());
                }
                let action = event_action(&kind, &value)?;
                let handle = app_for_run
                    .state::<AppState>()
                    .google
                    .account(&action.account_id);
                let get = handle.clone();
                let done = crate::google::calendar_edit::run(
                    &action,
                    |url| async move { get.get_json(&url).await },
                    |method, url, body| async move {
                        handle.send_json(method, &url, body.as_ref()).await
                    },
                )
                .await;
                let _ = app_for_run.emit("agent-data-changed", ());
                done
            } else if kind == "create_jira_ticket" || kind == "move_jira_to_board" {
                if !jira_ready {
                    return Err(MODULE_OFF_MSG.to_string());
                }
                let state = app_for_run.state::<AppState>();
                let call = |req| crate::commands::jira::jira_call(&state, req);
                if kind == "move_jira_to_board" {
                    return jira_move(&value)?.run(call).await;
                }
                let done = run_create_jira_ticket(
                    &pool_for_mem,
                    &jira_ticket(&value)?,
                    &now_for_mem,
                    call,
                )
                .await;
                let _ = app_for_run.emit(APPROVALS_CHANGED_EVENT, ());
                done
            } else if kind == "send_chat_message" {
                if !chat_on {
                    return Err(MODULE_OFF_MSG.to_string());
                }
                let message = chat_message(&value)?;
                let account = crate::db::google::load_account(&pool_for_mem, &message.account_id)
                    .await
                    .map_err(|_| "Internal error.".to_string())?
                    .filter(|a| a.services.contains(&ModuleId::GoogleChat))
                    .ok_or_else(|| "That account isn't connected any more.".to_string())?;
                if !account.scopes.iter().any(|s| s == scopes::CHAT_CREATE) {
                    return Err(
                        "Sign in to that Google account again in Settings to let Astryn send messages."
                            .to_string(),
                    );
                }
                let handle = app_for_run.state::<AppState>().google.account(&account.id);
                message
                    .send(|url, body| async move {
                        handle
                            .send_json(reqwest::Method::POST, &url, Some(&body))
                            .await
                    })
                    .await
            } else if kind == "archive_mail" {
                if !gmail_on {
                    return Err(MODULE_OFF_MSG.to_string());
                }
                let account_id = value
                    .get("accountId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Invalid arguments.".to_string())?;
                let handle = app_for_run.state::<AppState>().google.account(account_id);
                let done = crate::assistant::mail_actions::run_archive(
                    &pool_for_mem,
                    &value,
                    |url, body| {
                        let handle = handle.clone();
                        async move {
                            handle
                                .send_json(reqwest::Method::POST, &url, Some(&body))
                                .await
                        }
                    },
                )
                .await;
                let _ = app_for_run.emit("agent-data-changed", ());
                done
            } else if kind == "add_container_package" {
                let package: crate::files::container::Package =
                    serde_json::from_value(value).map_err(|_| "Invalid arguments.".to_string())?;
                crate::files::container::add_package(&pool_for_mem, &package.name, &package.version)
                    .await
            } else if kind == "set_reminder" || kind == "reopen_reminder" {
                let msg = if kind == "set_reminder" {
                    run_set_reminder(&pool_for_tasks, &value, llm_on, &now_for_reminder).await?
                } else {
                    run_reopen_reminder(&pool_for_tasks, &value, llm_on, &now_for_reminder).await?
                };
                let _ = app_for_run.emit("agent-data-changed", ());
                Ok(msg)
            } else if kind == "delete_reminder" {
                let app_for_emit = app_for_run.clone();
                let app_for_apply = app_for_run.clone();
                let msg = run_delete_reminder(
                    &pool_for_tasks,
                    &value,
                    llm_on,
                    move |rem_id| async move {
                        crate::commands::assistant::delete_assistant_reminder(
                            app_for_apply.state(),
                            rem_id,
                        )
                        .await
                        .map_err(|e| e.to_string())
                    },
                )
                .await?;
                let _ = app_for_emit.emit("agent-data-changed", ());
                Ok(msg)
            } else if kind == "save_knowledge_page" {
                let payload = knowledge::validate_payload(&value)?;
                let msg = knowledge::save_page(&pool_for_knowledge, payload, now).await?;
                let app_for_index = app_for_run.clone();
                let now_for_index = now_for_mem.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = knowledge::refresh_index(&pool_for_knowledge, &now_for_index).await;
                    crate::commands::doc_search::spawn_embedding(&app_for_index);
                });
                Ok(msg)
            } else if kind == "save_skill" {
                let payload = skills::validate_payload(&value)?;
                skills::save_skill(&pool_for_skills, payload, now).await
            } else {
                agent_tools::tools::execute(&app_for_run, &kind, value).await
            }
        },
    )
    .await;
    if res.is_ok() || res.as_ref().err().is_some_and(|e| e == TOO_OLD_MSG) {
        let _ = app.emit(APPROVALS_CHANGED_EVENT, ());
    }
    res
}

pub(crate) async fn reject_inner(
    pool: &SqlitePool,
    id: i64,
    now: &str,
) -> Result<ApprovalRow, String> {
    let rejected = store::reject_approval(pool, id, now)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    if !rejected {
        let exists = store::get_approval(pool, id)
            .await
            .map_err(|_| "Internal error.".to_string())?
            .is_some();
        return Err(if exists {
            ALREADY_HANDLED_MSG.to_string()
        } else {
            NOT_FOUND_MSG.to_string()
        });
    }
    store::get_approval(pool, id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| "Internal error.".to_string())
}

pub async fn reject(app: &AppHandle, id: i64) -> Result<ApprovalRow, String> {
    let state = app.state::<AppState>();
    let now_str = calendar::format_instant(OffsetDateTime::now_utc());
    let row = reject_inner(&state.pool, id, &now_str).await?;
    let _ = app.emit(APPROVALS_CHANGED_EVENT, ());
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    async fn gmail_account(pool: &SqlitePool, scope: &str) {
        crate::db::google::upsert_account(
            pool,
            "a1",
            Some("me@x.example"),
            &[scope.to_string()],
            "2027-01-02T10:00:00Z",
        )
        .await
        .unwrap();
        crate::db::google::assign_service(pool, "a1", ModuleId::Gmail)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn an_email_is_sent_only_on_approval_and_once() {
        let (_dir, pool) = temp_pool().await;
        gmail_account(&pool, scopes::GMAIL_MODIFY).await;
        let now = "2027-01-02T10:00:00Z";
        let args = json!({
            "accountId": "a1", "from": "me@x.example", "to": ["ann@y.example"],
            "cc": ["bo@y.example"], "subject": "সভা", "body": "hi"
        });
        let (id, summary) = propose(&pool, "send_mail", &args, now).await.unwrap();
        assert_eq!(
            summary,
            "Send email from me@x.example to ann@y.example, cc bo@y.example: সভা"
        );
        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let sent = std::sync::Arc::new(AtomicU64::new(0));
        for attempt in 0..2 {
            let (pool_run, sent) = (pool.clone(), sent.clone());
            let done = approve_inner(
                &pool,
                id,
                &digest(&row.kind, &row.payload),
                OffsetDateTime::now_utc(),
                |_| true,
                |_, value| async move {
                    run_send_mail(&pool_run, &value, true, |_, url, body| async move {
                        assert!(url.ends_with("/messages/send"));
                        assert!(body["raw"].is_string());
                        sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Err(GoogleError::Network)
                    })
                    .await
                },
            )
            .await;
            if attempt == 0 {
                let row = done.unwrap();
                assert_eq!(row.result.as_deref(), Some(MAY_HAVE_BEEN_SENT_MSG));
            } else {
                assert!(done.is_err());
            }
        }
        assert_eq!(sent.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_email_is_refused_without_the_setting_or_the_permission() {
        let (_dir, pool) = temp_pool().await;
        gmail_account(&pool, scopes::GMAIL_READONLY).await;
        let args = json!({
            "accountId": "a1", "from": "me@x.example", "to": ["ann@y.example"],
            "subject": "s", "body": "hi"
        });
        let never = |_, _, _| async { panic!("nothing may be sent") };
        let off = run_send_mail(&pool, &args, false, never).await;
        assert_eq!(off.unwrap_err(), MODULE_OFF_MSG);
        let old = run_send_mail(&pool, &args, true, never).await;
        assert_eq!(old.unwrap_err(), RECONNECT_GMAIL_MSG);

        let now = "2027-01-02T10:00:00Z";
        let mut extra = args.clone();
        extra["bcc"] = json!(["evil@z.example"]);
        assert!(propose(&pool, "send_mail", &extra, now).await.is_err());
        assert!(propose(&pool, "reply_mail", &args, now).await.is_err());
    }

    #[tokio::test]
    async fn archiving_waits_for_approval_and_the_card_names_the_mail() {
        let (_dir, pool) = temp_pool().await;
        let now = "2027-01-02T10:00:00Z";
        let args = json!({
            "accountId": "a1", "account": "me@x.example",
            "threads": [{ "id": "t1", "from": "Ann", "subject": "Lunch" }]
        });
        let (id, summary) = propose(&pool, "archive_mail", &args, now).await.unwrap();
        assert_eq!(summary, "Archive \"Lunch\" from Ann in me@x.example");
        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        assert_eq!(row.status, "pending");

        let mut extra = args.clone();
        extra["action"] = json!("delete");
        assert!(propose(&pool, "archive_mail", &extra, now).await.is_err());
        let mut none = args.clone();
        none["threads"] = json!([]);
        assert!(propose(&pool, "archive_mail", &none, now).await.is_err());
    }

    #[tokio::test]
    async fn a_ticket_is_made_once_on_approval_and_a_backlog_landing_offers_a_move() {
        let (_dir, pool) = temp_pool().await;
        let now = "2027-01-02T10:00:00Z";
        let args = json!({
            "project": "APP", "issueTypeId": "1", "issueType": "Task",
            "summary": "Fix login", "boardId": 7, "board": "App board"
        });
        let (id, summary) = propose(&pool, "create_jira_ticket", &args, now)
            .await
            .unwrap();
        assert_eq!(summary, "Create Task in APP: Fix login");
        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let posts = Arc::new(AtomicUsize::new(0));
        for attempt in 0..2 {
            let (pool_run, posts) = (pool.clone(), posts.clone());
            let done = approve_inner(
                &pool,
                id,
                &digest(&row.kind, &row.payload),
                OffsetDateTime::now_utc(),
                |_| true,
                |_, value| async move {
                    run_create_jira_ticket(&pool_run, &jira_ticket(&value)?, now, |req| {
                        if req.path == "/rest/api/3/issue" {
                            posts.fetch_add(1, Ordering::SeqCst);
                        }
                        std::future::ready(Ok(json!({
                            "key": "APP-1", "issues": [{ "key": "APP-1" }]
                        })))
                    })
                    .await
                },
            )
            .await;
            assert_eq!(done.is_ok(), attempt == 0);
        }
        assert_eq!(posts.load(Ordering::SeqCst), 1);
        let moves: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM assistant_approvals
             WHERE kind = 'move_jira_to_board' AND status = 'pending'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(moves, 1);
    }

    #[tokio::test]
    async fn an_event_change_and_a_delete_cannot_stand_in_for_each_other() {
        let (_dir, pool) = temp_pool().await;
        let now = "2027-01-02T10:00:00Z";
        let delete = json!({
            "accountId": "a1", "account": "me@x.example", "calendarId": "c", "eventId": "e",
            "etag": "1", "event": "Lunch", "when": "today", "which": "only this one",
            "notified": ["ann@x.example"]
        });
        let (_, summary) = propose(&pool, "delete_calendar_event", &delete, now)
            .await
            .unwrap();
        assert_eq!(
            summary,
            "Delete \"Lunch\" (today), only this one. Notifies ann@x.example"
        );
        assert!(propose(&pool, "update_calendar_event", &delete, now)
            .await
            .is_err());
    }

    async fn temp_pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn sample_args(name: &str) -> Value {
        match name {
            "create_local_task" => {
                json!({ "listId": "l1", "title": "Ship it", "dueDate": "2026-12-31" })
            }
            "update_local_task" => {
                json!({ "id": "t1", "patch": { "title": "New", "dueDate": null } })
            }
            "delete_local_task" => json!({ "id": "t1" }),
            "add_local_checklist_item" => json!({ "taskId": "t1", "body": "Check tests" }),
            "update_local_checklist_item" => {
                json!({ "id": "c1", "body": "Done item", "done": true })
            }
            "add_local_comment" => json!({ "taskId": "t1", "body": "Looks good" }),
            "propose_memory" => json!({ "text": "Prefers concise summaries" }),
            "save_knowledge_page" => json!({
                "path": "notes/test.md",
                "before": null,
                "content": "---\ntype: \"Note\"\ntitle: \"Test\"\n---\n\nHi\n",
            }),
            other => panic!("add sample args for Write tool {other}"),
        }
    }

    #[test]
    fn every_write_tool_in_allowlist_has_a_summary() {
        for tool in agent_tools::tools::TOOLS {
            if tool.gate != Gate::Write {
                continue;
            }
            let args = sample_args(tool.name);
            let summary = summarize(tool.name, &args)
                .unwrap_or_else(|e| panic!("{} failed to summarize: {e}", tool.name));
            assert!(!summary.is_empty(), "{}", tool.name);
        }
        assert!(summarize("propose_memory", &sample_args("propose_memory")).is_ok());
        assert_eq!(
            summarize("save_knowledge_page", &sample_args("save_knowledge_page")).unwrap(),
            "Create knowledge page \"notes/test.md\""
        );
        assert_eq!(
            summarize(
                "save_knowledge_page",
                &json!({
                    "path": "notes/test.md",
                    "before": "old",
                    "content": "new",
                }),
            )
            .unwrap(),
            "Change knowledge page \"notes/test.md\""
        );
        assert!(summarize("list_local_tasks", &json!({})).is_err());
        assert!(summarize("nonexistent_write_tool", &json!({})).is_err());
    }

    #[test]
    fn summary_cleans_newlines_bidi_control_chars_and_long_text() {
        let hostile = format!(
            "line1\r\n\u{202E}line2\u{2066}\u{0007}\t{}",
            "a".repeat(250)
        );
        let cleaned = clean_text(&hostile);
        assert_eq!(cleaned.chars().count(), MAX_SUMMARY_TEXT_CHARS);
        assert!(cleaned.ends_with('…'));
        assert!(!cleaned.contains('\n'));
        assert!(!cleaned.contains('\r'));
        assert!(!cleaned.contains('\t'));
        assert!(!cleaned.contains('\u{202E}'));
        assert!(!cleaned.contains('\u{2066}'));
        assert!(!cleaned.contains('\u{0007}'));
        assert!(cleaned.starts_with("line1 line2 "));

        let create = summarize(
            "create_local_task",
            &json!({ "listId": "l1", "title": "Hi\n\u{202E}there", "dueDate": "2026-12-31" }),
        )
        .unwrap();
        assert_eq!(
            create,
            "Create local task \"Hi there\" in list l1, due 2026-12-31"
        );

        let update = summarize(
            "update_local_task",
            &json!({ "id": "t1", "patch": { "dueDate": null, "title": "Updated", "priority": 2 } }),
        )
        .unwrap();
        assert_eq!(
            update,
            "Update local task t1: dueDate: cleared, priority: 2, title: \"Updated\""
        );
    }

    #[test]
    fn digest_changes_with_kind_or_payload() {
        let base = digest("delete_local_task", r#"{"id":"1"}"#);
        assert_eq!(base.len(), 64);
        assert!(base.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(base, digest("get_local_task", r#"{"id":"1"}"#));
        assert_ne!(base, digest("delete_local_task", r#"{"id":"2"}"#));
    }

    #[tokio::test]
    async fn propose_refuses_unknown_fields_and_reuses_identical_pending_row() {
        let (_d, pool) = temp_pool().await;
        let now = "2026-12-30T10:00:00Z";

        assert!(propose(
            &pool,
            "delete_local_task",
            &json!({ "id": "t1", "extra": 1 }),
            now
        )
        .await
        .is_err());
        assert!(propose(
            &pool,
            "update_local_task",
            &json!({ "id": "t1", "patch": { "bogus": true } }),
            now
        )
        .await
        .is_err());
        assert!(propose(
            &pool,
            "update_local_task",
            &json!({ "id": "t1", "patch": { "position": 2.0 } }),
            now
        )
        .await
        .is_err());
        assert!(propose(&pool, "list_local_tasks", &json!({}), now)
            .await
            .is_err());
        assert!(propose(
            &pool,
            "propose_memory",
            &json!({ "text": "ok", "extra": 1 }),
            now
        )
        .await
        .is_err());

        let (id1, s1) = propose(
            &pool,
            "create_local_task",
            &json!({ "title": "Ship", "listId": "l1" }),
            now,
        )
        .await
        .unwrap();
        let (id2, s2) = propose(
            &pool,
            "create_local_task",
            &json!({ "listId": "l1", "title": "Ship" }),
            now,
        )
        .await
        .unwrap();
        assert_eq!(id1, id2);
        assert_eq!(s1, s2);
    }

    #[tokio::test]
    async fn approve_checks_digest_age_module_double_approve_and_failure_stays_failed() {
        let (_d, pool) = temp_pool().await;
        let created = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant("2026-12-30T11:00:00Z").unwrap();
        let (id, _) = propose(&pool, "delete_local_task", &json!({ "id": "t1" }), created)
            .await
            .unwrap();
        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let good_digest = digest(&row.kind, &row.payload);
        let calls = Arc::new(AtomicUsize::new(0));

        // Wrong digest: fails without calling runner or changing status.
        let c = calls.clone();
        let err = approve_inner(
            &pool,
            id,
            "wrong",
            now,
            |_| true,
            |_, _| async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok("ok".into())
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err, WRONG_DIGEST_MSG);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            store::get_approval(&pool, id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "pending"
        );

        // Module disabled: fails without calling runner, stays pending.
        let c = calls.clone();
        let err = approve_inner(
            &pool,
            id,
            &good_digest,
            now,
            |_| false,
            |_, _| async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok("ok".into())
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err, "That module is turned off.");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            store::get_approval(&pool, id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "pending"
        );

        // Double approve: runner executes exactly once.
        let c = calls.clone();
        let done = approve_inner(
            &pool,
            id,
            &good_digest,
            now,
            |_| true,
            |_, _| async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok("deleted".into())
            },
        )
        .await
        .unwrap();
        assert_eq!(done.status, "done");
        assert_eq!(done.result.as_deref(), Some("deleted"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let c = calls.clone();
        let second = approve_inner(
            &pool,
            id,
            &good_digest,
            now,
            |_| true,
            |_, _| async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok("again".into())
            },
        )
        .await
        .unwrap_err();
        assert_eq!(second, ALREADY_HANDLED_MSG);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Too old (> 24 hours): rejects and never calls runner.
        let (old_id, _) = propose(&pool, "delete_local_task", &json!({ "id": "t2" }), created)
            .await
            .unwrap();
        let old_row = store::get_approval(&pool, old_id).await.unwrap().unwrap();
        let old_digest = digest(&old_row.kind, &old_row.payload);
        let late = calendar::parse_instant("2026-12-31T10:00:01Z").unwrap();
        let old_err = approve_inner(
            &pool,
            old_id,
            &old_digest,
            late,
            |_| true,
            |_, _| async move { panic!("runner must not execute for expired approval") },
        )
        .await
        .unwrap_err();
        assert_eq!(old_err, TOO_OLD_MSG);
        assert_eq!(
            store::get_approval(&pool, old_id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "rejected"
        );

        // Failure stays failed, cuts result at 2,000 chars, never resets to pending.
        let (fail_id, _) = propose(&pool, "delete_local_task", &json!({ "id": "t3" }), created)
            .await
            .unwrap();
        let fail_row = store::get_approval(&pool, fail_id).await.unwrap().unwrap();
        let fail_digest = digest(&fail_row.kind, &fail_row.payload);
        let fail_calls = Arc::new(AtomicUsize::new(0));
        let fc = fail_calls.clone();
        let failed = approve_inner(
            &pool,
            fail_id,
            &fail_digest,
            now,
            |_| true,
            |_, _| async move {
                fc.fetch_add(1, Ordering::SeqCst);
                Err("e".repeat(2_500))
            },
        )
        .await
        .unwrap();
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.result.as_deref().unwrap().chars().count(), 2_000);
        assert_eq!(fail_calls.load(Ordering::SeqCst), 1);

        let retry = approve_inner(
            &pool,
            fail_id,
            &fail_digest,
            now,
            |_| true,
            |_, _| async move { panic!("failed approval must not rerun") },
        )
        .await
        .unwrap_err();
        assert_eq!(retry, ALREADY_HANDLED_MSG);
    }

    #[tokio::test]
    async fn summary_names_the_task_behind_an_id_and_memory_length_is_limited() {
        let (_d, pool) = temp_pool().await;
        for sql in [
            "INSERT INTO lt_spaces (id, name, created_at, updated_at) VALUES ('s1', 'Home', 't', 't')",
            "INSERT INTO lt_lists (id, space_id, name, key, created_at, updated_at) VALUES ('l1', 's1', 'Life', 'LIFE', 't', 't')",
            "INSERT INTO lt_tasks (id, list_id, number, title, status_id, created_at, updated_at) VALUES ('t1', 'l1', 3, 'Buy milk', 'x', 't', 't')",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        let now = "2026-12-30T10:00:00Z";
        let (_, s) = propose(&pool, "delete_local_task", &json!({ "id": "t1" }), now)
            .await
            .unwrap();
        assert_eq!(s, "Delete local task t1 (LIFE-3: Buy milk)");
        assert!(propose(
            &pool,
            "propose_memory",
            &json!({ "text": "x".repeat(301) }),
            now
        )
        .await
        .is_err());
    }

    #[allow(clippy::too_many_arguments)]
    async fn seed_cal(
        pool: &SqlitePool,
        account_id: &str,
        email: &str,
        granted: &[&str],
        cal_id: &str,
        cal_name: &str,
        role: &str,
        selected: bool,
    ) {
        let scope_vec: Vec<String> = granted.iter().map(|s| (*s).to_string()).collect();
        google_db::upsert_account(pool, account_id, Some(email), &scope_vec, "t")
            .await
            .unwrap();
        google_db::assign_service(pool, account_id, ModuleId::GoogleCalendar)
            .await
            .unwrap();
        google_db::upsert_calendars(
            pool,
            account_id,
            &[calendar::ParsedCalendar {
                id: cal_id.into(),
                name: cal_name.into(),
                color: None,
                primary: selected,
                access_role: Some(role.into()),
            }],
        )
        .await
        .unwrap();
        let ids = if selected {
            vec![cal_id.to_string()]
        } else {
            Vec::new()
        };
        google_db::set_selected(pool, account_id, &ids)
            .await
            .unwrap();
    }

    async fn serve_calendar_fake(
        responses: Vec<(&'static str, Value)>,
    ) -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
    ) {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let rec = recorded.clone();
        let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let Some(header_end) = (loop {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(pos + 4);
                    }
                    let Ok(n) = sock.read(&mut tmp).await else {
                        break None;
                    };
                    if n == 0 {
                        break None;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }) else {
                    continue;
                };
                let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let Some(line) = head
                    .lines()
                    .next()
                    .map(|l| l.trim_end_matches('\r').to_string())
                else {
                    continue;
                };
                let content_len = head
                    .lines()
                    .skip(1)
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let Ok(n) = sock.read(&mut tmp).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let end = (header_end + content_len).min(buf.len());
                let body = String::from_utf8_lossy(&buf[header_end..end]).into_owned();
                rec.lock().unwrap().push((line, body));
                let (status, payload) = queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(("500 Internal Server Error", json!({})));
                let bytes = payload.to_string();
                let resp = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{bytes}",
                    bytes.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        (format!("http://{addr}/calendar/v3"), recorded)
    }

    async fn http_post_for_test(url: String, body: Value) -> Result<Value, GoogleError> {
        let client = reqwest::Client::new();
        let resp = client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|_| GoogleError::Network)?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|_| GoogleError::Network)?;
        match crate::google::client::classify(status, None, &text) {
            crate::google::client::Verdict::Ok => {
                if text.trim().is_empty() {
                    Ok(Value::Null)
                } else {
                    serde_json::from_str(&text).map_err(|_| GoogleError::Malformed)
                }
            }
            crate::google::client::Verdict::Fail(e) => Err(e),
            crate::google::client::Verdict::Backoff { then, .. } => Err(then),
            crate::google::client::Verdict::Unauthorized => Err(GoogleError::Auth),
        }
    }

    #[test]
    fn calendar_event_id_uses_approval_id_digest_and_only_a_to_v_and_digits() {
        let d = digest("create_calendar_event", r#"{"title":"hi"}"#);
        let id = calendar_event_id(42, &d);
        assert!(id.contains("42"));
        assert!(id.ends_with(&d[..20]));
        assert!(id.len() >= 5 && id.len() <= 1024);
        assert!(id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'v').contains(&b)));
        assert_eq!(id, calendar_event_id(42, &d));
        assert_ne!(id, calendar_event_id(43, &d));
    }

    #[tokio::test]
    async fn calendar_event_summary_includes_title_weekday_local_time_calendar_email_overlaps_and_attendees(
    ) {
        let (_d, pool) = temp_pool().await;
        seed_cal(
            &pool,
            "a1",
            "alice@corp.example",
            &[scopes::CALENDAR_READONLY, scopes::CALENDAR_EVENTS],
            "work@cal",
            "Work",
            "owner",
            true,
        )
        .await;
        google_db::replace_events(
            &pool,
            "a1",
            "work@cal",
            &[calendar::ParsedEvent {
                id: "ev-overlap".into(),
                title: "Standup".into(),
                description: None,
                location: None,
                html_link: None,
                meet_link: None,
                all_day: false,
                start_at: "2026-12-31T04:00:00Z".into(), // 10:00 Dhaka
                end_at: "2026-12-31T04:30:00Z".into(),   // 10:30 Dhaka
                start_day: "2026-12-31".into(),
                end_day: "2026-12-31".into(),
                attendee_count: 0,
            }],
            None,
            "t",
        )
        .await
        .unwrap();

        let args = json!({
            "accountId": "a1",
            "calendarId": "work@cal",
            "title": "Design review",
            "start": "2026-12-31T10:00:00+06:00",
            "end": "2026-12-31T11:00:00+06:00",
            "allDay": false,
            "attendees": ["a@example.com", "b@example.com"],
            "meet": true,
            "location": "Room 4",
        });
        let (_, summary) = propose(
            &pool,
            "create_calendar_event",
            &args,
            "2026-12-30T10:00:00Z",
        )
        .await
        .unwrap();
        assert!(summary.contains("Design review"), "{summary}");
        assert!(summary.contains("Thursday"), "{summary}");
        assert!(
            summary.contains("2026-12-31 10:00–11:00 (Dhaka time)"),
            "{summary}"
        );
        assert!(
            summary.contains("calendar Work, alice@corp.example"),
            "{summary}"
        );
        assert!(summary.contains("Standup (10:00–10:30)"), "{summary}");
        assert!(
            summary.contains("Google will email: a@example.com, b@example.com"),
            "{summary}"
        );
        assert!(summary.contains("with Google Meet"), "{summary}");
        assert!(summary.contains("Room 4"), "{summary}");
    }

    #[tokio::test]
    async fn calendar_event_fake_server_exact_bodies_nothing_before_approval_409_and_403() {
        let (_d, pool) = temp_pool().await;
        seed_cal(
            &pool,
            "a1",
            "alice@corp.example",
            &[scopes::CALENDAR_READONLY, scopes::CALENDAR_EVENTS],
            "primary",
            "Work",
            "owner",
            true,
        )
        .await;
        let now_str = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant(now_str).unwrap();

        let (api_base, recorded) = serve_calendar_fake(vec![
            ("200 OK", json!({ "id": "ok1" })),
            ("200 OK", json!({ "id": "ok2" })),
            ("409 Conflict", json!({ "error": { "code": 409 } })),
            ("403 Forbidden", json!({ "error": { "code": 403 } })),
        ])
        .await;

        // 1. No attendees, no meet: propose sends nothing!
        let simple_args = json!({
            "accountId": "a1",
            "calendarId": "primary",
            "title": "Focus block",
            "start": "2026-12-31T10:00:00+06:00",
            "end": "2026-12-31T11:00:00+06:00",
            "allDay": false,
        });
        let (id1, _) = propose(&pool, "create_calendar_event", &simple_args, now_str)
            .await
            .unwrap();
        assert!(recorded.lock().unwrap().is_empty());

        let row1 = store::get_approval(&pool, id1).await.unwrap().unwrap();
        let d1 = digest(&row1.kind, &row1.payload);
        let eid1 = calendar_event_id(id1, &d1);
        let base = api_base.clone();
        let p1 = pool.clone();
        let d1_run = d1.clone();
        let done1 = approve_inner(
            &pool,
            id1,
            &d1,
            now,
            |_| true,
            |_, v| async move {
                run_create_calendar_event(
                    &p1,
                    id1,
                    &d1_run,
                    &v,
                    now,
                    true,
                    &base,
                    |_, url, body| http_post_for_test(url, body),
                )
                .await
            },
        )
        .await
        .unwrap();
        assert_eq!(done1.status, "done");

        // 2. With attendees and meet (different title so distinct pending row).
        let meet_args = json!({
            "accountId": "a1",
            "calendarId": "primary",
            "title": "Sync with team",
            "start": "2026-12-31T12:00:00+06:00",
            "end": "2026-12-31T13:00:00+06:00",
            "allDay": false,
            "location": "Room 4",
            "description": "Agenda",
            "attendees": ["a@example.com", "b@example.com"],
            "meet": true,
        });
        let (id2, _) = propose(&pool, "create_calendar_event", &meet_args, now_str)
            .await
            .unwrap();
        let row2 = store::get_approval(&pool, id2).await.unwrap().unwrap();
        let d2 = digest(&row2.kind, &row2.payload);
        let eid2 = calendar_event_id(id2, &d2);
        let base = api_base.clone();
        let p2 = pool.clone();
        let d2_run = d2.clone();
        let done2 = approve_inner(
            &pool,
            id2,
            &d2,
            now,
            |_| true,
            |_, v| async move {
                run_create_calendar_event(
                    &p2,
                    id2,
                    &d2_run,
                    &v,
                    now,
                    true,
                    &base,
                    |_, url, body| http_post_for_test(url, body),
                )
                .await
            },
        )
        .await
        .unwrap();
        assert_eq!(done2.status, "done");

        // 3. 409 counts as created.
        let conflict_args = json!({
            "accountId": "a1",
            "calendarId": "primary",
            "title": "Retry event",
            "start": "2027-01-02",
            "end": "2027-01-03",
            "allDay": true,
        });
        let (id3, _) = propose(&pool, "create_calendar_event", &conflict_args, now_str)
            .await
            .unwrap();
        let row3 = store::get_approval(&pool, id3).await.unwrap().unwrap();
        let d3 = digest(&row3.kind, &row3.payload);
        let base = api_base.clone();
        let p3 = pool.clone();
        let d3_run = d3.clone();
        let done3 = approve_inner(
            &pool,
            id3,
            &d3,
            now,
            |_| true,
            |_, v| async move {
                run_create_calendar_event(
                    &p3,
                    id3,
                    &d3_run,
                    &v,
                    now,
                    true,
                    &base,
                    |_, url, body| http_post_for_test(url, body),
                )
                .await
            },
        )
        .await
        .unwrap();
        assert_eq!(done3.status, "done");

        // 4. 403 maps to reconnect message.
        let forbidden_args = json!({
            "accountId": "a1",
            "calendarId": "primary",
            "title": "Denied event",
            "start": "2027-01-04",
            "end": "2027-01-05",
            "allDay": true,
        });
        let (id4, _) = propose(&pool, "create_calendar_event", &forbidden_args, now_str)
            .await
            .unwrap();
        let row4 = store::get_approval(&pool, id4).await.unwrap().unwrap();
        let d4 = digest(&row4.kind, &row4.payload);
        let base = api_base.clone();
        let p4 = pool.clone();
        let d4_run = d4.clone();
        let done4 = approve_inner(
            &pool,
            id4,
            &d4,
            now,
            |_| true,
            |_, v| async move {
                run_create_calendar_event(
                    &p4,
                    id4,
                    &d4_run,
                    &v,
                    now,
                    true,
                    &base,
                    |_, url, body| http_post_for_test(url, body),
                )
                .await
            },
        )
        .await
        .unwrap();
        assert_eq!(done4.status, "failed");
        assert_eq!(done4.result.as_deref(), Some(RECONNECT_CALENDAR_MSG));

        let log = recorded.lock().unwrap();
        assert_eq!(log.len(), 4);
        assert_eq!(
            log[0].0,
            "POST /calendar/v3/calendars/primary/events?sendUpdates=none HTTP/1.1"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&log[0].1).unwrap(),
            json!({
                "id": eid1,
                "summary": "Focus block",
                "start": { "dateTime": "2026-12-31T04:00:00Z" },
                "end": { "dateTime": "2026-12-31T05:00:00Z" },
            })
        );
        assert_eq!(
            log[1].0,
            "POST /calendar/v3/calendars/primary/events?sendUpdates=all&conferenceDataVersion=1 HTTP/1.1"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&log[1].1).unwrap(),
            json!({
                "id": eid2,
                "summary": "Sync with team",
                "start": { "dateTime": "2026-12-31T06:00:00Z" },
                "end": { "dateTime": "2026-12-31T07:00:00Z" },
                "location": "Room 4",
                "description": "Agenda",
                "attendees": [{ "email": "a@example.com" }, { "email": "b@example.com" }],
                "conferenceData": {
                    "createRequest": {
                        "requestId": eid2,
                        "conferenceSolutionKey": { "type": "hangoutsMeet" }
                    }
                }
            })
        );
        assert_eq!(
            log[2].0,
            "POST /calendar/v3/calendars/primary/events?sendUpdates=none HTTP/1.1"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&log[2].1).unwrap(),
            json!({
                "id": calendar_event_id(id3, &d3),
                "summary": "Retry event",
                "start": { "date": "2027-01-02" },
                "end": { "date": "2027-01-03" },
            })
        );
    }

    #[tokio::test]
    async fn calendar_event_refuses_read_only_unselected_missing_scope_setting_off_and_account_gone(
    ) {
        let (_d, pool) = temp_pool().await;
        let now_str = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant(now_str).unwrap();
        let (api_base, recorded) = serve_calendar_fake(vec![]).await;

        // Read-only calendar refused at propose time.
        seed_cal(
            &pool,
            "a1",
            "alice@corp.example",
            &[scopes::CALENDAR_READONLY, scopes::CALENDAR_EVENTS],
            "ro",
            "Holidays",
            "reader",
            true,
        )
        .await;
        let ro_args = json!({
            "accountId": "a1",
            "calendarId": "ro",
            "title": "Blocked",
            "start": "2027-01-02",
            "end": "2027-01-03",
            "allDay": true,
        });
        assert_eq!(
            propose(&pool, "create_calendar_event", &ro_args, now_str)
                .await
                .unwrap_err(),
            CALENDAR_READONLY_MSG
        );

        // Unselected writable calendar refused at propose time.
        google_db::upsert_calendars(
            &pool,
            "a1",
            &[
                calendar::ParsedCalendar {
                    id: "wr".into(),
                    name: "Work".into(),
                    color: None,
                    primary: false,
                    access_role: Some("writer".into()),
                },
                calendar::ParsedCalendar {
                    id: "un".into(),
                    name: "Hidden".into(),
                    color: None,
                    primary: false,
                    access_role: Some("writer".into()),
                },
            ],
        )
        .await
        .unwrap();
        google_db::set_selected(&pool, "a1", &["wr".into()])
            .await
            .unwrap();
        let un_args = json!({
            "accountId": "a1",
            "calendarId": "un",
            "title": "Blocked",
            "start": "2027-01-02",
            "end": "2027-01-03",
            "allDay": true,
        });
        assert_eq!(
            propose(&pool, "create_calendar_event", &un_args, now_str)
                .await
                .unwrap_err(),
            CALENDAR_UNSELECTED_MSG
        );

        // Valid proposal on writer calendar.
        let wr_args = json!({
            "accountId": "a1",
            "calendarId": "wr",
            "title": "Allowed",
            "start": "2027-01-02",
            "end": "2027-01-03",
            "allDay": true,
        });
        let (id, _) = propose(&pool, "create_calendar_event", &wr_args, now_str)
            .await
            .unwrap();
        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let d = digest(&row.kind, &row.payload);

        // Setting off at approval time refused without sending.
        let err = run_create_calendar_event(
            &pool,
            id,
            &d,
            &wr_args,
            now,
            false,
            &api_base,
            |_, _, _| async { panic!("must not send when setting is off") },
        )
        .await
        .unwrap_err();
        assert_eq!(err, MODULE_OFF_MSG);

        // Missing calendar.events scope at approval time refused with reconnect message.
        google_db::upsert_account(
            &pool,
            "a1",
            Some("alice@corp.example"),
            &[scopes::CALENDAR_READONLY.to_string()],
            "t",
        )
        .await
        .unwrap();
        let err = run_create_calendar_event(
            &pool,
            id,
            &d,
            &wr_args,
            now,
            true,
            &api_base,
            |_, _, _| async { panic!("must not send without calendar.events scope") },
        )
        .await
        .unwrap_err();
        assert_eq!(err, RECONNECT_CALENDAR_MSG);

        // Account gone at approval time refused without sending.
        google_db::delete_account(&pool, "a1").await.unwrap();
        let err = run_create_calendar_event(
            &pool,
            id,
            &d,
            &wr_args,
            now,
            true,
            &api_base,
            |_, _, _| async { panic!("must not send when account is gone") },
        )
        .await
        .unwrap_err();
        assert_eq!(err, ACCOUNT_GONE_MSG);

        assert!(recorded.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn calendar_event_converts_foreign_offset_to_dhaka_time_and_refuses_timezone_arg() {
        let (_d, pool) = temp_pool().await;
        seed_cal(
            &pool,
            "a1",
            "alice@corp.example",
            &[scopes::CALENDAR_READONLY, scopes::CALENDAR_EVENTS],
            "work@cal",
            "Work",
            "owner",
            true,
        )
        .await;
        let args = json!({
            "accountId": "a1",
            "calendarId": "work@cal",
            "title": "NY sync",
            "start": "2027-01-10T10:00:00-05:00",
            "end": "2027-01-10T11:00:00-05:00",
            "allDay": false,
        });
        let (_, summary) = propose(
            &pool,
            "create_calendar_event",
            &args,
            "2026-12-30T10:00:00Z",
        )
        .await
        .unwrap();
        assert!(
            summary.contains("Sunday, 2027-01-10 21:00–22:00 (Dhaka time)"),
            "{summary}"
        );

        let with_tz = json!({
            "accountId": "a1",
            "calendarId": "work@cal",
            "title": "NY sync",
            "start": "2027-01-10T10:00:00-05:00",
            "end": "2027-01-10T11:00:00-05:00",
            "allDay": false,
            "timezone": "America/New_York",
        });
        assert!(propose(
            &pool,
            "create_calendar_event",
            &with_tz,
            "2026-12-30T10:00:00Z"
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn calendar_event_uncertain_errors_report_may_have_been_created() {
        let (_d, pool) = temp_pool().await;
        seed_cal(
            &pool,
            "a1",
            "alice@corp.example",
            &[scopes::CALENDAR_READONLY, scopes::CALENDAR_EVENTS],
            "primary",
            "Work",
            "owner",
            true,
        )
        .await;
        let now_str = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant(now_str).unwrap();
        let args = json!({
            "accountId": "a1",
            "calendarId": "primary",
            "title": "Maybe event",
            "start": "2027-01-10T10:00:00-05:00",
            "end": "2027-01-10T11:00:00-05:00",
            "allDay": false,
        });
        let (id, _) = propose(&pool, "create_calendar_event", &args, now_str)
            .await
            .unwrap();
        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let d = digest(&row.kind, &row.payload);

        for err_kind in [
            GoogleError::Network,
            GoogleError::Server,
            GoogleError::Malformed,
        ] {
            let err = run_create_calendar_event(
                &pool,
                id,
                &d,
                &args,
                now,
                true,
                "http://127.0.0.1:1/calendar/v3",
                |_, _, _| {
                    let e = err_kind.clone();
                    async move { Err(e) }
                },
            )
            .await
            .unwrap_err();
            assert_eq!(err, MAY_HAVE_BEEN_CREATED_MSG, "{err_kind:?}");
        }
    }

    struct FakeJiraResp {
        status: &'static str,
        body: String,
        delay: std::time::Duration,
    }

    impl FakeJiraResp {
        fn json(status: &'static str, value: Value) -> Self {
            Self {
                status,
                body: value.to_string(),
                delay: std::time::Duration::ZERO,
            }
        }

        fn empty(status: &'static str) -> Self {
            Self {
                status,
                body: String::new(),
                delay: std::time::Duration::ZERO,
            }
        }

        fn raw(status: &'static str, body: impl Into<String>) -> Self {
            Self {
                status,
                body: body.into(),
                delay: std::time::Duration::ZERO,
            }
        }

        fn slow(status: &'static str, value: Value, delay: std::time::Duration) -> Self {
            Self {
                status,
                body: value.to_string(),
                delay,
            }
        }
    }

    async fn serve_jira_fake(
        responses: Vec<FakeJiraResp>,
    ) -> (String, Arc<std::sync::Mutex<Vec<(String, String)>>>) {
        use std::collections::VecDeque;
        use std::sync::Mutex;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let rec = recorded.clone();
        let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let Some(header_end) = (loop {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(pos + 4);
                    }
                    let Ok(n) = sock.read(&mut tmp).await else {
                        break None;
                    };
                    if n == 0 {
                        break None;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }) else {
                    continue;
                };
                let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let Some(line) = head
                    .lines()
                    .next()
                    .map(|l| l.trim_end_matches('\r').to_string())
                else {
                    continue;
                };
                let content_len = head
                    .lines()
                    .skip(1)
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let Ok(n) = sock.read(&mut tmp).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let end = (header_end + content_len).min(buf.len());
                let body = String::from_utf8_lossy(&buf[header_end..end]).into_owned();
                rec.lock().unwrap().push((line, body));
                let item =
                    queue.lock().unwrap().pop_front().unwrap_or_else(|| {
                        FakeJiraResp::json("500 Internal Server Error", json!({}))
                    });
                if !item.delay.is_zero() {
                    tokio::time::sleep(item.delay).await;
                }
                let resp = format!(
                    "HTTP/1.1 {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    item.status,
                    item.body.len(),
                    item.body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        (format!("http://{addr}"), recorded)
    }

    async fn seed_jira_ticket(pool: &SqlitePool) {
        sqlx::query(
            "INSERT INTO jira_issues
               (id, identifier, title, state_id, state_name, state_type, state_color, url, created_at, updated_at)
             VALUES
               ('jr_1', 'PROJ-1', 'Fix login', 'jr_3', 'In Progress', 'started', '#f2c94c',
                'https://acme.atlassian.net/browse/PROJ-1', '2026-11-01T09:00:00.000Z', '2026-12-01T10:00:00.000Z')",
        )
        .execute(pool)
        .await
        .unwrap();
    }

    fn jira_conn(site: &str) -> jira::JiraConn {
        jira::JiraConn {
            site: site.to_string(),
            authorization: "Basic dGVzdDp0b2s=".to_string(),
        }
    }

    #[tokio::test]
    async fn jira_comment_fake_server_sends_exact_plain_adf_nothing_before_approval_and_full_payload(
    ) {
        let (_d, pool) = temp_pool().await;
        seed_jira_ticket(&pool).await;
        let now_str = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant(now_str).unwrap();
        let (site, recorded) = serve_jira_fake(vec![FakeJiraResp::json(
            "201 Created",
            json!({ "id": "100" }),
        )])
        .await;

        let tail = "x".repeat(250);
        let text = format!(
            "Hi @alice\nCheck [docs](https://example.com) and https://x.test **bold**\r\n\r\n{tail}"
        );
        let args = json!({ "key": "proj-1", "text": text });
        let (id, summary) = propose(&pool, "add_jira_comment", &args, now_str)
            .await
            .unwrap();
        // Nothing sent before approval.
        assert!(recorded.lock().unwrap().is_empty());
        assert!(summary.contains("PROJ-1"), "{summary}");
        assert!(summary.contains("Fix login"), "{summary}");
        assert!(summary.contains("In Progress"), "{summary}");
        assert!(summary.contains("Hi @alice"), "{summary}");

        // Full comment text stays visible in the stored payload.
        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let stored: Value = serde_json::from_str(&row.payload).unwrap();
        assert_eq!(stored["text"].as_str(), Some(text.as_str()));

        let d = digest(&row.kind, &row.payload);
        let client = jira::JiraClient::new().unwrap();
        let conn = jira_conn(&site);
        let p = pool.clone();
        let done =
            approve_inner(
                &pool,
                id,
                &d,
                now,
                |_| true,
                |_, v| async move {
                    run_add_jira_comment(&p, &v, true, |req| async move {
                        client.call(&conn, req).await
                    })
                    .await
                },
            )
            .await
            .unwrap();
        assert_eq!(done.status, "done");

        let log = recorded.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].0, "POST /rest/api/3/issue/PROJ-1/comment HTTP/1.1");
        assert_eq!(
            serde_json::from_str::<Value>(&log[0].1).unwrap(),
            json!({
                "body": {
                    "type": "doc",
                    "version": 1,
                    "content": [
                        {
                            "type": "paragraph",
                            "content": [
                                { "type": "text", "text": "Hi @alice" },
                                { "type": "hardBreak" },
                                { "type": "text", "text": "Check [docs](https://example.com) and https://x.test **bold**" }
                            ]
                        },
                        {
                            "type": "paragraph",
                            "content": [
                                { "type": "text", "text": tail }
                            ]
                        }
                    ]
                }
            })
        );
    }

    #[tokio::test]
    async fn jira_comment_timeout_is_not_repeated_and_reports_may_have_been_sent() {
        let (_d, pool) = temp_pool().await;
        seed_jira_ticket(&pool).await;
        let now_str = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant(now_str).unwrap();
        let (site, recorded) = serve_jira_fake(vec![FakeJiraResp::slow(
            "201 Created",
            json!({ "id": "101" }),
            std::time::Duration::from_millis(1_500),
        )])
        .await;

        let args = json!({ "key": "PROJ-1", "text": "Checking timeout" });
        let (id, _) = propose(&pool, "add_jira_comment", &args, now_str)
            .await
            .unwrap();
        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let d = digest(&row.kind, &row.payload);
        let client = jira::JiraClient::with_timeout(std::time::Duration::from_millis(120)).unwrap();
        let conn = jira_conn(&site);
        let p = pool.clone();

        let failed =
            approve_inner(
                &pool,
                id,
                &d,
                now,
                |_| true,
                |_, v| async move {
                    run_add_jira_comment(&p, &v, true, |req| async move {
                        client.call(&conn, req).await
                    })
                    .await
                },
            )
            .await
            .unwrap();
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.result.as_deref(), Some(JIRA_MAY_HAVE_BEEN_SENT_MSG));
        assert_eq!(recorded.lock().unwrap().len(), 1);

        // Re-approving never sends the comment again.
        let again = approve_inner(
            &pool,
            id,
            &d,
            now,
            |_| true,
            |_, _| async move { panic!("timed-out comment must not retry") },
        )
        .await
        .unwrap_err();
        assert_eq!(again, ALREADY_HANDLED_MSG);
        assert_eq!(recorded.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn jira_move_fake_server_rechecks_transition_posts_once_and_refreshes_ticket() {
        let (_d, pool) = temp_pool().await;
        seed_jira_ticket(&pool).await;
        let now_str = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant(now_str).unwrap();
        let (site, recorded) = serve_jira_fake(vec![
            FakeJiraResp::json(
                "200 OK",
                json!({
                    "transitions": [
                        { "id": "31", "name": "Finish", "to": { "name": "Done" } }
                    ]
                }),
            ),
            FakeJiraResp::empty("204 No Content"),
            FakeJiraResp::json(
                "200 OK",
                json!({
                    "id": "1",
                    "key": "PROJ-1",
                    "fields": {
                        "summary": "Fix login",
                        "status": {
                            "id": "5",
                            "name": "Done",
                            "statusCategory": { "key": "done" }
                        },
                        "created": "2026-11-01T09:00:00.000+0000",
                        "updated": "2026-12-30T10:05:00.000+0000",
                        "project": { "id": "10", "key": "PROJ", "name": "Project" }
                    }
                }),
            ),
            FakeJiraResp::json("200 OK", json!({ "comments": [] })),
        ])
        .await;

        let args = json!({
            "key": "PROJ-1",
            "transitionId": "31",
            "toStatus": "Done",
        });
        let (id, summary) = propose(&pool, "move_jira_issue", &args, now_str)
            .await
            .unwrap();
        assert!(recorded.lock().unwrap().is_empty());
        assert!(summary.contains("PROJ-1"), "{summary}");
        assert!(summary.contains("Fix login"), "{summary}");
        assert!(summary.contains("In Progress"), "{summary}");
        assert!(summary.contains("Done"), "{summary}");

        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let d = digest(&row.kind, &row.payload);
        let client = jira::JiraClient::new().unwrap();
        let conn = jira_conn(&site);
        let p = pool.clone();
        let s = site.clone();
        let gen = AtomicU64::new(0);
        let limit = AtomicU64::new(0);
        let done = approve_inner(
            &pool,
            id,
            &d,
            now,
            |_| true,
            |_, v| async move {
                run_move_jira_issue(&p, &s, &gen, &limit, &v, true, move |req| {
                    let client = client.clone();
                    let conn = conn.clone();
                    async move { client.call(&conn, req).await }
                })
                .await
            },
        )
        .await
        .unwrap();
        assert_eq!(done.status, "done");

        let log = recorded.lock().unwrap();
        assert_eq!(log.len(), 4);
        assert_eq!(
            log[0].0,
            "GET /rest/api/3/issue/PROJ-1/transitions HTTP/1.1"
        );
        assert_eq!(
            log[1].0,
            "POST /rest/api/3/issue/PROJ-1/transitions HTTP/1.1"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&log[1].1).unwrap(),
            json!({ "transition": { "id": "31" } })
        );
        assert!(
            log[2].0.starts_with("GET /rest/api/3/issue/1?fields="),
            "{}",
            log[2].0
        );
        assert!(
            log[3].0.starts_with("GET /rest/api/3/issue/1/comment?"),
            "{}",
            log[3].0
        );
        drop(log);

        let refreshed = jdb::cached_ticket_for_key(&pool, "PROJ-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(refreshed.state_name.as_deref(), Some("Done"));
    }

    #[tokio::test]
    async fn jira_move_refuses_changed_transition_without_posting() {
        let (_d, pool) = temp_pool().await;
        seed_jira_ticket(&pool).await;
        let (site, recorded) = serve_jira_fake(vec![
            // Same id now targets a different status.
            FakeJiraResp::json(
                "200 OK",
                json!({
                    "transitions": [
                        { "id": "31", "name": "Block", "to": { "name": "Blocked" } }
                    ]
                }),
            ),
            // Transition id disappeared.
            FakeJiraResp::json("200 OK", json!({ "transitions": [] })),
        ])
        .await;
        let args = json!({
            "key": "PROJ-1",
            "transitionId": "31",
            "toStatus": "Done",
        });
        let client = jira::JiraClient::new().unwrap();
        let conn = jira_conn(&site);
        let gen = AtomicU64::new(0);
        let limit = AtomicU64::new(0);

        for _ in 0..2 {
            let c = client.clone();
            let cn = conn.clone();
            let err = run_move_jira_issue(&pool, &site, &gen, &limit, &args, true, move |req| {
                let c = c.clone();
                let cn = cn.clone();
                async move { c.call(&cn, req).await }
            })
            .await
            .unwrap_err();
            assert_eq!(err, JIRA_TICKET_CHANGED_MSG);
        }

        let log = recorded.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(log.iter().all(|(line, _)| line.starts_with("GET ")));
    }

    #[tokio::test]
    async fn jira_actions_map_400_403_404_without_raw_text_and_refuse_module_off_and_unknown_key() {
        let (_d, pool) = temp_pool().await;
        seed_jira_ticket(&pool).await;
        let now_str = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant(now_str).unwrap();
        let raw_secret = "SECRET_RAW_JIRA_ERROR_BODY";
        let (site, recorded) = serve_jira_fake(vec![
            FakeJiraResp::raw("400 Bad Request", raw_secret),
            FakeJiraResp::raw("403 Forbidden", raw_secret),
            FakeJiraResp::raw("404 Not Found", raw_secret),
        ])
        .await;

        // Unknown key and invalid key pattern refused at propose time.
        assert_eq!(
            propose(
                &pool,
                "add_jira_comment",
                &json!({ "key": "PROJ-999", "text": "hi" }),
                now_str
            )
            .await
            .unwrap_err(),
            JIRA_UNKNOWN_KEY_MSG
        );
        assert!(propose(
            &pool,
            "move_jira_issue",
            &json!({ "key": "PROJ-1/../x", "transitionId": "31", "toStatus": "Done" }),
            now_str
        )
        .await
        .is_err());

        // Module off refused without sending; approval remains pending.
        let args = json!({ "key": "PROJ-1", "text": "hi" });
        let (id, _) = propose(&pool, "add_jira_comment", &args, now_str)
            .await
            .unwrap();
        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let d = digest(&row.kind, &row.payload);
        let err = approve_inner(
            &pool,
            id,
            &d,
            now,
            |_| false,
            |_, _| async move { panic!("must not send when module is off") },
        )
        .await
        .unwrap_err();
        assert_eq!(err, MODULE_OFF_MSG);
        assert_eq!(
            store::get_approval(&pool, id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "pending"
        );
        assert!(recorded.lock().unwrap().is_empty());

        // 400, 403, 404 return short fixed messages and never leak Jira's raw body.
        let client = jira::JiraClient::new().unwrap();
        let conn = jira_conn(&site);
        for expected in [JIRA_BAD_REQUEST_MSG, JIRA_FORBIDDEN_MSG, JIRA_NOT_FOUND_MSG] {
            let c = client.clone();
            let cn = conn.clone();
            let err =
                run_add_jira_comment(
                    &pool,
                    &args,
                    true,
                    |req| async move { c.call(&cn, req).await },
                )
                .await
                .unwrap_err();
            assert_eq!(err, expected);
            assert!(!err.contains(raw_secret));
        }
        assert_eq!(recorded.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn open_pull_request_propose_checks_project_remote_and_builds_summary() {
        let (_d, pool) = temp_pool().await;
        sqlx::query(
            "INSERT INTO assistant_projects (id, name, path, created_at)
             VALUES (1, 'astryn', '/tmp/astryn', '2026-12-30T09:00:00Z')",
        )
        .execute(&pool)
        .await
        .unwrap();

        let payload = json!({
            "projectId": 1,
            "projectName": "astryn",
            "hostKind": "github",
            "repoSpec": "github.com/acme/astryn",
            "remote": "https://github.com/acme/astryn.git",
            "branch": "feat/pr-tool",
            "head": "0123456789abcdef0123456789abcdef01234567",
            "base": "main",
            "defaultBranch": "main",
            "title": "Add \u{202E}PR tool https://u:pw@github.com/acme/astryn.git",
            "body": "Details",
            "draft": true,
            "commitCount": 2,
            "commits": ["first", "second"],
            "changedFiles": " 1 file changed, 10 insertions(+)",
            "hasUncommittedChanges": true,
        });

        let (_id, summary) = propose(&pool, "open_pull_request", &payload, "2026-12-30T10:00:00Z")
            .await
            .unwrap();
        assert!(summary.contains("Open draft pull request"), "{summary}");
        assert!(summary.contains("github.com/acme/astryn"), "{summary}");
        assert!(summary.contains("feat/pr-tool -> main"), "{summary}");
        assert!(summary.contains("2 commits, 01234567"), "{summary}");
        assert!(
            summary.contains("uncommitted changes are not included"),
            "{summary}"
        );
        assert!(summary.contains("(project astryn)"), "{summary}");
        assert!(!summary.contains('\n'));
        assert!(!summary.contains('\u{202E}'));
        assert!(!summary.contains("u:pw"));

        // Mismatched repoSpec is refused.
        let mut bad_repo = payload.clone();
        bad_repo["repoSpec"] = json!("github.com/other/repo");
        assert!(propose(
            &pool,
            "open_pull_request",
            &bad_repo,
            "2026-12-30T10:00:00Z"
        )
        .await
        .is_err());

        // Missing project is refused.
        let mut missing_proj = payload.clone();
        missing_proj["projectId"] = json!(99);
        assert_eq!(
            propose(
                &pool,
                "open_pull_request",
                &missing_proj,
                "2026-12-30T10:00:00Z"
            )
            .await
            .unwrap_err(),
            sessions::UNKNOWN_PROJECT_MSG
        );

        // Remote with credentials is refused.
        let mut cred_remote = payload;
        cred_remote["remote"] = json!("https://alice:secret@github.com/acme/astryn.git");
        assert_eq!(
            propose(
                &pool,
                "open_pull_request",
                &cred_remote,
                "2026-12-30T10:00:00Z"
            )
            .await
            .unwrap_err(),
            pull_request::BAD_REMOTE_MSG
        );
    }

    #[tokio::test]
    async fn reschedule_task_propose_summary_refuses_unknown_or_closed_reuses_pending_and_updates_local(
    ) {
        let (_d, pool) = temp_pool().await;
        crate::local_tasks::db::ensure_seeded(&pool).await.unwrap();
        let tree = crate::local_tasks::db::load_tree(&pool).await.unwrap();
        let list_id = tree.lists[0].id.clone();
        let done_status = tree
            .statuses
            .iter()
            .find(|s| s.category == "completed")
            .unwrap()
            .id
            .clone();

        let open_task = crate::local_tasks::db::create_task(
            &pool,
            &crate::local_tasks::db::CreateTaskInput {
                list_id: list_id.clone(),
                title: "Ship week tool".into(),
                due_date: Some("2026-12-30".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let closed_task = crate::local_tasks::db::create_task(
            &pool,
            &crate::local_tasks::db::CreateTaskInput {
                list_id,
                title: "Already done".into(),
                due_date: Some("2026-12-30".into()),
                status_id: Some(done_status),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let now_str = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant(now_str).unwrap();

        // Unknown and closed tasks are refused.
        assert_eq!(
            propose(
                &pool,
                "reschedule_task",
                &json!({ "source": "local-tasks", "id": "missing", "dueDate": "2027-01-01" }),
                now_str,
            )
            .await
            .unwrap_err(),
            TASK_NOT_FOUND_MSG
        );
        assert_eq!(
            propose(
                &pool,
                "reschedule_task",
                &json!({ "source": "local-tasks", "id": closed_task.id, "dueDate": "2027-01-01" }),
                now_str,
            )
            .await
            .unwrap_err(),
            TASK_NOT_FOUND_MSG
        );

        // Propose builds summary with target date, identifier, title, and old date.
        let args = json!({
            "source": "local-tasks",
            "id": open_task.id,
            "dueDate": "2027-01-02",
        });
        let (id1, s1) = propose(&pool, "reschedule_task", &args, now_str)
            .await
            .unwrap();
        assert_eq!(
            s1,
            format!(
                "Move task to Sat 2 Jan 2027 ({}: Ship week tool, currently due Wed 30 Dec 2026)",
                open_task.identifier
            )
        );

        // Reuses existing pending row for identical kind + payload.
        let (id2, s2) = propose(&pool, "reschedule_task", &args, now_str)
            .await
            .unwrap();
        assert_eq!(id1, id2);
        assert_eq!(s1, s2);

        // Refuses when the source module is turned off at approval time.
        let err = run_reschedule_task(
            &pool,
            &args,
            now,
            |_| false,
            |_, _, _| async { panic!("must not run when module is off") },
        )
        .await
        .unwrap_err();
        assert_eq!(err, MODULE_OFF_MSG);

        // Refuses if the approval waited overnight and the target date is now in the past.
        let late = calendar::parse_instant("2027-01-03T00:00:00Z").unwrap();
        let err = run_reschedule_task(
            &pool,
            &args,
            late,
            |_| true,
            |_, _, _| async { panic!("must not move to a past date") },
        )
        .await
        .unwrap_err();
        assert_eq!(err, tools::PAST_DATE_MSG);

        // Applies real local-task update via dueDate-only TaskPatch.
        let p = pool.clone();
        let msg = run_reschedule_task(
            &pool,
            &args,
            now,
            |m| m == ModuleId::LocalTasks,
            |source, task_id, date_str| async move {
                assert_eq!(source, "local-tasks");
                let patch: crate::local_tasks::db::TaskPatch =
                    serde_json::from_value(json!({ "dueDate": date_str }))
                        .map_err(|_| "Internal error.".to_string())?;
                let updated = crate::local_tasks::db::update_task(&p, &task_id, &patch)
                    .await
                    .map_err(|e| crate::commands::CmdError::from(e).to_string())?;
                Ok(updated.identifier)
            },
        )
        .await
        .unwrap();
        assert_eq!(
            msg,
            format!("Moved {} to 2027-01-02.", open_task.identifier)
        );

        let reloaded = crate::local_tasks::db::get_task(&pool, &open_task.id)
            .await
            .unwrap();
        assert_eq!(reloaded.due_date.as_deref(), Some("2027-01-02"));
        assert_eq!(reloaded.title, "Ship week tool");
    }

    #[tokio::test]
    async fn save_knowledge_page_propose_approve_new_page_stale_edit_and_bad_path() {
        let (_d, pool) = temp_pool().await;
        let data_dir = tempfile::tempdir().unwrap();
        let now_str = "2026-12-31T15:37:22Z";
        let now = calendar::parse_instant(now_str).unwrap();
        knowledge::set_data_dir(&pool, data_dir.path().to_path_buf(), now_str)
            .await
            .unwrap();
        let saved_data = knowledge::data_dir(&pool).await.unwrap().unwrap();
        let kdir = knowledge::knowledge_dir(&saved_data);

        // Paths outside the folder cannot be proposed.
        for bad in ["../escape.md", "/etc/passwd", r"a\b.md"] {
            assert!(knowledge::prepare_save(
                &pool,
                &json!({ "path": bad, "title": "Bad", "body": "Nope" }),
                now_str,
            )
            .await
            .is_err());
            assert!(propose(
                &pool,
                "save_knowledge_page",
                &json!({ "path": bad, "before": null, "content": "Nope" }),
                now_str,
            )
            .await
            .is_err());
        }

        // Propose and approve a new page end to end.
        let new_payload = knowledge::prepare_save(
            &pool,
            &json!({
                "path": "people/sam.md",
                "title": "Sam",
                "body": "Sam leads ops.",
            }),
            now_str,
        )
        .await
        .unwrap();
        let new_val = serde_json::to_value(&new_payload).unwrap();
        let (id, summary) = propose(&pool, "save_knowledge_page", &new_val, now_str)
            .await
            .unwrap();
        assert_eq!(summary, "Create knowledge page \"people/sam.md\"");
        let page_file = kdir.join("people/sam.md");
        assert!(!page_file.exists());

        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let d = digest(&row.kind, &row.payload);
        let p = pool.clone();
        let done = approve_inner(
            &pool,
            id,
            &d,
            now,
            |k| k == "save_knowledge_page",
            |_, v| async move {
                let payload = knowledge::validate_payload(&v)?;
                knowledge::save_page(&p, payload, now).await
            },
        )
        .await
        .unwrap();
        assert_eq!(done.status, "done");
        assert_eq!(
            std::fs::read_to_string(&page_file).unwrap(),
            new_payload.content
        );

        // A page edited after the proposal fails and keeps the external edit.
        let edit_now_str = "2026-12-31T15:38:00Z";
        let edit_now = calendar::parse_instant(edit_now_str).unwrap();
        let edit_payload = knowledge::prepare_save(
            &pool,
            &json!({
                "path": "people/sam.md",
                "body": "Proposed update.",
            }),
            edit_now_str,
        )
        .await
        .unwrap();
        let edit_val = serde_json::to_value(&edit_payload).unwrap();
        let (edit_id, edit_summary) =
            propose(&pool, "save_knowledge_page", &edit_val, edit_now_str)
                .await
                .unwrap();
        assert_eq!(edit_summary, "Change knowledge page \"people/sam.md\"");

        std::fs::write(&page_file, "External edit").unwrap();

        let edit_row = store::get_approval(&pool, edit_id).await.unwrap().unwrap();
        let edit_d = digest(&edit_row.kind, &edit_row.payload);
        let p2 = pool.clone();
        let failed = approve_inner(
            &pool,
            edit_id,
            &edit_d,
            edit_now,
            |k| k == "save_knowledge_page",
            |_, v| async move {
                let payload = knowledge::validate_payload(&v)?;
                knowledge::save_page(&p2, payload, edit_now).await
            },
        )
        .await
        .unwrap();
        assert_eq!(failed.status, "failed");
        assert_eq!(
            failed.result.as_deref(),
            Some("The page changed. Ask again.")
        );
        assert_eq!(
            std::fs::read_to_string(&page_file).unwrap(),
            "External edit"
        );
    }

    #[tokio::test]
    async fn save_skill_propose_approve_keeps_frontmatter_backs_up_and_refuses_bad_paths() {
        let (_d, pool) = temp_pool().await;
        let data_dir = tempfile::tempdir().unwrap();
        let now_str = "2026-12-31T15:37:22Z";
        let now = calendar::parse_instant(now_str).unwrap();
        knowledge::set_data_dir(&pool, data_dir.path().to_path_buf(), now_str)
            .await
            .unwrap();
        let saved_data = knowledge::data_dir(&pool).await.unwrap().unwrap();
        let skills_root = skills::skills_dir(&saved_data);

        for bad in ["people/sam.md", "../x/SKILL.md"] {
            assert!(propose(
                &pool,
                "save_skill",
                &json!({ "path": bad, "before": null, "content": "Nope" }),
                now_str,
            )
            .await
            .is_err());
        }

        // Propose and approve a new skill.
        let new_payload = skills::prepare_save(
            &pool,
            &json!({
                "name": "my-skill",
                "description": "Help with release notes.",
                "instructions": "Collect merged PRs."
            }),
        )
        .await
        .unwrap();
        let new_val = serde_json::to_value(&new_payload).unwrap();
        let (id, summary) = propose(&pool, "save_skill", &new_val, now_str)
            .await
            .unwrap();
        assert_eq!(
            summary,
            "Create skill \"my-skill\". The assistant will follow it as your instructions."
        );
        let skill_file = skills_root.join("my-skill/SKILL.md");
        assert!(!skill_file.exists());

        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let d = digest(&row.kind, &row.payload);
        let p = pool.clone();
        let done = approve_inner(
            &pool,
            id,
            &d,
            now,
            |k| k == "save_skill",
            |_, v| async move {
                let payload = skills::validate_payload(&v)?;
                skills::save_skill(&p, payload, now).await
            },
        )
        .await
        .unwrap();
        assert_eq!(done.status, "done");
        assert_eq!(
            std::fs::read_to_string(&skill_file).unwrap(),
            new_payload.content
        );

        // Add an extra frontmatter line, then propose and approve a change.
        let with_extra = "---\nname: my-skill\ndescription: \"Help with release notes.\"\ncustom: keep-me\n---\n\nCollect merged PRs.\n";
        std::fs::write(&skill_file, with_extra).unwrap();

        let edit_now_str = "2026-12-31T15:39:00Z";
        let edit_now = calendar::parse_instant(edit_now_str).unwrap();
        let edit_payload = skills::prepare_save(
            &pool,
            &json!({
                "name": "my-skill",
                "description": "Write release notes.",
                "instructions": "Collect merged PRs and group them."
            }),
        )
        .await
        .unwrap();
        let edit_val = serde_json::to_value(&edit_payload).unwrap();
        let (edit_id, edit_summary) = propose(&pool, "save_skill", &edit_val, edit_now_str)
            .await
            .unwrap();
        assert_eq!(
            edit_summary,
            "Change skill \"my-skill\". The assistant will follow it as your instructions."
        );

        let edit_row = store::get_approval(&pool, edit_id).await.unwrap().unwrap();
        let edit_d = digest(&edit_row.kind, &edit_row.payload);
        let p2 = pool.clone();
        let edit_done = approve_inner(
            &pool,
            edit_id,
            &edit_d,
            edit_now,
            |k| k == "save_skill",
            |_, v| async move {
                let payload = skills::validate_payload(&v)?;
                skills::save_skill(&p2, payload, edit_now).await
            },
        )
        .await
        .unwrap();
        assert_eq!(edit_done.status, "done");
        assert_eq!(
            std::fs::read_to_string(&skill_file).unwrap(),
            "---\nname: my-skill\ndescription: \"Write release notes.\"\ncustom: keep-me\n---\n\nCollect merged PRs and group them.\n"
        );
        let backup =
            knowledge::backups_dir(&saved_data).join("Skills/my-skill/SKILL.20261231-153900.md");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), with_extra);
    }

    #[tokio::test]
    async fn new_task_comment_and_reminder_approvals_run_once_and_refuse_bad_states() {
        let (_d, pool) = temp_pool().await;
        let now_str = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant(now_str).unwrap();

        // Seed one Linear issue + one Google Task + one reminder.
        let rec = crate::db::issues::IssueRecord {
            id: "i1".into(),
            identifier: "ENG-1".into(),
            title: "Fix login".into(),
            description: Some("Old desc".into()),
            due_date: Some("2027-01-01".into()),
            started_at: None,
            completed_at: None,
            priority: 2,
            url: "https://linear.app/i1".into(),
            state_id: Some("s_todo".into()),
            state_name: Some("Todo".into()),
            state_type: Some("unstarted".into()),
            state_color: Some("#aaa".into()),
            assignee_id: Some("u1".into()),
            assignee_name: Some("Ada".into()),
            team_id: Some("t1".into()),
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
        };
        let mut tx = pool.begin().await.unwrap();
        crate::db::issues::upsert_issue(&mut tx, &rec)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        crate::db::google_tasks::upsert_lists(
            &pool,
            &[crate::google::tasks::ParsedList {
                id: "L1".into(),
                title: "Home".into(),
            }],
        )
        .await
        .unwrap();
        let rem_id = store::add_reminder(&pool, "Call Sam", "2027-01-02T04:00:00Z", now_str)
            .await
            .unwrap();

        let opts = tasks::LinearOptionsData {
            teams: vec![
                tasks::OptionItem {
                    id: "t1".into(),
                    name: "ENG".into(),
                },
                tasks::OptionItem {
                    id: "t2".into(),
                    name: "OPS".into(),
                },
            ],
            projects: vec![tasks::OptionItem {
                id: "p1".into(),
                name: "Alpha".into(),
            }],
            states: vec![
                crate::linear::issues::WorkflowState {
                    id: "s_todo".into(),
                    name: "Todo".into(),
                    r#type: "unstarted".into(),
                    color: "#aaa".into(),
                    team_id: "t1".into(),
                },
                crate::linear::issues::WorkflowState {
                    id: "s_done".into(),
                    name: "Done".into(),
                    r#type: "completed".into(),
                    color: "#0a0".into(),
                    team_id: "t1".into(),
                },
                crate::linear::issues::WorkflowState {
                    id: "s_ops".into(),
                    name: "OPS Todo".into(),
                    r#type: "unstarted".into(),
                    color: "#888".into(),
                    team_id: "t2".into(),
                },
            ],
            members: vec![crate::linear::issues::TeamOptionUser {
                id: "u1".into(),
                name: "Ada".into(),
                team_ids: vec!["t1".into()],
            }],
            labels: vec![crate::linear::issues::TeamOptionLabel {
                id: "l1".into(),
                name: Some("bug".into()),
                team_id: Some("t1".into()),
            }],
            cycles: Vec::new(),
        };

        // 1. Unknown task and reminder refused before approval.
        assert_eq!(
            propose(
                &pool,
                "edit_task",
                &json!({ "source": "linear", "id": "ENG-999", "done": true }),
                now_str,
            )
            .await
            .unwrap_err(),
            TASK_NOT_FOUND_MSG
        );
        assert_eq!(
            propose(
                &pool,
                "delete_task_item",
                &json!({ "source": "google-tasks", "id": "gt_missing" }),
                now_str,
            )
            .await
            .unwrap_err(),
            TASK_NOT_FOUND_MSG
        );
        assert_eq!(
            propose(
                &pool,
                "comment_on_linear_issue",
                &json!({ "id": "ENG-999", "body": "Hi" }),
                now_str,
            )
            .await
            .unwrap_err(),
            TASK_NOT_FOUND_MSG
        );
        assert_eq!(
            propose(&pool, "complete_reminder", &json!({ "id": 999 }), now_str)
                .await
                .unwrap_err(),
            tasks::REMINDER_NOT_FOUND_MSG
        );
        assert_eq!(
            propose(&pool, "delete_reminder", &json!({ "id": 999 }), now_str)
                .await
                .unwrap_err(),
            tasks::REMINDER_NOT_FOUND_MSG
        );

        // 2. create_task (google-tasks without listId resolves default list, approves once, second approve refused).
        let (gt_id, gt_sum) = propose(
            &pool,
            "create_task",
            &json!({ "source": "google-tasks", "title": "Buy milk" }),
            now_str,
        )
        .await
        .unwrap();
        assert!(gt_sum.contains("in list Home"), "{gt_sum}");
        let gt_row = store::get_approval(&pool, gt_id).await.unwrap().unwrap();
        let gt_digest = digest(&gt_row.kind, &gt_row.payload);
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let done = approve_inner(
            &pool,
            gt_id,
            &gt_digest,
            now,
            |_| true,
            |_, v| async move {
                run_create_task(
                    &v,
                    |_| true,
                    || async { panic!("not linear") },
                    || async {
                        Ok(vec![tasks::OptionItem {
                            id: "gt_L1".into(),
                            name: "Home".into(),
                        }])
                    },
                    |_| async { panic!("not linear") },
                    |input| async move {
                        assert_eq!(input.list_id, "gt_L1");
                        assert_eq!(input.title, "Buy milk");
                        c.fetch_add(1, Ordering::SeqCst);
                        Ok("GT-1".into())
                    },
                )
                .await
            },
        )
        .await
        .unwrap();
        assert_eq!(done.status, "done");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let second = approve_inner(
            &pool,
            gt_id,
            &gt_digest,
            now,
            |_| true,
            |_, _| async move { panic!("must not run twice") },
        )
        .await
        .unwrap_err();
        assert_eq!(second, ALREADY_HANDLED_MSG);

        // 3. edit_task (Linear done=true resolves first completed state; null clears fields).
        let opts_c = opts.clone();
        let msg = run_edit_task(
            &pool,
            &json!({
                "source": "linear",
                "id": "ENG-1",
                "done": true,
                "dueDate": null,
                "description": null,
                "assigneeId": null,
                "projectId": null,
            }),
            |m| m == ModuleId::Linear,
            || async move { Ok(opts_c) },
            |id, patch| async move {
                assert_eq!(id, "i1");
                assert_eq!(patch.state_id.as_deref(), Some("s_done"));
                assert_eq!(patch.due_date, Some(None));
                assert_eq!(patch.description, Some(None));
                assert_eq!(patch.assignee_id, Some(None));
                assert_eq!(patch.project_id, Some(None));
                Ok("ENG-1".into())
            },
            |_, _| async { panic!("not google") },
        )
        .await
        .unwrap();
        assert_eq!(msg, "Updated Linear task ENG-1.");

        // 4. Cross-team state refused on approve.
        let opts_c = opts.clone();
        let cross = run_edit_task(
            &pool,
            &json!({
                "source": "linear",
                "id": "ENG-1",
                "stateId": "s_ops",
            }),
            |_| true,
            || async move { Ok(opts_c) },
            |_, _| async { panic!("must refuse cross-team state") },
            |_, _| async { panic!("not google") },
        )
        .await
        .unwrap_err();
        assert!(cross.contains("does not belong"), "{cross}");

        // 5. Module off refused on approve without running.
        let err = run_comment_on_linear_issue(
            &pool,
            &json!({ "id": "ENG-1", "body": "Hi" }),
            false,
            |_, _, _| async { panic!("must not run when module off") },
        )
        .await
        .unwrap_err();
        assert_eq!(err, MODULE_OFF_MSG);

        // 6. delete_task_item on missing row at approve time returns TASK_NOT_FOUND_MSG.
        let (del_id, del_sum) = propose(
            &pool,
            "delete_task_item",
            &json!({ "source": "linear", "id": "ENG-1" }),
            now_str,
        )
        .await
        .unwrap();
        assert!(del_sum.contains("Delete Linear task ENG-1"), "{del_sum}");
        assert!(
            del_sum.contains("Linear keeps it in the trash for 30 days."),
            "{del_sum}"
        );
        sqlx::query("DELETE FROM issues WHERE id = 'i1'")
            .execute(&pool)
            .await
            .unwrap();
        let del_row = store::get_approval(&pool, del_id).await.unwrap().unwrap();
        let del_err = run_delete_task_item(
            &pool,
            &serde_json::from_str::<Value>(&del_row.payload).unwrap(),
            |_| true,
            |_, _| async { panic!("must not delete missing task") },
        )
        .await
        .unwrap_err();
        assert_eq!(del_err, TASK_NOT_FOUND_MSG);

        // 7. Reminder complete & delete (found -> succeeds once; deleted -> REMINDER_NOT_FOUND_MSG).
        let (cr_id, cr_sum) = propose(
            &pool,
            "complete_reminder",
            &json!({ "id": rem_id }),
            now_str,
        )
        .await
        .unwrap();
        assert!(cr_sum.contains("Complete reminder"), "{cr_sum}");
        assert!(cr_sum.contains("Call Sam"), "{cr_sum}");
        let stored: Value = serde_json::from_str(
            &store::get_approval(&pool, cr_id)
                .await
                .unwrap()
                .unwrap()
                .payload,
        )
        .unwrap();
        let p = pool.clone();
        let cr_msg = run_complete_reminder(&pool, &stored, true, move |id| async move {
            store::complete_reminder(&p, id, now_str)
                .await
                .map_err(|_| "Internal error.".to_string())
        })
        .await
        .unwrap();
        assert!(cr_msg.contains("Completed reminder"), "{cr_msg}");
        // Completing an already-done reminder is refused.
        assert_eq!(
            run_complete_reminder(&pool, &stored, true, |_| async { panic!("already done") })
                .await
                .unwrap_err(),
            tasks::REMINDER_NOT_FOUND_MSG
        );
        let p2 = pool.clone();
        run_delete_reminder(&pool, &stored, true, move |id| async move {
            store::delete_reminder(&p2, id)
                .await
                .map(|_| ())
                .map_err(|_| "Internal error.".to_string())
        })
        .await
        .unwrap();
        assert_eq!(
            run_delete_reminder(&pool, &stored, true, |_| async {
                panic!("already deleted")
            })
            .await
            .unwrap_err(),
            tasks::REMINDER_NOT_FOUND_MSG
        );

        // A new reminder that gets the old id is not the one that was approved.
        let reused = store::add_reminder(&pool, "Pay rent", "2099-01-01T00:00:00Z", now_str)
            .await
            .unwrap();
        assert_eq!(reused, rem_id);
        assert_eq!(
            run_delete_reminder(&pool, &stored, true, |_| async {
                panic!("must not delete another reminder")
            })
            .await
            .unwrap_err(),
            tasks::REMINDER_NOT_FOUND_MSG
        );
    }

    #[tokio::test]
    async fn setting_a_reminder_waits_and_adds_it_once_after_approval() {
        let (_d, pool) = temp_pool().await;
        let now = "2026-12-30T10:00:00Z";
        let args = json!({ "text": " call Rafi ", "dueAt": "2026-12-30T17:00:00+06:00" });

        let (id, summary) = propose(&pool, "set_reminder", &args, now).await.unwrap();

        assert!(
            summary.starts_with("Set reminder \"call Rafi\" (due "),
            "{summary}"
        );
        assert!(store::list_reminders(&pool).await.unwrap().is_empty());
        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let stored: Value = serde_json::from_str(&row.payload).unwrap();
        assert_eq!(
            stored,
            json!({ "text": "call Rafi", "dueAt": "2026-12-30T11:00:00Z" })
        );

        run_set_reminder(&pool, &stored, true, now).await.unwrap();
        let open = store::list_reminders(&pool).await.unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].text, "call Rafi");

        let err = run_set_reminder(&pool, &stored, false, now)
            .await
            .unwrap_err();
        assert_eq!(err, MODULE_OFF_MSG);
        assert!(propose(
            &pool,
            "set_reminder",
            &json!({ "text": "x", "dueAt": "2026-12-30T11:00:00Z", "more": 1 }),
            now
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn reopening_keeps_the_time_and_only_a_future_one_alerts_again() {
        let (_d, pool) = temp_pool().await;
        let now = "2026-12-30T10:00:00Z";
        let later = store::add_reminder(&pool, "later", "2026-12-30T12:00:00Z", now)
            .await
            .unwrap();
        let overdue = store::add_reminder(&pool, "overdue", "2026-12-30T09:00:00Z", now)
            .await
            .unwrap();
        for id in [later, overdue] {
            store::complete_reminder(&pool, id, now).await.unwrap();
        }

        for id in [later, overdue] {
            let (approval, summary) = propose(&pool, "reopen_reminder", &json!({ "id": id }), now)
                .await
                .unwrap();
            assert!(summary.starts_with("Reopen reminder #"), "{summary}");
            let row = store::get_approval(&pool, approval).await.unwrap().unwrap();
            let stored: Value = serde_json::from_str(&row.payload).unwrap();
            run_reopen_reminder(&pool, &stored, true, now)
                .await
                .unwrap();
            // Already open, so a second run changes nothing.
            assert_eq!(
                run_reopen_reminder(&pool, &stored, true, now).await,
                Err(tasks::REMINDER_NOT_DONE_MSG.to_string())
            );
        }

        let claimed = store::claim_due_reminders(&pool, now).await.unwrap();
        assert!(claimed.is_empty(), "an overdue one must not alert at once");
        let claimed = store::claim_due_reminders(&pool, "2026-12-30T12:00:00Z")
            .await
            .unwrap();
        assert_eq!(claimed.iter().map(|r| r.id).collect::<Vec<_>>(), [later]);

        assert_eq!(
            propose(&pool, "reopen_reminder", &json!({ "id": overdue }), now).await,
            Err(tasks::REMINDER_NOT_DONE_MSG.to_string())
        );
        store::delete_reminder(&pool, overdue).await.unwrap();
        assert_eq!(
            propose(&pool, "reopen_reminder", &json!({ "id": overdue }), now).await,
            Err(tasks::REMINDER_NOT_FOUND_MSG.to_string())
        );
    }
}
