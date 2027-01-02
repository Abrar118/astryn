//! Gmail: wire parsing (messages, history records), grouping into threads, the
//! unanswered-mail rules and URL building. No I/O here.
//!
//! Recent inbox and sent messages are read with their text (`format=full`);
//! attachments and remote content are never fetched (see `gmail_body`).

use std::collections::{HashMap, HashSet};

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";

/// Days of inbox and sent mail kept.
pub const SYNC_DAYS: i64 = 30;
/// Messages read in a full sync, per account.
pub const MAX_MESSAGES: usize = 500;
/// Messages read per sync call and account. Google allows 6,000 quota units a
/// minute per user, and one `messages.get?format=full` costs 60 (about 100
/// messages a minute), so 80 leaves headroom for list and history calls.
pub const MAX_READS_PER_SYNC: usize = 80;
pub const LIST_PAGE: usize = 100;
/// History pages (500 records each) read per incremental sync.
pub const MAX_HISTORY_PAGES: usize = 10;
/// More changed messages than this is cheaper to re-read in full.
pub const MAX_CHANGED: usize = 200;
const SNIPPET_CHARS: usize = 200;
/// A thread is unanswered only once its newest message is this old.
const UNANSWERED_AGE_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_UNANSWERED: usize = 50;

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

/// One cached message.
#[derive(Debug, Clone, Default, PartialEq)]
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
    pub unread: bool,
    /// In the inbox (never for spam or trash).
    pub in_inbox: bool,
    /// Sent by the owner (never for spam or trash).
    pub sent: bool,
    /// Lowercase addresses, comma separated.
    pub to_addrs: String,
    pub cc_addrs: String,
    /// Has a `List-Id` or `List-Unsubscribe` header.
    pub list_mail: bool,
    pub rfc_message_id: Option<String>,
    /// Plain text. Untrusted; never log it.
    pub body_text: Option<String>,
    /// The owner's own label ids, comma separated.
    pub labels: String,
}

impl ParsedMail {
    /// Belongs in the cache: in the inbox or sent, and not older than `cutoff_ms`.
    pub fn keeps(&self, cutoff_ms: i64) -> bool {
        (self.in_inbox || self.sent) && self.date_ms >= cutoff_ms
    }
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

/// The lowercase addresses of a `To` or `Cc` header. Commas inside a quoted
/// display name do not split.
pub fn parse_addresses(raw: &str) -> Vec<String> {
    let mut quoted = false;
    let mut escaped = false;
    raw.split(|c: char| {
        if escaped {
            escaped = false;
            return false;
        }
        match c {
            '\\' => escaped = quoted,
            '"' => quoted = !quoted,
            ',' => return !quoted,
            _ => {}
        }
        false
    })
    .filter_map(|one| parse_from(one.trim().trim_end_matches(';')).1)
    .map(|a| a.to_ascii_lowercase())
    .filter(|a| a.contains('@') && !a.contains([',', ' ']))
    .collect()
}

/// A header of one MIME part (or of a message's `payload`).
pub(super) fn part_header<'a>(part: &'a Value, name: &str) -> Option<&'a str> {
    part.get("headers")?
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

fn header<'a>(v: &'a Value, name: &str) -> Option<&'a str> {
    part_header(v.get("payload")?, name)
}

/// Parse one `messages.get?format=full` response.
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
    let discarded = has("SPAM") || has("TRASH");
    let addresses = |name: &str| {
        header(v, name)
            .map(|h| parse_addresses(h).join(","))
            .unwrap_or_default()
    };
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
        unread: has("UNREAD"),
        in_inbox: has("INBOX") && !discarded,
        sent: has("SENT") && !discarded,
        to_addrs: addresses("To"),
        cc_addrs: addresses("Cc"),
        list_mail: header(v, "List-Id").is_some() || header(v, "List-Unsubscribe").is_some(),
        rfc_message_id: header(v, "Message-ID")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        body_text: v.get("payload").and_then(super::gmail_body::body_text),
        labels: labels
            .iter()
            .filter(|l| l.starts_with("Label_"))
            .cloned()
            .collect::<Vec<_>>()
            .join(","),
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

/// One cached message with the Google account that owns it.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountMail {
    pub account_id: String,
    pub account_email: Option<String>,
    pub mail: ParsedMail,
}

/// One thread shown by its newest message (`GmailThread` in TS).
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

/// Group messages into threads per account, newest thread first.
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

/// Sent by the account itself.
fn own(m: &AccountMail) -> bool {
    m.mail.sent
        || match (&m.mail.from_addr, &m.account_email) {
            (Some(from), Some(me)) => from.eq_ignore_ascii_case(me),
            _ => false,
        }
}

