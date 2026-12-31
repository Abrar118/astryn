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
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

use super::store::{self, ApprovalRow};
use crate::commands::AppState;
use crate::google::calendar;
use crate::mcp;
use crate::mcp::tools::Gate;

pub const APPROVALS_CHANGED_EVENT: &str = "assistant-approvals-changed";
const MAX_SUMMARY_TEXT_CHARS: usize = 200;
const MAX_MEMORY_CHARS: usize = 300;
const MAX_APPROVAL_AGE: Duration = Duration::hours(24);
const MAX_APPROVAL_RESULT_CHARS: usize = 2_000;
pub(crate) const WRONG_DIGEST_MSG: &str = "This changed. Look at it again.";
pub(crate) const TOO_OLD_MSG: &str = "This request is too old. Ask again.";
pub(crate) const ALREADY_HANDLED_MSG: &str = "Already handled.";
pub(crate) const NOT_FOUND_MSG: &str = "Approval request not found.";
pub(crate) const MODULE_OFF_MSG: &str = "That module is turned off.";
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
        _ => Err(format!("Cannot summarize action \"{kind}\".")),
    }
}

fn validate_proposal(kind: &str, args: &Value) -> Result<(), String> {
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
    validate_proposal(kind, args)?;
    let mut summary = summarize(kind, args)?;
    if let Some(name) = target_name(pool, kind, args)
        .await
        .map_err(|_| "Internal error.".to_string())?
    {
        let _ = write!(&mut summary, " ({})", clean_text(&name));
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

pub async fn approve(
    app: &AppHandle,
    id: i64,
    expected_digest: &str,
) -> Result<ApprovalRow, String> {
    let state = app.state::<AppState>();
    let now = OffsetDateTime::now_utc();
    let app_for_run = app.clone();
    let pool_for_mem = state.pool.clone();
    let now_for_mem = calendar::format_instant(now);
    let res = approve_inner(
        &state.pool,
        id,
        expected_digest,
        now,
        |kind| kind == "propose_memory" || mcp::tools::find(&state, kind).is_some(),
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
}
