//! Read-only tools over the Gmail cache: unread inbox threads, unanswered
//! threads, search across cached mail, and one thread's messages. They answer
//! with a picked set of fields and bounded sizes so one call stays small and no
//! extra column is exposed.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager};

use super::tools::{parse, R};
use crate::commands::gmail::MailMessage;
use crate::commands::{self, AppState};
use crate::db::gmail as mdb;
use crate::google::gmail::{self, AccountMail, MailThread};
use crate::google::{gmail_attachments as attachments, gmail_send};
use crate::modules::ModuleId;

const MAX_THREADS: usize = 50;
const MAX_MESSAGES: usize = 10;
const MAX_BODY_CHARS: usize = 6_000;
const MAX_SEARCH_LIMIT: i64 = 20;
const DEFAULT_SEARCH_LIMIT: i64 = 10;
const MAX_SEARCH_QUERY_CHARS: usize = 300;
const MAX_SEARCH_WORDS: usize = 12;
const MAX_SEARCH_SNIPPET_CHARS: usize = 300;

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentArgs {
    account_id: String,
    message_id: String,
    number: usize,
}

pub(super) fn check_attachment_args(args: Value) -> Result<(), String> {
    parse::<AttachmentArgs>(args).map(|_| ())
}

/// A GET on the Gmail API as one of the owner's Gmail accounts.
async fn gmail_get(state: &AppState, account_id: &str, url: &str) -> Result<Value, String> {
    let account = crate::db::google::load_account(&state.pool, account_id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .filter(|a| a.services.contains(&ModuleId::Gmail))
        .ok_or_else(|| "No Gmail account with that accountId.".to_string())?;
    state
        .google
        .account(&account.id)
        .get_json(url)
        .await
        .map_err(|e| crate::commands::google::map_google_err(e).to_string())
}

pub async fn list_mail_attachments(state: &AppState, args: Value) -> R {
    let a = parse::<ThreadArgs>(args)?;
    if !gmail::valid_id(&a.thread_id) {
        return Err("Invalid threadId.".to_string());
    }
    let url = gmail_send::thread_url(&a.thread_id);
    let thread = gmail_get(state, &a.account_id, &url).await?;
    let files: Vec<_> = thread["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(attachments::of_message)
        .take(MAX_THREADS)
        .collect();
    Ok(json!(files))
}

pub async fn read_mail_attachment(state: &AppState, args: Value) -> R {
    let a = parse::<AttachmentArgs>(args)?;
    if !gmail::valid_id(&a.message_id) {
        return Err("Invalid messageId.".to_string());
    }
    let url = attachments::message_url(&a.message_id);
    let message = gmail_get(state, &a.account_id, &url).await?;
    let file = attachments::of_message(&message)
        .into_iter()
        .find(|f| f.number == a.number)
        .ok_or_else(|| "No attachment with that number.".to_string())?;
    file.readable()?;
    let bytes = match (&file.attachment_id, file.inline_bytes()) {
        (_, Some(bytes)) => bytes,
        (Some(id), None) => {
            let url = attachments::attachment_url(&a.message_id, id)
                .ok_or_else(|| "That attachment couldn't be read.".to_string())?;
            gmail_get(state, &a.account_id, &url).await?["data"]
                .as_str()
                .and_then(attachments::decode)
                .ok_or_else(|| "That attachment couldn't be read.".to_string())?
        }
        (None, None) => return Err("That attachment couldn't be read.".to_string()),
    };
    let name = file.name.clone();
    // Reading a PDF is CPU work.
    let text = tauri::async_runtime::spawn_blocking(move || file.text(&bytes))
        .await
        .map_err(|_| "That attachment couldn't be read.".to_string())??;
    Ok(json!({ "name": name, "text": text }))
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchArgs {
    query: String,
    account_id: Option<String>,
    limit: Option<i64>,
}

fn validate_search(args: Value) -> Result<(Vec<String>, Option<String>, i64), String> {
    let a = parse::<SearchArgs>(args)?;
    let trimmed = a.query.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_SEARCH_QUERY_CHARS {
        return Err("Query must be 1 to 300 characters.".to_string());
    }
    let words: Vec<String> = trimmed
        .split_whitespace()
        .take(MAX_SEARCH_WORDS)
        .map(str::to_string)
        .collect();
    if words.is_empty() {
        return Err("Query must be 1 to 300 characters.".to_string());
    }
    let limit = a.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
    if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
        return Err("limit must be between 1 and 20.".to_string());
    }
    let account_id = match a.account_id {
        Some(aid) if !aid.is_empty() => {
            if !crate::google::valid_account_id(&aid) {
                return Err("Invalid accountId.".to_string());
            }
            Some(aid)
        }
        _ => None,
    };
    Ok((words, account_id, limit))
}

pub(super) fn check_search_args(args: Value) -> Result<(), String> {
    validate_search(args).map(|_| ())
}

fn format_search_hits(hits: &[AccountMail]) -> Vec<Value> {
    hits.iter()
        .map(|h| {
            let m = &h.mail;
            let raw_text = m
                .body_text
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&m.snippet);
            let mut row = Map::new();
            row.insert("accountId".into(), json!(h.account_id));
            if let Some(email) = &h.account_email {
                row.insert("accountEmail".into(), json!(email));
            }
            row.insert("threadId".into(), json!(m.thread_id));
            if let Some(name) = &m.from_name {
                row.insert("fromName".into(), json!(name));
            }
            if let Some(addr) = &m.from_addr {
                row.insert("fromAddr".into(), json!(addr));
            }
            row.insert("subject".into(), json!(m.subject));
            row.insert(
                "snippet".into(),
                json!(cut_chars(raw_text, MAX_SEARCH_SNIPPET_CHARS)),
            );
            row.insert("dateMs".into(), json!(m.date_ms));
            row.insert("unread".into(), json!(m.unread));
            row.insert("sent".into(), json!(m.sent));
            Value::Object(row)
        })
        .collect()
}

pub async fn search_mail(state: &AppState, args: Value) -> R {
    let (words, account_id, limit) = validate_search(args)?;
    let hits = mdb::search_mails(&state.pool, &words, account_id.as_deref(), limit)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    Ok(json!(format_search_hits(&hits)))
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

    #[test]
    fn search_mail_validates_query_and_limit() {
        assert!(check_search_args(json!({ "query": "invoice" })).is_ok());
        assert!(check_search_args(json!({ "query": "invoice", "limit": 20 })).is_ok());
        assert!(check_search_args(json!({ "query": "  " })).is_err());
        assert!(check_search_args(json!({ "query": "x".repeat(301) })).is_err());
        assert!(check_search_args(json!({ "query": "ok", "limit": 0 })).is_err());
        assert!(check_search_args(json!({ "query": "ok", "limit": 21 })).is_err());
        assert!(check_search_args(json!({ "query": "ok", "accountId": "bad/id" })).is_err());
    }

    #[tokio::test]
    async fn search_mail_finds_read_and_unread_and_escapes_like() {
        let (_d, state) = crate::commands::test_state(&[crate::modules::ModuleId::Gmail]).await;
        crate::db::google::upsert_account(&state.pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let mut read_m = crate::google::gmail::ParsedMail {
            id: "m1".into(),
            thread_id: "t1".into(),
            from_name: Some("Bob".into()),
            from_addr: Some("bob@x.example".into()),
            subject: "50% quota_report".into(),
            snippet: "old snippet".into(),
            date_ms: 100,
            category: "primary".into(),
            unread: false,
            in_inbox: true,
            ..Default::default()
        };
        read_m.body_text = Some(format!("50% quota_report {}", "b".repeat(400)));
        mdb::replace_all(&state.pool, "a1", &[read_m], Some("1"), "now")
            .await
            .unwrap();

        let res = search_mail(&state, json!({ "query": "50% quota_report" }))
            .await
            .unwrap();
        let arr = res.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["threadId"], "t1");
        assert_eq!(arr[0]["unread"], false);
        assert_eq!(arr[0]["snippet"].as_str().unwrap().chars().count(), 300);

        // Unescaped `_` would match `quotaXreport`; escaped must return empty.
        let miss = search_mail(&state, json!({ "query": "quotaXreport" }))
            .await
            .unwrap();
        assert_eq!(miss.as_array().unwrap().len(), 0);

        // `load_thread` also returns read mail.
        let thread = mdb::load_thread(&state.pool, "a1", "t1").await.unwrap();
        assert_eq!(thread.len(), 1);
        assert!(!thread[0].unread);
    }
}