/// A no-reply style sender.
fn automated(from: &str) -> bool {
    let local: String = from
        .split('@')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    local.contains("noreply")
        || local.contains("donotreply")
        || matches!(
            local.as_str(),
            "mailerdaemon" | "postmaster" | "notification" | "notifications"
        )
}

/// Whether a thread whose newest message is `m` is waiting for the owner.
fn awaits_reply(m: &AccountMail, now_ms: i64) -> bool {
    let Some(me) = m.account_email.as_deref() else {
        return false;
    };
    !own(m)
        && m.mail
            .to_addrs
            .split(',')
            .any(|a| a.eq_ignore_ascii_case(me))
        && !m.mail.list_mail
        && !m.mail.from_addr.as_deref().is_some_and(automated)
        && !matches!(m.mail.category.as_str(), "promotions" | "social" | "forums")
        && m.mail.date_ms < now_ms - UNANSWERED_AGE_MS
}

/// Threads the owner never answered, newest first, at most 50. `mails` is the
/// whole cache: a later sent message makes a thread answered.
pub fn unanswered_threads(mails: Vec<AccountMail>, now_ms: i64) -> Vec<MailThread> {
    let key = |m: &AccountMail| (m.account_id.clone(), m.mail.thread_id.clone());
    let mut newest: HashMap<(String, String), &AccountMail> = HashMap::new();
    for m in &mails {
        let slot = newest.entry(key(m)).or_insert(m);
        // On a tie the owner's own message wins.
        if (m.mail.date_ms, own(m)) > (slot.mail.date_ms, own(slot)) {
            *slot = m;
        }
    }
    let waiting: HashSet<(String, String)> = newest
        .into_iter()
        .filter(|(_, m)| awaits_reply(m, now_ms))
        .map(|(k, _)| k)
        .collect();
    let mut threads = group_threads(
        mails
            .into_iter()
            .filter(|m| waiting.contains(&key(m)))
            .collect(),
    );
    threads.truncate(MAX_UNANSWERED);
    threads
}

pub fn profile_url() -> String {
    format!("{API}/profile?fields=historyId")
}

