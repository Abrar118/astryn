//! Approvals for assistant actions that change data or save memories.
//! Summaries are built in Rust from the stored arguments, never from model
//! prose, and `approve` runs the stored payload at most once after checking
//! digest, age, and module availability.

use std::fmt::Write;
use std::future::Future;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, Duration, OffsetDateTime, UtcOffset};

use super::store::{self, ApprovalRow};
use super::{engine, tools};
use crate::commands::AppState;
use crate::db::google as google_db;
use crate::google::{calendar, scopes, GoogleError};
use crate::mcp;
use crate::mcp::tools::Gate;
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
/// 200 characters with an ellipsis.
fn clean_text(s: &str) -> String {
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
    if out.chars().count() > MAX_SUMMARY_TEXT_CHARS {
        let cut = out
            .char_indices()
            .nth(MAX_SUMMARY_TEXT_CHARS - 1)
            .map(|(i, _)| i)
            .unwrap_or(out.len());
        out.truncate(cut);
        out.push('…');
    }
    out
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
    let tool = mcp::tools::TOOLS
        .iter()
        .find(|t| t.name == kind)
        .ok_or_else(|| "Unknown tool.".to_string())?;
    if tool.gate != Gate::Write {
        return Err("That tool does not require approval.".to_string());
    }
    mcp::tools::check_args(kind, args)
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
    let parsed_cal = if kind == "create_calendar_event" {
        let ev = tools::validate_create_calendar_event(args, now_dt)?;
        check_writable_calendar(pool, &ev.account_id, &ev.calendar_id).await?;
        Some(ev)
    } else {
        None
    };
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
    let now_for_mem = calendar::format_instant(now);
    let calendar_write_on = engine::load_settings(&state.pool)
        .await
        .is_ok_and(|s| s.calendar_write);
    let cal_enabled = state.module_active(ModuleId::GoogleCalendar) && calendar_write_on;
    let digest_for_run = expected_digest.to_string();
    let res = approve_inner(
        &state.pool,
        id,
        expected_digest,
        now,
        |kind| match kind {
            "propose_memory" => true,
            "create_calendar_event" => cal_enabled,
            _ => mcp::tools::find(&state, kind).is_some(),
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
            } else {
                mcp::tools::execute(&app_for_run, &kind, value).await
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
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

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
            other => panic!("add sample args for Write tool {other}"),
        }
    }

    #[test]
    fn every_write_tool_in_allowlist_has_a_summary() {
        for tool in mcp::tools::TOOLS {
            if tool.gate != Gate::Write {
                continue;
            }
            let args = sample_args(tool.name);
            let summary = summarize(tool.name, &args)
                .unwrap_or_else(|e| panic!("{} failed to summarize: {e}", tool.name));
            assert!(!summary.is_empty(), "{}", tool.name);
        }
        assert!(summarize("propose_memory", &sample_args("propose_memory")).is_ok());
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
}
