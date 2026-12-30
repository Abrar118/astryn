//! Collects local-cache items across enabled modules for assistant triage.
// Used by the assistant commands added in the next steps.
#![allow(dead_code)]

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use serde::Serialize;
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime, UtcOffset};

use crate::commands::AppState;
use crate::db::{
    self, code_host as ch, gmail as gmail_db, google as google_db, google_chat as gchat_db,
    google_tasks as gtasks_db, issues as issues_db, jira as jira_db, slack as slack_db,
};
use crate::google::calendar;
use crate::google::gmail::{self, MailThread};
use crate::local_tasks::db as lt_db;
use crate::modules::{Capability, ModuleId};

const MAX_ITEMS: usize = 200;
const MAX_TEXT_CHARS: usize = 1200;
const MEETING_SOON_MINS: i64 = 60;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub key: String,
    pub version: String,
    pub source: &'static str,
    pub context: String,
    pub title: String,
    pub detail: String,
    pub rank: i64,
    pub sort_at: String,
    #[serde(skip)]
    pub text: String,
}

fn db_err<E>(_: E) -> String {
    "Internal error.".to_string()
}

fn dhaka_offset() -> UtcOffset {
    UtcOffset::from_hms(6, 0, 0).expect("valid offset")
}

fn epoch_ms(at: OffsetDateTime) -> i64 {
    (at.unix_timestamp_nanos() / 1_000_000) as i64
}

/// Fixed-width UTC RFC 3339 with milliseconds so string ordering matches `date_ms`.
fn ms_to_rfc3339(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let rem = ms.rem_euclid(1000);
    let Ok(t) = OffsetDateTime::from_unix_timestamp(secs) else {
        return String::new();
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        rem
    )
}

fn format_dhaka_start(start: OffsetDateTime, start_day: &str, today: &str) -> String {
    let local = start.to_offset(dhaka_offset());
    let hhmm = format!("{:02}:{:02}", local.hour(), local.minute());
    if start_day == today {
        hhmm
    } else {
        format!("Tomorrow {hhmm}")
    }
}

fn version_hash(fields: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            hasher.update(b"\x1f");
        }
        hasher.update(field.as_bytes());
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((idx, _)) => s[..idx].to_string(),
        None => s.to_string(),
    }
}

fn item_text(context: &str, title: &str, detail: &str) -> String {
    truncate_chars(&format!("{context}\n{title}\n{detail}"), MAX_TEXT_CHARS)
}

fn mail_sender(name: Option<&str>, addr: Option<&str>) -> String {
    match (name, addr) {
        (Some(n), Some(a)) if !n.is_empty() && !a.is_empty() => format!("{n} <{a}>"),
        (Some(n), _) if !n.is_empty() => n.to_string(),
        (_, Some(a)) if !a.is_empty() => a.to_string(),
        _ => "Unknown sender".to_string(),
    }
}

pub(super) fn compare_items(a: &Item, b: &Item) -> Ordering {
    a.rank
        .cmp(&b.rank)
        .then_with(|| {
            if a.rank == 0 {
                a.sort_at.cmp(&b.sort_at)
            } else {
                b.sort_at.cmp(&a.sort_at)
            }
        })
        .then_with(|| a.key.cmp(&b.key))
}

#[allow(clippy::too_many_arguments)]
fn ticket_item(
    module: &str,
    id: &str,
    identifier: &str,
    title: &str,
    due_date: Option<&str>,
    state_type: &str,
    state_name: Option<&str>,
    today: &str,
) -> Option<Item> {
    if matches!(state_type, "completed" | "canceled") {
        return None;
    }
    let due = due_date.filter(|d| !d.is_empty() && *d <= today)?;
    let overdue = due < today;
    let rank = if overdue { 0 } else { 2 };
    let state = state_name.unwrap_or(state_type);
    let detail = if overdue {
        format!("Overdue since {due}")
    } else {
        "Due today".to_string()
    };
    let text = item_text(identifier, title, &detail);
    Some(Item {
        key: format!("ticket:{module}:{id}"),
        version: version_hash(&[title, due, state]),
        source: "ticket",
        context: identifier.to_string(),
        title: title.to_string(),
        detail,
        rank,
        sort_at: due.to_string(),
        text,
    })
}

fn pr_item(pr: &ch::PrRow, provider: &str) -> Option<Item> {
    if pr.bucket == "merged" {
        return None;
    }
    let changes_requested =
        pr.bucket == "mine" && pr.review_decision.as_deref() == Some("changes_requested");
    let conflicting = pr.mergeable.as_deref() == Some("conflicting")
        && matches!(pr.bucket.as_str(), "mine" | "assigned");
    let needs_review = pr.bucket == "needs_review";
    let failed = pr.bucket == "mine" && pr.ci_status.as_deref() == Some("failure");
    if !changes_requested && !conflicting && !needs_review && !failed {
        return None;
    }

    let critical = changes_requested || conflicting || failed;
    let state = if changes_requested {
        "Changes requested"
    } else if conflicting {
        "Merge conflict"
    } else if failed {
        "Pipeline failed"
    } else {
        "Review requested"
    };
    let sep = if provider == "gitlab" { "!" } else { "#" };
    let context = format!("{} {sep}{}", pr.repo, pr.number);
    let title = pr
        .title
        .clone()
        .unwrap_or_else(|| "Untitled pull request".to_string());
    let sort_at = pr.updated_at.clone().unwrap_or_default();
    let version = version_hash(&[&title, state, &sort_at]);
    let text = item_text(&context, &title, state);
    Some(Item {
        key: format!("pr:{provider}:{}", pr.id),
        version,
        source: "pr",
        context,
        title,
        detail: state.to_string(),
        rank: if critical { 1 } else { 2 },
        sort_at,
        text,
    })
}

