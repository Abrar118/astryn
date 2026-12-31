//! Gmail: wire parsing (message metadata, history records), category grouping
//! of unread inbox threads and URL building. No I/O here.
//!
//! Only metadata is read (`format=metadata`: From, Subject, Date headers plus
//! the snippet and labels); bodies are never fetched.

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";

/// Unread inbox messages read in a full sync.
pub const MAX_UNREAD: usize = 200;
pub const LIST_PAGE: usize = 100;
/// History pages (500 records each) read per incremental sync.
pub const MAX_HISTORY_PAGES: usize = 10;
/// More changed messages than this is cheaper to re-read in full.
pub const MAX_CHANGED: usize = 200;
const SNIPPET_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Primary,
    Updates,
    Promotions,
    Social,
    Forums,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Category::Primary => "primary",
            Category::Updates => "updates",
            Category::Promotions => "promotions",
            Category::Social => "social",
            Category::Forums => "forums",
        }
    }

    /// A message with no `CATEGORY_*` label is Primary.
    pub fn from_labels(labels: &[String]) -> Category {
        let has = |l: &str| labels.iter().any(|x| x == l);
        if has("CATEGORY_UPDATES") {
            Category::Updates
        } else if has("CATEGORY_PROMOTIONS") {
            Category::Promotions
        } else if has("CATEGORY_SOCIAL") {
            Category::Social
        } else if has("CATEGORY_FORUMS") {
            Category::Forums
        } else {
            Category::Primary
        }
    }
}

/// One message's cached metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedMail {
    pub id: String,
    pub thread_id: String,
    pub from_name: Option<String>,
    pub from_addr: Option<String>,
    pub subject: String,
    pub snippet: String,
    /// Gmail `internalDate`: when the message was received, in epoch ms.
    pub date_ms: i64,
    pub category: String,
    pub important: bool,
    pub starred: bool,
    /// Carries `UNREAD` and `INBOX` (what this module shows).
    pub unread_inbox: bool,
}

/// An id that is safe to put in a path or link (Gmail ids are hex).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// `Ada Lovelace <ada@x.example>`, `"Ada" <ada@x>`, or a bare address.
pub fn parse_from(raw: &str) -> (Option<String>, Option<String>) {
    let raw = raw.trim();
    if let (Some(lt), Some(gt)) = (raw.rfind('<'), raw.rfind('>')) {
        if lt < gt {
            let addr = raw[lt + 1..gt].trim();
            let name = raw[..lt].trim().trim_matches('"').trim();
            return (
                Some(name.to_string()).filter(|n| !n.is_empty()),
                Some(addr.to_string()).filter(|a| !a.is_empty()),
            );
        }
    }
    (None, Some(raw.to_string()).filter(|a| !a.is_empty()))
}

/// Gmail snippets arrive HTML-escaped (`&#39;`, `&amp;`).
pub fn decode_entities(s: &str) -> String {
    use std::sync::OnceLock;
    static NUM: OnceLock<Regex> = OnceLock::new();
    let num = NUM.get_or_init(|| Regex::new(r"&#(x[0-9a-fA-F]+|\d+);").unwrap());
    let s = num.replace_all(s, |c: &regex::Captures| {
        let code = &c[1];
        let n = match code.strip_prefix('x') {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => code.parse::<u32>().ok(),
        };
        n.and_then(char::from_u32)
            .map(String::from)
            .unwrap_or_else(|| c[0].to_string())
    });
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

fn header<'a>(v: &'a Value, name: &str) -> Option<&'a str> {
    v.pointer("/payload/headers")?
        .as_array()?
        .iter()
        .find(|h| {
            h.get("name")
                .and_then(|n| n.as_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })?
        .get("value")?
        .as_str()
}