pub fn list_url(page_token: Option<&str>) -> String {
    let mut url = reqwest::Url::parse(&format!("{API}/messages")).expect("valid");
    {
        let mut q = url.query_pairs_mut();
        // `{a b}` is Gmail's OR; spam and trash are left out by default.
        q.append_pair(
            "q",
            &format!("{{in:inbox in:sent}} newer_than:{SYNC_DAYS}d"),
        );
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
        q.append_pair("format", "full");
        q.append_pair(
            "fields",
            "id,threadId,labelIds,snippet,internalDate,payload",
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
        assert!(m.important && m.starred && m.unread && m.in_inbox);
        assert!(!m.sent && !m.list_mail);
    }

    #[test]
    fn parses_recipients_list_headers_text_and_where_the_message_is() {
        let mut v = msg("a1", "t1", &["SENT"], "5", "me@x.example");
        v["payload"]["headers"].as_array_mut().unwrap().extend([
            json!({"name": "To", "value": "\"Lovelace, Ada\" <Ada@X.example>, bob@x.example"}),
            json!({"name": "Cc", "value": "undisclosed-recipients:;"}),
            json!({"name": "List-Unsubscribe", "value": "<mailto:u@x.example>"}),
            json!({"name": "Message-Id", "value": " <abc@x.example> "}),
        ]);
        v["payload"]["mimeType"] = json!("text/plain");
        v["payload"]["body"] = json!({"data": "aGVsbG8"});
        let m = parse_message(&v).unwrap();
        assert_eq!(m.to_addrs, "ada@x.example,bob@x.example");
        assert_eq!(m.cc_addrs, "");
        assert!(m.list_mail && m.sent && !m.in_inbox && !m.unread);
        assert_eq!(m.rfc_message_id.as_deref(), Some("<abc@x.example>"));
        assert_eq!(m.body_text.as_deref(), Some("hello"));
        assert!(m.keeps(5) && !m.keeps(6));
        for label in ["SPAM", "TRASH"] {
            let v = msg("a2", "t2", &["INBOX", "SENT", label], "5", "x@y");
            assert!(!parse_message(&v).unwrap().keeps(0));
        }
    }

    #[test]
    fn a_message_without_a_category_is_primary_and_read_mail_is_not_unread_inbox() {
        let m = parse_message(&msg("a2", "t2", &["INBOX"], "1", "bob@x.example")).unwrap();
        assert_eq!(m.category, "primary");
        assert_eq!(m.from_name, None);
        assert_eq!(m.from_addr.as_deref(), Some("bob@x.example"));
        assert!(!m.unread && m.in_inbox);
        let archived = parse_message(&msg("a3", "t3", &["UNREAD"], "1", "x@y")).unwrap();
        assert!(archived.unread && !archived.in_inbox && !archived.keeps(0));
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
                unread: true,
                in_inbox: true,
                ..Default::default()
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

    const NOW: i64 = 1_800_000_000_000;

    /// A message to the owner that has waited two days.
    fn waiting(id: &str, thread: &str) -> AccountMail {
        let mut m = mail("a1", id, thread, NOW - 2 * UNANSWERED_AGE_MS, false);
        m.mail.from_addr = Some("bob@x.example".into());
        m.mail.to_addrs = "other@x.example,a1@x.example".into();
        m
    }

    fn unanswered(mails: Vec<AccountMail>) -> Vec<String> {
        unanswered_threads(mails, NOW)
            .into_iter()
            .map(|t| t.thread_id)
            .collect()
    }

    #[test]
    fn mail_sent_to_the_owner_and_left_waiting_is_unanswered() {
        assert_eq!(unanswered(vec![waiting("m1", "t1")]), ["t1"]);
        let mut updates = waiting("m2", "t2");
        updates.mail.category = "updates".into();
        assert_eq!(unanswered(vec![updates]), ["t2"]);
    }

    #[test]
    fn each_exclusion_keeps_a_thread_out_of_unanswered() {
        type Change = fn(&mut AccountMail);
        let cases: [(&str, Change); 11] = [
            ("sent label", |m| m.mail.sent = true),
            ("own address", |m| {
                m.mail.from_addr = Some("A1@X.example".into())
            }),
            ("only copied", |m| {
                m.mail.to_addrs = "nota1@x.example".into();
                m.mail.cc_addrs = "a1@x.example".into();
            }),
            ("unknown account address", |m| m.account_email = None),
            ("list mail", |m| m.mail.list_mail = true),
            ("no-reply", |m| {
                m.mail.from_addr = Some("No-Reply@shop.example".into())
            }),
            ("do-not-reply", |m| {
                m.mail.from_addr = Some("do_not_reply@shop.example".into())
            }),
            ("promotions", |m| m.mail.category = "promotions".into()),
            ("social", |m| m.mail.category = "social".into()),
            ("forums", |m| m.mail.category = "forums".into()),
            ("younger than a day", |m| {
                m.mail.date_ms = NOW - UNANSWERED_AGE_MS + 1
            }),
        ];
        for (why, change) in cases {
            let mut m = waiting("m1", "t1");
            change(&mut m);
            assert!(unanswered(vec![m]).is_empty(), "{why}");
        }
    }

    #[test]
    fn a_later_sent_message_answers_a_thread_but_an_earlier_one_does_not() {
        let asked = waiting("m1", "t1");
        let mut reply = waiting("m2", "t1");
        reply.mail.sent = true;
        reply.mail.date_ms += 1;
        assert!(unanswered(vec![asked.clone(), reply.clone()]).is_empty());
        // Same instant: counts as answered, whatever the order.
        reply.mail.date_ms = asked.mail.date_ms;
        assert!(unanswered(vec![reply.clone(), asked.clone()]).is_empty());
        reply.mail.date_ms = asked.mail.date_ms - 1;
        assert_eq!(unanswered(vec![asked.clone(), reply]), ["t1"]);
        // Another account's sent message in a thread of the same id is unrelated.
        let mut other = waiting("m3", "t1");
        other.account_id = "a2".into();
        other.mail.sent = true;
        other.mail.date_ms += 1;
        assert_eq!(unanswered(vec![asked, other]), ["t1"]);
    }

    #[test]
    fn unanswered_is_newest_first_and_capped() {
        let mails = (0..60)
            .map(|i| {
                let mut m = waiting(&format!("m{i}"), &format!("t{i}"));
                m.mail.date_ms += i;
                m
            })
            .collect();
        let threads = unanswered(mails);
        assert_eq!(threads.len(), MAX_UNANSWERED);
        assert_eq!(threads[0], "t59");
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
    fn urls_ask_for_recent_inbox_and_sent_mail_in_full() {
        assert!(list_url(None).contains("q=%7Bin%3Ainbox+in%3Asent%7D+newer_than%3A30d"));
        assert!(!list_url(None).contains("includeSpamTrash"));
        let u = message_url("abc");
        assert!(u.contains("format=full") && !u.contains("attachments"));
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