struct MailEntry {
    thread: MailThread,
    unanswered: bool,
}

struct ChatEntry {
    context: String,
    title: String,
    detail: &'static str,
    sort_at: String,
    version_ts: String,
}

fn chat_item(module: &str, conversation_id: &str, entry: ChatEntry) -> Item {
    let version = version_hash(&[&entry.version_ts, &entry.title]);
    let text = item_text(&entry.context, &entry.title, entry.detail);
    Item {
        key: format!("chat:{module}:{conversation_id}"),
        version,
        source: "chat",
        context: entry.context,
        title: entry.title,
        detail: entry.detail.to_string(),
        rank: 3,
        sort_at: entry.sort_at,
        text,
    }
}

pub async fn collect(state: &AppState, now: OffsetDateTime) -> Result<Vec<Item>, String> {
    let pool = &state.pool;
    let today = calendar::dhaka_day(now);
    let tomorrow = calendar::dhaka_day(now + Duration::days(1));
    let day_after = calendar::dhaka_day(now + Duration::days(2));
    let now_ms = epoch_ms(now);
    let include_tracker = state.capability(Capability::Tracker);

    let mut items: Vec<Item> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut push_unique = |item: Item| {
        if seen_keys.insert(item.key.clone()) {
            items.push(item);
        }
    };

    // Tickets: Linear, Jira, Google Tasks, local tasks.
    if state.module_active(ModuleId::Linear) {
        if let Some((viewer_id, _)) = db::load_me(pool).await.map_err(db_err)? {
            for row in issues_db::load_issues(pool, None, Some(viewer_id), None)
                .await
                .map_err(db_err)?
            {
                let i = row.issue;
                if let Some(item) = ticket_item(
                    "linear",
                    &i.id,
                    &i.identifier,
                    &i.title,
                    i.due_date.as_deref(),
                    &i.state_type,
                    i.state_name.as_deref(),
                    &today,
                ) {
                    push_unique(item);
                }
            }
        }
    }

    if state.module_active(ModuleId::Jira) {
        if let Some((viewer_id, _)) = jira_db::load_viewer(pool).await.map_err(db_err)? {
            let filters = jira_db::Filters {
                assignee_id: Some(viewer_id),
                ..Default::default()
            };
            for row in jira_db::list_tasks(pool, &filters).await.map_err(db_err)? {
                let i = row.issue;
                if let Some(item) = ticket_item(
                    "jira",
                    &i.id,
                    &i.identifier,
                    &i.title,
                    i.due_date.as_deref(),
                    &i.state_type,
                    i.state_name.as_deref(),
                    &today,
                ) {
                    push_unique(item);
                }
            }
        }
    }

    if state.module_active(ModuleId::GoogleTasks) {
        for t in gtasks_db::list_tasks(pool, &gtasks_db::Filters::default())
            .await
            .map_err(db_err)?
        {
            if let Some(item) = ticket_item(
                "google-tasks",
                &t.id,
                &t.identifier,
                &t.title,
                t.due_date.as_deref(),
                &t.state_type,
                t.state_name.as_deref(),
                &today,
            ) {
                push_unique(item);
            }
        }
    }

    if state.module_active(ModuleId::LocalTasks) {
        for t in lt_db::list_tasks(pool, &lt_db::Filters::default())
            .await
            .map_err(db_err)?
        {
            if let Some(item) = ticket_item(
                "local-tasks",
                &t.id,
                &t.identifier,
                &t.title,
                t.due_date.as_deref(),
                &t.state_type,
                t.state_name.as_deref(),
                &today,
            ) {
                push_unique(item);
            }
        }
    }

    // Meetings: timed events that have not ended and start today or tomorrow (Dhaka days).
    if state.module_active(ModuleId::GoogleCalendar) {
        for e in google_db::list_events(pool, &today, &day_after)
            .await
            .map_err(db_err)?
        {
            if e.all_day || (e.start_day != today && e.start_day != tomorrow) {
                continue;
            }
            let (Some(start), Some(end)) = (
                calendar::parse_instant(&e.start_at),
                calendar::parse_instant(&e.end_at),
            ) else {
                continue;
            };
            if end <= now {
                continue;
            }
            let within_hour = start - now <= Duration::minutes(MEETING_SOON_MINS);
            let rank = if within_hour { 1 } else { 5 };
            let context = format_dhaka_start(start, &e.start_day, &today);
            let detail = if start <= now {
                "Happening now"
            } else if within_hour {
                "Starting soon"
            } else {
                "Scheduled"
            };
            let version = version_hash(&[&e.title, &e.start_at]);
            let text = item_text(&context, &e.title, detail);
            push_unique(Item {
                key: format!("meeting:{}:{}", e.id, e.start_at),
                version,
                source: "meeting",
                context,
                title: e.title,
                detail: detail.to_string(),
                rank,
                sort_at: e.start_at,
                text,
            });
        }
    }

    // Pull requests: GitHub, GitLab, Bitbucket (one per PR, lowest rank wins).
    let mut prs_by_key: HashMap<String, Item> = HashMap::new();
    for (module, provider, tables) in [
        (ModuleId::Github, "github", ch::GITHUB),
        (ModuleId::Gitlab, "gitlab", ch::GITLAB),
        (ModuleId::Bitbucket, "bitbucket", ch::BITBUCKET),
    ] {
        if !state.module_active(module) {
            continue;
        }
        for pr in ch::list_rows(pool, tables, include_tracker)
            .await
            .map_err(db_err)?
        {
            let Some(candidate) = pr_item(&pr, provider) else {
                continue;
            };
            match prs_by_key.get(&candidate.key) {
                Some(existing) if compare_items(&candidate, existing) != Ordering::Less => {}
                _ => {
                    prs_by_key.insert(candidate.key.clone(), candidate);
                }
            }
        }
    }
    for item in prs_by_key.into_values() {
        push_unique(item);
    }

    // Mail: unread inbox threads and unanswered threads, one per thread.
    let mut mail_coords: HashMap<String, (String, String, String)> = HashMap::new();
    if state.module_active(ModuleId::Gmail) {
        let mut by_thread: HashMap<(String, String), MailEntry> = HashMap::new();
        let unread = gmail::group_threads(gmail_db::list_mails(pool).await.map_err(db_err)?);
        for thread in unread {
            by_thread.insert(
                (thread.account_id.clone(), thread.thread_id.clone()),
                MailEntry {
                    thread,
                    unanswered: false,
                },
            );
        }
        let unanswered =
            gmail::unanswered_threads(gmail_db::list_cached(pool).await.map_err(db_err)?, now_ms);
        for thread in unanswered {
            by_thread.insert(
                (thread.account_id.clone(), thread.thread_id.clone()),
                MailEntry {
                    thread,
                    unanswered: true,
                },
            );
        }
        for entry in by_thread.into_values() {
            let t = entry.thread;
            let rank = if entry.unanswered {
                3
            } else if matches!(t.category.as_str(), "promotions" | "social" | "forums") {
                6
            } else if t.important {
                3
            } else {
                4
            };
            let detail = if entry.unanswered {
                "Waiting for your reply"
            } else if t.important && rank == 3 {
                "Unread · Important"
            } else {
                "Unread"
            };
            let context = t
                .from_name
                .clone()
                .or_else(|| t.from_addr.clone())
                .unwrap_or_else(|| "Unknown sender".to_string());
            let key = format!("mail:{}:{}", t.account_id, t.thread_id);
            let version = version_hash(&[
                &t.date_ms.to_string(),
                &t.message_count.to_string(),
                if entry.unanswered { "1" } else { "0" },
            ]);
            let sender = mail_sender(t.from_name.as_deref(), t.from_addr.as_deref());
            let fallback_text = truncate_chars(
                &format!("From: {sender}\nSubject: {}\n\n{}", t.subject, t.snippet),
                MAX_TEXT_CHARS,
            );
            mail_coords.insert(key.clone(), (t.account_id, t.thread_id, t.snippet));
            push_unique(Item {
                key,
                version,
                source: "mail",
                context,
                title: t.subject,
                detail: detail.to_string(),
                rank,
                sort_at: ms_to_rfc3339(t.date_ms),
                text: fallback_text,
            });
        }
    }

    // Chat: Google Chat and Slack mentions and unread direct messages, one per conversation.
    if state.module_active(ModuleId::GoogleChat) {
        let mut by_conv: HashMap<String, ChatEntry> = HashMap::new();
        for c in gchat_db::list_conversations(pool).await.map_err(db_err)? {
            if c.kind == "channel" || c.unread_count == 0 {
                continue;
            }
            let ts = c.latest_ts.unwrap_or_default();
            by_conv.insert(
                c.id,
                ChatEntry {
                    context: c.name.unwrap_or_else(|| "Direct message".to_string()),
                    title: c
                        .latest_snippet
                        .unwrap_or_else(|| "New message".to_string()),
                    detail: "Direct message",
                    sort_at: ts.clone(),
                    version_ts: ts,
                },
            );
        }
        let mut mentions = gchat_db::list_mentions(pool).await.map_err(db_err)?;
        mentions.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.ts.cmp(&b.ts))
        });
        for m in mentions {
            let text = m
                .text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("You were mentioned")
                .to_string();
            let version_ts = if m.created_at.is_empty() {
                m.ts
            } else {
                m.created_at.clone()
            };
            by_conv.insert(
                m.conversation_id,
                ChatEntry {
                    context: m.user_name.unwrap_or_else(|| "Google Chat".to_string()),
                    title: text,
                    detail: "Mention",
                    sort_at: m.created_at,
                    version_ts,
                },
            );
        }
        for (conv_id, entry) in by_conv {
            push_unique(chat_item("google-chat", &conv_id, entry));
        }
    }

    if state.module_active(ModuleId::Slack) {
        let mut by_conv: HashMap<String, ChatEntry> = HashMap::new();
        for c in slack_db::list_conversations(pool).await.map_err(db_err)? {
            if c.kind == "channel" || c.unread_count == 0 {
                continue;
            }
            let ts = c.latest_ts.unwrap_or_default();
            by_conv.insert(
                c.id,
                ChatEntry {
                    context: c.name.unwrap_or_else(|| "Direct message".to_string()),
                    title: c
                        .latest_snippet
                        .unwrap_or_else(|| "New message".to_string()),
                    detail: "Direct message",
                    sort_at: ts.clone(),
                    version_ts: ts,
                },
            );
        }
        let mut mentions = slack_db::list_mentions(pool, include_tracker)
            .await
            .map_err(db_err)?;
        mentions.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.ts.cmp(&b.ts))
        });
        for m in mentions {
            let text = m
                .text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("You were mentioned")
                .to_string();
            let version_ts = if m.ts.is_empty() {
                m.created_at.clone()
            } else {
                m.ts
            };
            by_conv.insert(
                m.conversation_id,
                ChatEntry {
                    context: m.user_name.unwrap_or_else(|| "Slack".to_string()),
                    title: text,
                    detail: "Mention",
                    sort_at: m.created_at,
                    version_ts,
                },
            );
        }
        for (conv_id, entry) in by_conv {
            push_unique(chat_item("slack", &conv_id, entry));
        }
    }

    items.sort_by(compare_items);
    items.truncate(MAX_ITEMS);

    // Load full body text only for mail threads that survived the cap.
    for item in &mut items {
        if item.source != "mail" {
            continue;
        }
        let Some((account_id, thread_id, snippet)) = mail_coords.get(&item.key) else {
            continue;
        };
        let msgs = gmail_db::load_thread(pool, account_id, thread_id)
            .await
            .map_err(db_err)?;
        let Some(newest) = msgs.iter().rev().find(|m| !m.sent) else {
            continue;
        };
        let sender = mail_sender(newest.from_name.as_deref(), newest.from_addr.as_deref());
        let body = newest
            .body_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let s = newest.snippet.trim();
                (!s.is_empty()).then_some(s)
            })
            .unwrap_or(snippet.as_str());
        item.text = truncate_chars(
            &format!("From: {sender}\nSubject: {}\n\n{body}", item.title),
            MAX_TEXT_CHARS,
        );
    }

    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::sync::atomic::AtomicU64;
    use std::sync::{Arc, Mutex, RwLock};

    use crate::bitbucket::{BitbucketClient, BitbucketState};
    use crate::clickup::ClickUpClient;
    use crate::db::google::{replace_events, upsert_account, upsert_calendars};
    use crate::db::google_chat as gc;
    use crate::db::google_tasks as gt;
    use crate::db::issues::{upsert_issue, IssueRecord};
    use crate::db::jira as jr;
    use crate::db::slack as sl;
    use crate::github::GitHubClient;
    use crate::gitlab::{GitlabState, GlabCli};
    use crate::google::calendar::{ParsedCalendar, ParsedEvent};
    use crate::google::client::GoogleApi;
    use crate::google::gmail::ParsedMail;
    use crate::google::tasks::{ParsedList, ParsedTask};
    use crate::google::GoogleState;
    use crate::jira::{JiraClient, JiraState, KeychainTokenProvider};
    use crate::linear::{LinearClient, PersonalKeyProvider};
    use crate::link_preview::cache::PreviewCache;
    use crate::modules::ModuleState;
    use crate::secrets::fake::FakeSecretStore;
    use crate::secrets::SecretStore;
    use crate::slack::SlackClient;
    use crate::teams::GraphClient;

    async fn test_state(enabled: &[ModuleId]) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        let state = AppState {
            pool: pool.clone(),
            modules: RwLock::new(ModuleState {
                enabled: enabled.iter().copied().collect(),
                onboarded: true,
            }),
            screens: RwLock::new(BTreeSet::new()),
            secret_store: store.clone(),
            credentials: Arc::new(PersonalKeyProvider::new(store.clone(), "linear_api_key")),
            linear: LinearClient::new().unwrap(),
            workspace_lock: tokio::sync::Mutex::new(()),
            workspace_generation: AtomicU64::new(0),
            rate_limited_until: AtomicU64::new(0),
            link_preview_cache: tokio::sync::Mutex::new(PreviewCache::new(
                1,
                std::time::Duration::from_secs(1),
            )),
            link_preview_inflight: Mutex::new(HashMap::new()),
            github_credentials: Arc::new(crate::github::fake::FakeGitHubCreds(None)),
            github: GitHubClient::new().unwrap(),
            github_lock: tokio::sync::Mutex::new(()),
            github_generation: AtomicU64::new(0),
            slack_credentials: Arc::new(crate::slack::fake::FakeSlackCreds(None)),
            slack: SlackClient::new().unwrap(),
            slack_lock: tokio::sync::Mutex::new(()),
            slack_generation: AtomicU64::new(0),
            teams_credentials: Arc::new(crate::teams::fake::FakeTeamsCreds::default()),
            teams: GraphClient::new().unwrap(),
            teams_lock: tokio::sync::Mutex::new(()),
            teams_generation: AtomicU64::new(0),
            teams_pending: tokio::sync::Mutex::new(None),
            clickup_credentials: Arc::new(crate::clickup::fake::FakeClickUpCreds(None)),
            clickup: ClickUpClient::new().unwrap(),
            clickup_lock: tokio::sync::Mutex::new(()),
            clickup_generation: AtomicU64::new(0),
            llm_generation: AtomicU64::new(0),
            bitbucket: BitbucketState::new(
                Arc::new(crate::bitbucket::fake::FakeBitbucketCreds(None)),
                BitbucketClient::new().unwrap(),
            ),
            gitlab: GitlabState::new(GlabCli::system()),
            google: GoogleState::new(
                crate::google::fake::creds(),
                GoogleApi::new().unwrap(),
                pool,
            ),
            jira: JiraState::new(
                Arc::new(KeychainTokenProvider::new(store, "jira_api_token")),
                JiraClient::new().unwrap(),
            ),
        };
        (dir, state)
    }

    fn all_modules() -> &'static [ModuleId] {
        &[
            ModuleId::Linear,
            ModuleId::Jira,
            ModuleId::GoogleTasks,
            ModuleId::LocalTasks,
            ModuleId::GoogleCalendar,
            ModuleId::Github,
            ModuleId::Gitlab,
            ModuleId::Bitbucket,
            ModuleId::Gmail,
            ModuleId::GoogleChat,
            ModuleId::Slack,
        ]
    }

    // 2026-12-30 10:00 Dhaka (04:00 UTC).
    fn now() -> OffsetDateTime {
        calendar::parse_instant("2026-12-30T04:00:00Z").unwrap()
    }

    fn linear_rec(
        id: &str,
        title: &str,
        due: Option<&str>,
        state_type: &str,
        assignee: &str,
    ) -> IssueRecord {
        IssueRecord {
            id: id.into(),
            identifier: format!("ENG-{id}"),
            title: title.into(),
            description: None,
            due_date: due.map(str::to_string),
            started_at: None,
            completed_at: None,
            priority: 2,
            url: "https://linear.app/x".into(),
            state_id: Some("s1".into()),
            state_name: Some(state_type.into()),
            state_type: Some(state_type.into()),
            state_color: Some("#fff".into()),
            assignee_id: Some(assignee.into()),
            assignee_name: Some("User".into()),
            team_id: Some("t1".into()),
            team_key: Some("ENG".into()),
            project_id: None,
            project_name: None,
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

    async fn seed_linear(pool: &sqlx::SqlitePool, r: &IssueRecord) {
        let mut tx = pool.begin().await.unwrap();
        upsert_issue(&mut tx, r).await.unwrap();
        tx.commit().await.unwrap();
    }

    #[allow(clippy::too_many_arguments)]
    async fn seed_pr(
        pool: &sqlx::SqlitePool,
        tables: ch::PrTables,
        id: &str,
        bucket: &str,
        title: &str,
        review_decision: Option<&str>,
        mergeable: Option<&str>,
        ci_status: Option<&str>,
        updated_at: &str,
    ) {
        sqlx::query(&format!(
            "INSERT INTO {} (id, bucket, repo, number, title, draft, mergeable, ci_status, review_decision, updated_at, synced_at)
             VALUES (?1, ?2, 'acme/app', 7, ?3, 0, ?4, ?5, ?6, ?7, 'now')",
            tables.prs
        ))
        .bind(id)
        .bind(bucket)
        .bind(title)
        .bind(mergeable)
        .bind(ci_status)
        .bind(review_decision)
        .bind(updated_at)
        .execute(pool)
        .await
        .unwrap();
    }

    fn base_mail(id: &str, thread: &str, date_ms: i64) -> ParsedMail {
        ParsedMail {
            id: id.into(),
            thread_id: thread.into(),
            from_name: Some("Ada".into()),
            from_addr: Some("ada@example.com".into()),
            subject: "Budget review".into(),
            snippet: "fallback snippet".into(),
            date_ms,
            category: "primary".into(),
            important: false,
            starred: false,
            unread: true,
            in_inbox: true,
            sent: false,
            to_addrs: "me@example.com".into(),
            cc_addrs: String::new(),
            list_mail: false,
            rfc_message_id: None,
            body_text: Some("full email body".into()),
        }
    }

    #[tokio::test]
    async fn collects_all_sources_and_applies_filters_and_dedup() {
        let (_d, state) = test_state(all_modules()).await;
        let pool = &state.pool;

        // Linear: viewer overdue, due today, done, other person, future.
        db::save_identity(pool, "u_me", "Me", "org1", "Org", "org")
            .await
            .unwrap();
        seed_linear(
            pool,
            &linear_rec("1", "Overdue lin", Some("2026-12-28"), "started", "u_me"),
        )
        .await;
        seed_linear(
            pool,
            &linear_rec("2", "Today lin", Some("2026-12-30"), "unstarted", "u_me"),
        )
        .await;
        seed_linear(
            pool,
            &linear_rec("3", "Done lin", Some("2026-12-20"), "completed", "u_me"),
        )
        .await;
        seed_linear(
            pool,
            &linear_rec("4", "Other lin", Some("2026-12-20"), "started", "u_other"),
        )
        .await;
        seed_linear(
            pool,
            &linear_rec("5", "Future lin", Some("2026-12-31"), "unstarted", "u_me"),
        )
        .await;

        // Jira: viewer overdue, other person skipped, canceled skipped.
        jr::save_viewer(pool, "jr_me", "Me").await.unwrap();
        sqlx::query(
            "INSERT INTO jira_issues (id, identifier, title, url, state_name, state_type, assignee_id, due_date, created_at, updated_at)
             VALUES ('jr_1','PROJ-1','Jira due','u','Doing','started','jr_me','2026-12-29','t','t'),
                    ('jr_2','PROJ-2','Jira other','u','Doing','started','jr_other','2026-12-29','t','t'),
                    ('jr_3','PROJ-3','Jira canceled','u','Canceled','canceled','jr_me','2026-12-29','t','t')",
        )
        .execute(pool)
        .await
        .unwrap();

        // Google Tasks: all owner's.
        gt::upsert_lists(
            pool,
            &[ParsedList {
                id: "L1".into(),
                title: "Home".into(),
            }],
        )
        .await
        .unwrap();
        gt::upsert_task(
            pool,
            "gt_L1",
            &ParsedTask {
                id: "t1".into(),
                parent: None,
                title: "Pay rent".into(),
                notes: None,
                completed: false,
                completed_at: None,
                due_date: Some("2026-12-30".into()),
                position: "1".into(),
                web_link: None,
                updated: "2026-12-29T00:00:00Z".into(),
            },
            "now",
        )
        .await
        .unwrap();

        // Local tasks: all owner's (even assigned_to_me = false).
        lt_db::ensure_seeded(pool).await.unwrap();
        let tree = lt_db::load_tree(pool).await.unwrap();
        let local_task = lt_db::create_task(
            pool,
            &lt_db::CreateTaskInput {
                list_id: tree.lists[0].id.clone(),
                title: "Local overdue".into(),
                due_date: Some("2026-12-27".into()),
                assigned_to_me: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        // Calendar: soon (rank 1), later today (rank 5), tomorrow (rank 5),
        // ended (skipped), all-day (skipped), day after tomorrow (skipped), duplicate key once.
        upsert_account(pool, "a1", Some("me@example.com"), &[], "t")
            .await
            .unwrap();
        upsert_calendars(
            pool,
            "a1",
            &[
                ParsedCalendar {
                    id: "c1".into(),
                    name: "Work".into(),
                    color: None,
                    primary: true,
                    access_role: None,
                },
                ParsedCalendar {
                    id: "c2".into(),
                    name: "Team".into(),
                    color: None,
                    primary: true,
                    access_role: None,
                },
            ],
        )
        .await
        .unwrap();
        let soon_ev = ParsedEvent {
            id: "ev_soon".into(),
            title: "Standup".into(),
            description: None,
            location: None,
            html_link: None,
            meet_link: None,
            all_day: false,
            start_at: "2026-12-30T04:30:00Z".into(),
            end_at: "2026-12-30T05:00:00Z".into(),
            start_day: "2026-12-30".into(),
            end_day: "2026-12-30".into(),
            attendee_count: 2,
        };
        replace_events(
            pool,
            "a1",
            "c1",
            &[
                soon_ev.clone(),
                ParsedEvent {
                    id: "ev_later".into(),
                    title: "Planning".into(),
                    start_at: "2026-12-30T08:00:00Z".into(),
                    end_at: "2026-12-30T09:00:00Z".into(),
                    ..soon_ev.clone()
                },
                ParsedEvent {
                    id: "ev_tmr".into(),
                    title: "1:1".into(),
                    start_at: "2026-12-31T04:00:00Z".into(),
                    end_at: "2026-12-31T04:30:00Z".into(),
                    start_day: "2026-12-31".into(),
                    end_day: "2026-12-31".into(),
                    ..soon_ev.clone()
                },
                ParsedEvent {
                    id: "ev_ended".into(),
                    title: "Old".into(),
                    start_at: "2026-12-30T03:00:00Z".into(),
                    end_at: "2026-12-30T03:30:00Z".into(),
                    ..soon_ev.clone()
                },
                ParsedEvent {
                    id: "ev_allday".into(),
                    title: "Holiday".into(),
                    all_day: true,
                    start_at: "2026-12-30".into(),
                    end_at: "2026-12-31".into(),
                    ..soon_ev.clone()
                },
                ParsedEvent {
                    id: "ev_far".into(),
                    title: "Far".into(),
                    start_at: "2027-01-01T04:00:00Z".into(),
                    end_at: "2027-01-01T05:00:00Z".into(),
                    start_day: "2027-01-01".into(),
                    end_day: "2027-01-01".into(),
                    ..soon_ev.clone()
                },
            ],
            None,
            "t",
        )
        .await
        .unwrap();
        // Same meeting id+start in another calendar: must appear once.
        replace_events(pool, "a1", "c2", &[soon_ev], None, "t")
            .await
            .unwrap();

        // PRs: same GitHub PR in needs_review (rank 2) and mine changes_requested (rank 1) -> once at rank 1.
        seed_pr(
            pool,
            ch::GITHUB,
            "acme/app#7",
            "needs_review",
            "Fix bug",
            None,
            None,
            None,
            "2026-12-30T01:00:00Z",
        )
        .await;
        seed_pr(
            pool,
            ch::GITHUB,
            "acme/app#7",
            "mine",
            "Fix bug",
            Some("changes_requested"),
            None,
            None,
            "2026-12-30T02:00:00Z",
        )
        .await;
        seed_pr(
            pool,
            ch::GITLAB,
            "acme/app#8",
            "mine",
            "CI red",
            None,
            None,
            Some("failure"),
            "2026-12-30T03:00:00Z",
        )
        .await;
        seed_pr(
            pool,
            ch::BITBUCKET,
            "acme/app#9",
            "needs_review",
            "Review me",
            None,
            None,
            None,
            "2026-12-30T01:00:00Z",
        )
        .await;
        seed_pr(
            pool,
            ch::GITHUB,
            "acme/app#10",
            "merged",
            "Already merged",
            Some("changes_requested"),
            None,
            Some("failure"),
            "2026-12-30T03:00:00Z",
        )
        .await;

        // Mail: unread AND unanswered (once, rank 3), unread normal (rank 4), promotions (rank 6).
        let now_ms = epoch_ms(now());
        let old_ms = now_ms - 48 * 3600 * 1000;
        let mut both = base_mail("m_both", "t_both", old_ms);
        both.body_text = Some("Newest received body".into());
        let mut promo = base_mail("m_promo", "t_promo", now_ms - 1000);
        promo.category = "promotions".into();
        promo.important = true;
        promo.body_text = None;
        let mut normal = base_mail("m_norm", "t_norm", now_ms - 2000);
        normal.to_addrs = "other@example.com".into();
        gmail_db::replace_all(pool, "a1", &[both, promo, normal], None, "t")
            .await
            .unwrap();

        // Google Chat: DM + mention in same conversation (once), channel skipped.
        gc::replace_catchup(
            pool,
            "a1",
            &[
                gc::SpaceInsert {
                    id: "sp_dm".into(),
                    kind: "dm".into(),
                    name: Some("Grace".into()),
                    unread_count: 1,
                    has_mention: true,
                    latest_at: Some("2026-12-30T03:00:00Z".into()),
                    latest_message_id: Some("cm1".into()),
                    latest_snippet: Some("old dm".into()),
                },
                gc::SpaceInsert {
                    id: "sp_ch".into(),
                    kind: "channel".into(),
                    name: Some("Random".into()),
                    unread_count: 5,
                    has_mention: false,
                    latest_at: Some("2026-12-30T03:00:00Z".into()),
                    latest_message_id: Some("cm2".into()),
                    latest_snippet: Some("noise".into()),
                },
            ],
            &[],
            &[gc::MessageInsert {
                space_id: "sp_dm".into(),
                id: "cm_mention".into(),
                thread_id: None,
                user_id: Some("u2".into()),
                user_name: Some("Grace".into()),
                text: "hey @me review?".into(),
                is_mention: true,
                created_at: "2026-12-30T03:30:00Z".into(),
            }],
            Some("u_gchat"),
            "t",
        )
        .await
        .unwrap();

        // Slack: unread DM.
        sl::replace_catchup(
            pool,
            &[sl::ConversationInsert {
                id: "D1".into(),
                kind: "dm".into(),
                name: Some("Bob".into()),
                partner_user_id: None,
                unread_count: 2,
                has_mention: false,
                unread_threads: 0,
                last_read_ts: None,
                latest_ts: Some("1798600000.000100".into()),
                latest_snippet: Some("quick question".into()),
            }],
            &[],
            &[],
            "t",
        )
        .await
        .unwrap();

        let items = collect(&state, now()).await.unwrap();
        let by_key = |k: &str| items.iter().find(|i| i.key == k);

        assert_eq!(by_key("ticket:linear:1").unwrap().rank, 0);
        assert_eq!(by_key("ticket:linear:2").unwrap().rank, 2);
        assert!(by_key("ticket:linear:3").is_none());
        assert!(by_key("ticket:linear:4").is_none());
        assert!(by_key("ticket:linear:5").is_none());
        assert_eq!(by_key("ticket:jira:jr_1").unwrap().rank, 0);
        assert!(by_key("ticket:jira:jr_2").is_none());
        assert!(by_key("ticket:jira:jr_3").is_none());
        assert_eq!(by_key("ticket:google-tasks:gt_t1").unwrap().rank, 2);
        assert_eq!(
            by_key(&format!("ticket:local-tasks:{}", local_task.id))
                .unwrap()
                .rank,
            0
        );

        let soon_items: Vec<_> = items
            .iter()
            .filter(|i| i.key == "meeting:ev_soon:2026-12-30T04:30:00Z")
            .collect();
        assert_eq!(soon_items.len(), 1);
        assert_eq!(soon_items[0].rank, 1);
        assert_eq!(
            by_key("meeting:ev_later:2026-12-30T08:00:00Z")
                .unwrap()
                .rank,
            5
        );
        assert_eq!(
            by_key("meeting:ev_tmr:2026-12-31T04:00:00Z").unwrap().rank,
            5
        );
        assert!(by_key("meeting:ev_ended:2026-12-30T03:00:00Z").is_none());
        assert!(by_key("meeting:ev_allday:2026-12-30").is_none());
        assert!(by_key("meeting:ev_far:2027-01-01T04:00:00Z").is_none());

        let gh_prs: Vec<_> = items
            .iter()
            .filter(|i| i.key == "pr:github:acme/app#7")
            .collect();
        assert_eq!(gh_prs.len(), 1);
        assert_eq!(gh_prs[0].rank, 1);
        assert_eq!(gh_prs[0].detail, "Changes requested");
        assert_eq!(by_key("pr:gitlab:acme/app#8").unwrap().rank, 1);
        assert_eq!(by_key("pr:bitbucket:acme/app#9").unwrap().rank, 2);
        assert!(by_key("pr:github:acme/app#10").is_none());

        let mail_both: Vec<_> = items.iter().filter(|i| i.key == "mail:a1:t_both").collect();
        assert_eq!(mail_both.len(), 1);
        assert_eq!(mail_both[0].rank, 3);
        assert!(mail_both[0].text.contains("Newest received body"));
        assert_eq!(by_key("mail:a1:t_norm").unwrap().rank, 4);
        let promo_item = by_key("mail:a1:t_promo").unwrap();
        assert_eq!(promo_item.rank, 6);
        assert!(promo_item.text.contains("fallback snippet"));

        assert_eq!(by_key("chat:google-chat:sp_dm").unwrap().detail, "Mention");
        assert!(by_key("chat:google-chat:sp_ch").is_none());
        assert_eq!(by_key("chat:slack:D1").unwrap().rank, 3);

        // Rank 0 sorts oldest due date first.
        let r0: Vec<_> = items
            .iter()
            .filter(|i| i.rank == 0)
            .map(|i| i.sort_at.as_str())
            .collect();
        assert_eq!(r0, ["2026-12-27", "2026-12-28", "2026-12-29"]);
    }

    #[tokio::test]
    async fn disabled_module_is_left_out() {
        let (_d, state) = test_state(&[ModuleId::Linear]).await;
        let pool = &state.pool;
        db::save_identity(pool, "u_me", "Me", "org1", "Org", "org")
            .await
            .unwrap();
        seed_linear(
            pool,
            &linear_rec("1", "Mine", Some("2026-12-28"), "started", "u_me"),
        )
        .await;
        seed_pr(
            pool,
            ch::GITHUB,
            "acme/app#1",
            "needs_review",
            "PR",
            None,
            None,
            None,
            "2026-12-30T01:00:00Z",
        )
        .await;
        let items = collect(&state, now()).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, "ticket:linear:1");
    }

    #[tokio::test]
    async fn caps_collected_items_at_200_and_truncates_utf8_text() {
        let (_d, state) = test_state(&[ModuleId::Linear]).await;
        let pool = &state.pool;
        db::save_identity(pool, "u_me", "Me", "org1", "Org", "org")
            .await
            .unwrap();
        let long_title = "é".repeat(1500);
        for i in 0..220 {
            let mut rec = linear_rec(
                &i.to_string(),
                &long_title,
                Some("2026-12-29"),
                "started",
                "u_me",
            );
            rec.identifier = format!("ENG-{i:03}");
            seed_linear(pool, &rec).await;
        }
        let items = collect(&state, now()).await.unwrap();
        assert_eq!(items.len(), 200);
        assert_eq!(items[0].text.chars().count(), 1200);
    }

    #[tokio::test]
    async fn version_changes_only_with_listed_fields() {
        // Ticket: title, due date, state.
        let t1 = ticket_item(
            "linear",
            "1",
            "ENG-1",
            "A",
            Some("2026-12-29"),
            "started",
            Some("In progress"),
            "2026-12-30",
        )
        .unwrap();
        let t_ctx = ticket_item(
            "linear",
            "1",
            "ENG-999",
            "A",
            Some("2026-12-29"),
            "started",
            Some("In progress"),
            "2026-12-30",
        )
        .unwrap();
        let t_title = ticket_item(
            "linear",
            "1",
            "ENG-1",
            "B",
            Some("2026-12-29"),
            "started",
            Some("In progress"),
            "2026-12-30",
        )
        .unwrap();
        let t_due = ticket_item(
            "linear",
            "1",
            "ENG-1",
            "A",
            Some("2026-12-28"),
            "started",
            Some("In progress"),
            "2026-12-30",
        )
        .unwrap();
        let t_state = ticket_item(
            "linear",
            "1",
            "ENG-1",
            "A",
            Some("2026-12-29"),
            "started",
            Some("In review"),
            "2026-12-30",
        )
        .unwrap();
        assert_eq!(t1.version.len(), 16);
        assert_eq!(t1.version, t_ctx.version);
        assert_ne!(t1.version, t_title.version);
        assert_ne!(t1.version, t_due.version);
        assert_ne!(t1.version, t_state.version);

        // PR: title, state shown, updated_at.
        let make_pr = |title: &str, decision: &str, updated: &str| ch::PrRow {
            id: "o/r#1".into(),
            bucket: "mine".into(),
            repo: "o/r".into(),
            number: 1,
            title: Some(title.into()),
            draft: false,
            mergeable: None,
            ci_status: None,
            review_decision: Some(decision.into()),
            author_login: None,
            author_avatar: None,
            comment_count: None,
            branch: None,
            base_branch: None,
            url: None,
            linear_identifier: None,
            linear_issue_id: None,
            updated_at: Some(updated.into()),
            merged_at: None,
            additions: None,
            deletions: None,
            changed_files: None,
            linear_state_name: None,
            linear_state_type: None,
            linear_state_color: None,
            linear_priority: None,
            reviewers_raw: None,
            reviewers: Vec::new(),
            jira_issues: Vec::new(),
        };
        let p1 = pr_item(
            &make_pr("T", "changes_requested", "2026-12-30T01:00:00Z"),
            "github",
        )
        .unwrap();
        let mut p_extra = make_pr("T", "changes_requested", "2026-12-30T01:00:00Z");
        p_extra.comment_count = Some(99);
        assert_eq!(p1.version, pr_item(&p_extra, "github").unwrap().version);
        assert_ne!(
            p1.version,
            pr_item(
                &make_pr("T2", "changes_requested", "2026-12-30T01:00:00Z"),
                "github"
            )
            .unwrap()
            .version
        );
        assert_ne!(
            p1.version,
            pr_item(
                &make_pr("T", "changes_requested", "2026-12-30T02:00:00Z"),
                "github"
            )
            .unwrap()
            .version
        );
        let mut p_state = make_pr("T", "none", "2026-12-30T01:00:00Z");
        p_state.ci_status = Some("failure".into());
        assert_ne!(p1.version, pr_item(&p_state, "github").unwrap().version);

        // Meeting: title, start.
        assert_eq!(
            version_hash(&["Standup", "2026-12-30T04:30:00Z"]),
            version_hash(&["Standup", "2026-12-30T04:30:00Z"])
        );
        assert_ne!(
            version_hash(&["Standup", "2026-12-30T04:30:00Z"]),
            version_hash(&["Retro", "2026-12-30T04:30:00Z"])
        );
        assert_ne!(
            version_hash(&["Standup", "2026-12-30T04:30:00Z"]),
            version_hash(&["Standup", "2026-12-30T05:30:00Z"])
        );

        // Mail: newest message date, message count, unanswered or not (subject ignored).
        let (_d, state) = test_state(&[ModuleId::Gmail]).await;
        let pool = &state.pool;
        upsert_account(pool, "a1", Some("me@example.com"), &[], "t")
            .await
            .unwrap();
        let now_ms = epoch_ms(now());
        let mut m1 = base_mail("m1", "t1", now_ms - 1000);
        m1.subject = "Subject A".into();
        gmail_db::replace_all(pool, "a1", &[m1], None, "t")
            .await
            .unwrap();
        let v1 = collect(&state, now()).await.unwrap()[0].version.clone();

        let mut m2 = base_mail("m1", "t1", now_ms - 1000);
        m2.subject = "Subject B".into();
        gmail_db::replace_all(pool, "a1", &[m2], None, "t")
            .await
            .unwrap();
        assert_eq!(v1, collect(&state, now()).await.unwrap()[0].version);

        let m3 = base_mail("m1", "t1", now_ms - 500);
        gmail_db::replace_all(pool, "a1", &[m3], None, "t")
            .await
            .unwrap();
        assert_ne!(v1, collect(&state, now()).await.unwrap()[0].version);

        // Chat: newest timestamp, text (context ignored).
        let c1 = chat_item(
            "slack",
            "D1",
            ChatEntry {
                context: "Alice".into(),
                title: "hi".into(),
                detail: "Direct message",
                sort_at: "2026-12-30T01:00:00Z".into(),
                version_ts: "1.0".into(),
            },
        );
        let c_ctx = chat_item(
            "slack",
            "D1",
            ChatEntry {
                context: "Alice Renamed".into(),
                title: "hi".into(),
                detail: "Mention",
                sort_at: "2026-12-30T02:00:00Z".into(),
                version_ts: "1.0".into(),
            },
        );
        let c_ts = chat_item(
            "slack",
            "D1",
            ChatEntry {
                context: "Alice".into(),
                title: "hi".into(),
                detail: "Direct message",
                sort_at: "2026-12-30T01:00:00Z".into(),
                version_ts: "2.0".into(),
            },
        );
        let c_text = chat_item(
            "slack",
            "D1",
            ChatEntry {
                context: "Alice".into(),
                title: "bye".into(),
                detail: "Direct message",
                sort_at: "2026-12-30T01:00:00Z".into(),
                version_ts: "1.0".into(),
            },
        );
        assert_eq!(c1.version, c_ctx.version);
        assert_ne!(c1.version, c_ts.version);
        assert_ne!(c1.version, c_text.version);
    }
}