/// Parse one `messages.get?format=metadata` response.
pub fn parse_message(v: &Value) -> Option<ParsedMail> {
    let id = v.get("id")?.as_str().filter(|i| valid_id(i))?.to_string();
    let thread_id = v
        .get("threadId")?
        .as_str()
        .filter(|i| valid_id(i))?
        .to_string();
    let labels: Vec<String> = v
        .get("labelIds")
        .and_then(|l| l.as_array())
        .map(|l| {
            l.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let has = |l: &str| labels.iter().any(|x| x == l);
    let (from_name, from_addr) = header(v, "From").map(parse_from).unwrap_or((None, None));
    let subject = header(v, "Subject")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(no subject)".to_string());
    let snippet: String = decode_entities(v.get("snippet").and_then(|s| s.as_str()).unwrap_or(""))
        .chars()
        .take(SNIPPET_CHARS)
        .collect();
    let date_ms = v
        .get("internalDate")
        .and_then(|d| d.as_str())
        .and_then(|d| d.parse::<i64>().ok())
        .unwrap_or(0);
    Some(ParsedMail {
        id,
        thread_id,
        from_name,
        from_addr,
        subject,
        snippet,
        date_ms,
        category: Category::from_labels(&labels).as_str().to_string(),
        important: has("IMPORTANT"),
        starred: has("STARRED"),
        unread_inbox: has("UNREAD") && has("INBOX"),
    })
}

/// The message ids a `history` page touched, in first-seen order.
pub fn history_changed_ids(records: &[Value]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for r in records {
        for key in [
            "messagesAdded",
            "messagesDeleted",
            "labelsAdded",
            "labelsRemoved",
        ] {
            for entry in r.get(key).and_then(|a| a.as_array()).into_iter().flatten() {
                if let Some(id) = entry.pointer("/message/id").and_then(|i| i.as_str()) {
                    if !ids.iter().any(|x| x == id) {
                        ids.push(id.to_string());
                    }
                }
            }
        }
    }
    ids
}

/// One cached unread message with the Google account that owns it.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountMail {
    pub account_id: String,
    pub account_email: Option<String>,
    pub mail: ParsedMail,
}

/// One unread inbox thread, as the Inbox shows it (`GmailThread` in TS).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MailThread {
    pub account_id: String,
    pub account_email: Option<String>,
    pub thread_id: String,
    pub from_name: Option<String>,
    pub from_addr: Option<String>,
    pub subject: String,
    pub snippet: String,
    pub date_ms: i64,
    pub category: String,
    pub important: bool,
    pub starred: bool,
    pub message_count: i64,
}

/// Group unread messages into threads per account, newest thread first.
/// Messages from different accounts never merge even if they share a thread id.
pub fn group_threads(mut mails: Vec<AccountMail>) -> Vec<MailThread> {
    mails.sort_by(|a, b| {
        b.mail
            .date_ms
            .cmp(&a.mail.date_ms)
            .then_with(|| a.account_id.cmp(&b.account_id))
            .then_with(|| a.mail.id.cmp(&b.mail.id))
    });
    let mut out: Vec<MailThread> = Vec::new();
    for entry in mails {
        let m = entry.mail;
        match out
            .iter_mut()
            .find(|t| t.account_id == entry.account_id && t.thread_id == m.thread_id)
        {
            Some(t) => {
                t.message_count += 1;
                t.important |= m.important;
                t.starred |= m.starred;
            }
            None => out.push(MailThread {
                account_id: entry.account_id,
                account_email: entry.account_email,
                thread_id: m.thread_id,
                from_name: m.from_name,
                from_addr: m.from_addr,
                subject: m.subject,
                snippet: m.snippet,
                date_ms: m.date_ms,
                category: m.category,
                important: m.important,
                starred: m.starred,
                message_count: 1,
            }),
        }
    }
    out
}

pub fn profile_url() -> String {
    format!("{API}/profile?fields=historyId")
}

pub fn list_url(page_token: Option<&str>) -> String {
    let mut url = reqwest::Url::parse(&format!("{API}/messages")).expect("valid");
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("q", "is:unread in:inbox");
        q.append_pair("maxResults", &LIST_PAGE.to_string());
        if let Some(t) = page_token {
            q.append_pair("pageToken", t);
        }
    }
    url.into()
}

pub fn message_url(id: &str) -> String {
    let mut url = reqwest::Url::parse(&format!("{API}/messages/{id}")).expect("valid");
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("format", "metadata");
        for h in ["From", "Subject", "Date"] {
            q.append_pair("metadataHeaders", h);
        }
        q.append_pair(
            "fields",
            "id,threadId,labelIds,snippet,internalDate,payload/headers",
        );
    }
    url.into()
}

pub fn history_url(start_history_id: &str, page_token: Option<&str>) -> String {
    let mut url = reqwest::Url::parse(&format!("{API}/history")).expect("valid");
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("startHistoryId", start_history_id);
        q.append_pair("maxResults", "500");
        for t in [
            "messageAdded",
            "messageDeleted",
            "labelAdded",
            "labelRemoved",
        ] {
            q.append_pair("historyTypes", t);
        }
        if let Some(t) = page_token {
            q.append_pair("pageToken", t);
        }
    }
    url.into()
}

