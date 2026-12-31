//! Read-only tools over the Gmail cache: unread inbox threads, unanswered
//! threads, and one thread's messages. They answer with a picked set of fields
//! and bounded sizes so one call stays small and no extra column is exposed.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager};

use super::tools::{parse, R};
use crate::commands;
use crate::commands::gmail::MailMessage;
use crate::google::gmail::MailThread;

const MAX_THREADS: usize = 50;
const MAX_MESSAGES: usize = 10;
const MAX_BODY_CHARS: usize = 6_000;

const THREAD_FIELDS: &[&str] = &[
    "accountId",
    "accountEmail",
    "threadId",
    "fromName",
    "fromAddr",
    "subject",
    "snippet",
    "dateMs",
    "messageCount",
];

const MESSAGE_FIELDS: &[&str] = &[
    "fromName", "fromAddr", "toAddrs", "subject", "dateMs", "sent",
];

/// The named fields of a serialized row, without the empty ones.
fn pick(row: &impl Serialize, fields: &[&str]) -> Map<String, Value> {
    let Ok(Value::Object(mut all)) = serde_json::to_value(row) else {
        return Map::new();
    };
    fields
        .iter()
        .filter_map(|f| Some((f.to_string(), all.remove(*f)?)))
        .filter(|(_, v)| !v.is_null())
        .collect()
}

fn cut_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].to_string(),
        None => s.to_string(),
    }
}

fn format_threads(threads: &[MailThread]) -> Vec<Value> {
    threads
        .iter()
        .take(MAX_THREADS)
        .map(|t| Value::Object(pick(t, THREAD_FIELDS)))
        .collect()
}

fn format_thread(messages: &[MailMessage]) -> Vec<Value> {
    let start = messages.len().saturating_sub(MAX_MESSAGES);
    messages[start..]
        .iter()
        .map(|m| {
            let mut row = pick(m, MESSAGE_FIELDS);
            let raw_text = m
                .body_text
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&m.snippet);
            row.insert("text".into(), json!(cut_chars(raw_text, MAX_BODY_CHARS)));
            Value::Object(row)
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadArgs {
    account_id: String,
    thread_id: String,
}

pub(super) fn check_thread_args(args: Value) -> Result<(), String> {
    parse::<ThreadArgs>(args).map(|_| ())
}

pub async fn list_mail(app: &AppHandle) -> R {
    let inbox = commands::gmail::list_gmail_inbox(app.state())
        .await
        .map_err(|e| e.to_string())?;
    Ok(json!(format_threads(&inbox.threads)))
}

pub async fn list_unanswered_mail(app: &AppHandle) -> R {
    let threads = commands::gmail::list_unanswered_mail(app.state())
        .await
        .map_err(|e| e.to_string())?;
    Ok(json!(format_threads(&threads)))
}

pub async fn get_mail_thread(app: &AppHandle, args: Value) -> R {
    let a = parse::<ThreadArgs>(args)?;
    let messages = commands::gmail::get_gmail_thread(app.state(), a.account_id, a.thread_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(json!(format_thread(&messages)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(i: usize) -> MailThread {
        MailThread {
            account_id: "a1".into(),
            account_email: Some("me@corp.example".into()),
            thread_id: format!("t{i}"),
            from_name: Some("Ada".into()),
            from_addr: Some("ada@x.example".into()),
            subject: format!("Subject {i}"),
            snippet: "preview".into(),
            date_ms: i as i64,
            category: "primary".into(),
            important: true,
            starred: true,
            message_count: 2,
        }
    }

    fn message(i: usize, body: Option<&str>) -> MailMessage {
        MailMessage {
            id: format!("m{i}"),
            from_name: Some("Ada".into()),
            from_addr: Some("ada@x.example".into()),
            to_addrs: vec!["me@corp.example".into()],
            cc_addrs: vec!["cc@corp.example".into()],
            subject: format!("Sub {i}"),
            snippet: format!("snip {i}"),
            date_ms: i as i64,
            body_text: body.map(str::to_string),
            unread: true,
            sent: i % 2 == 0,
        }
    }

    #[test]
    fn threads_are_capped_at_fifty_and_pick_only_allowed_fields() {
        let threads: Vec<MailThread> = (0..60).map(thread).collect();
        let rows = format_threads(&threads);
        assert_eq!(rows.len(), 50);
        let first = rows[0].as_object().unwrap();
        assert_eq!(first["accountId"], "a1");
        assert_eq!(first["accountEmail"], "me@corp.example");
        assert_eq!(first["threadId"], "t0");
        assert_eq!(first["fromName"], "Ada");
        assert_eq!(first["fromAddr"], "ada@x.example");
        assert_eq!(first["subject"], "Subject 0");
        assert_eq!(first["snippet"], "preview");
        assert_eq!(first["dateMs"], 0);
        assert_eq!(first["messageCount"], 2);
        assert!(!first.contains_key("category"));
        assert!(!first.contains_key("important"));
        assert!(!first.contains_key("starred"));
    }

    #[test]
    fn thread_keeps_newest_ten_oldest_first_and_cuts_text_at_six_thousand_chars() {
        let long = "é".repeat(6_500);
        let mut msgs: Vec<MailMessage> = (0..15).map(|i| message(i, Some("hi"))).collect();
        msgs[13].body_text = Some(long);
        msgs[14].body_text = None;

        let rows = format_thread(&msgs);
        assert_eq!(rows.len(), 10);
        let dates: Vec<i64> = rows.iter().map(|r| r["dateMs"].as_i64().unwrap()).collect();
        assert_eq!(dates, (5..15).collect::<Vec<_>>());

        let cut = rows[8]["text"].as_str().unwrap();
        assert_eq!(cut.chars().count(), 6_000);
        assert_eq!(rows[9]["text"], "snip 14");

        let obj = rows[9].as_object().unwrap();
        assert!(obj.contains_key("fromName"));
        assert!(obj.contains_key("fromAddr"));
        assert!(obj.contains_key("toAddrs"));
        assert!(obj.contains_key("subject"));
        assert!(obj.contains_key("dateMs"));
        assert!(obj.contains_key("sent"));
        assert!(obj.contains_key("text"));
        assert!(!obj.contains_key("id"));
        assert!(!obj.contains_key("ccAddrs"));
        assert!(!obj.contains_key("snippet"));
        assert!(!obj.contains_key("unread"));
    }
}
