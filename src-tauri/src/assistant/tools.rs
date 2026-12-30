//! Tools exposed to the local assistant in OpenAI function-calling format.
//! Read, Chat, Mail, and reminder tools run at once; Write tools and
//! `propose_memory` create pending approvals and never execute here.

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

use super::{approvals, store, triage};
use crate::commands::AppState;
use crate::google::calendar;
use crate::mcp;
use crate::mcp::tools::Gate;

const MAX_ARGS_BYTES: usize = 64 * 1024;
const MAX_RESULT_CHARS: usize = 24_000;
const MAX_ATTENTION_ITEMS: usize = 50;
const MAX_REMINDER_CHARS: usize = 300;
const MAX_REMINDER_DAYS: i64 = 365 * 2;
const INVALID_ARGS: &str = "Invalid arguments.";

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

/// The OpenAI `"tools"` array: every enabled MCP tool across all gates
/// except `generate_report`, plus the assistant's own reminder and memory tools.
pub fn definitions(state: &AppState) -> Vec<Value> {
    let mut out: Vec<Value> = mcp::tools::TOOLS
        .iter()
        .filter(|t| t.name != "generate_report" && t.owners.iter().any(|m| state.module_active(*m)))
        .map(|t| function_def(t.name, t.description, (t.schema)()))
        .collect();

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

pub async fn call(app: &AppHandle, name: &str, arguments: &str) -> Result<Outcome, String> {
    let args = parse_arguments(arguments)?;
    let state = app.state::<AppState>();
    let now = OffsetDateTime::now_utc();
    let now_str = calendar::format_instant(now);

    match name {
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
        "generate_report" => Err("Unknown tool, or it is not available right now.".to_string()),
        _ => {
            let tool = mcp::tools::find(&state, name)
                .ok_or_else(|| "Unknown tool, or it is not available right now.".to_string())?;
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
        let defs = definitions(&state);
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
        assert!(!names.contains(&"list_jira_tickets"));
    }
}