/// "Open in Gmail", targeting the owning account via `authuser=<email>` (never `/u/0`).
pub fn open_url(thread_id: &str, email: Option<&str>) -> Option<String> {
    if !valid_id(thread_id) {
        return None;
    }
    let base = format!("https://mail.google.com/mail/#inbox/{thread_id}");
    Some(super::with_authuser(&base, email))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(id: &str, thread: &str, labels: &[&str], date: &str, from: &str) -> Value {
        json!({
            "id": id, "threadId": thread, "labelIds": labels,
            "snippet": "Don&#39;t miss &amp; more", "internalDate": date,
            "payload": {"headers": [
                {"name": "From", "value": from},
                {"name": "subject", "value": " Weekly digest "},
                {"name": "Date", "value": "Fri, 11 Dec 2026 10:00:00 +0000"}
            ]}
        })
    }

    #[test]
    fn parses_metadata_headers_snippet_and_flags() {
        let m = parse_message(&msg(
            "a1",
            "t1",
            &[
                "INBOX",
                "UNREAD",
                "IMPORTANT",
                "STARRED",
                "CATEGORY_UPDATES",
            ],
            "1796983200000",
            "\"Ada Lovelace\" <ada@x.example>",
        ))
        .unwrap();
        assert_eq!(m.from_name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(m.from_addr.as_deref(), Some("ada@x.example"));
        assert_eq!(m.subject, "Weekly digest");
        assert_eq!(m.snippet, "Don't miss & more");
        assert_eq!(m.date_ms, 1_796_983_200_000);
        assert_eq!(m.category, "updates");
        assert!(m.important && m.starred && m.unread_inbox);
    }

    #[test]
    fn a_message_without_a_category_is_primary_and_read_mail_is_not_unread_inbox() {
        let m = parse_message(&msg("a2", "t2", &["INBOX"], "1", "bob@x.example")).unwrap();
        assert_eq!(m.category, "primary");
        assert_eq!(m.from_name, None);
        assert_eq!(m.from_addr.as_deref(), Some("bob@x.example"));
        assert!(!m.unread_inbox);
        let archived = parse_message(&msg("a3", "t3", &["UNREAD"], "1", "x@y")).unwrap();
        assert!(!archived.unread_inbox);
        assert!(parse_message(&json!({"id": "../x", "threadId": "t"})).is_none());
    }

    #[test]
    fn categories_come_from_the_category_labels() {
        let labels = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            Category::from_labels(&labels(&["CATEGORY_PROMOTIONS"])),
            Category::Promotions
        );
        assert_eq!(
            Category::from_labels(&labels(&["CATEGORY_SOCIAL"])),
            Category::Social
        );
        assert_eq!(
            Category::from_labels(&labels(&["CATEGORY_FORUMS"])),
            Category::Forums
        );
        assert_eq!(
            Category::from_labels(&labels(&["CATEGORY_PERSONAL"])),
            Category::Primary
        );
    }

    fn mail(acct: &str, id: &str, thread: &str, date: i64, important: bool) -> AccountMail {
        AccountMail {
            account_id: acct.into(),
            account_email: Some(format!("{acct}@x.example")),
            mail: ParsedMail {
                id: id.into(),
                thread_id: thread.into(),
                from_name: Some(id.into()),
                from_addr: None,
                subject: format!("subject {id}"),
                snippet: String::new(),
                date_ms: date,
                category: "primary".into(),
                important,
                starred: false,
                unread_inbox: true,
            },
        }
    }

    #[test]
    fn threads_group_by_account_and_newest_message_and_merge_flags() {
        let threads = group_threads(vec![
            mail("a1", "old", "t1", 100, true),
            mail("a2", "other", "t1", 150, false),
            mail("a1", "new", "t1", 200, false),
        ]);
        assert_eq!(
            threads
                .iter()
                .map(|t| (t.account_id.as_str(), t.thread_id.as_str()))
                .collect::<Vec<_>>(),
            [("a1", "t1"), ("a2", "t1")]
        );
        assert_eq!(threads[0].subject, "subject new");
        assert_eq!(threads[0].message_count, 2);
        assert!(threads[0].important);
        assert_eq!(threads[1].message_count, 1);
        assert!(!threads[1].important);
    }

    #[test]
    fn history_records_yield_each_changed_message_once() {
        let ids = history_changed_ids(&[
            json!({"messagesAdded": [{"message": {"id": "a"}}], "labelsRemoved": [{"message": {"id": "b"}}]}),
            json!({"labelsAdded": [{"message": {"id": "a"}}], "messagesDeleted": [{"message": {"id": "c"}}]}),
            json!({"id": "9"}),
        ]);
        assert_eq!(ids, ["a", "b", "c"]);
    }

    #[test]
    fn from_headers_and_entities_decode() {
        assert_eq!(
            parse_from("Ada <ada@x>"),
            (Some("Ada".into()), Some("ada@x".into()))
        );
        assert_eq!(parse_from("<ada@x>"), (None, Some("ada@x".into())));
        assert_eq!(parse_from(""), (None, None));
        assert_eq!(decode_entities("a &#x27;b&#39; &lt;c&gt;"), "a 'b' <c>");
    }

    #[test]
    fn urls_ask_only_for_metadata_and_unread_inbox() {
        assert!(list_url(None).contains("q=is%3Aunread+in%3Ainbox"));
        let u = message_url("abc");
        assert!(u.contains("format=metadata") && u.contains("metadataHeaders=From"));
        let h = history_url("123", Some("p"));
        assert!(h.contains("startHistoryId=123") && h.contains("historyTypes=labelAdded"));
        assert_eq!(
            open_url("18c0ffee", Some("me@corp.example")).as_deref(),
            Some("https://mail.google.com/mail/?authuser=me%40corp.example#inbox/18c0ffee")
        );
        assert_eq!(
            open_url("18c0ffee", None).as_deref(),
            Some("https://mail.google.com/mail/#inbox/18c0ffee")
        );
        assert_eq!(open_url("a/b", Some("me@corp.example")), None);
    }
}
